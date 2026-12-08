//! The launch side of the restore switch (c4a). Core's crash-point tests cover the file moves themselves; these cover
//! what the shell adds: which key opens the library, when the switch waits, and how the key is promoted after Keep.

use std::path::PathBuf;
use std::sync::Arc;

use backup::swap::{self, Kind, Phase, StageRequest};

use super::*;
use crate::db_key::{DbKeyStore, KeyBytes, Lookup};
use crate::launch::live::LiveKeys;
use crate::launch::traits::LaunchKeys;
use crate::secrets::{MemorySecrets, SecretStore, SYNC_SERVICE};

const LIB: &str = "core-memory.sqlite";
const STAGED: &str = "restore-staging/core-memory.restored.sqlite";

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whimbrel-swaplaunch-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("restore-staging")).unwrap();
    dir
}

fn key(n: u8) -> KeyBytes {
    KeyBytes::new([n; 32])
}

fn secrets_with(db: Option<u8>, restore: Option<u8>) -> Arc<dyn SecretStore> {
    let s: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    if let Some(n) = db {
        s.set(SYNC_SERVICE, "db-key", &[n; 32]).unwrap();
    }
    if let Some(n) = restore {
        s.set(SYNC_SERVICE, "db-key-restore", &[n; 32]).unwrap();
    }
    s
}

/// An old library at the live path and a staged one, with the marker at `Ready`.
fn staged(root: &Path, kind: Kind) {
    std::fs::write(root.join(LIB), b"old library").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(root, &StageRequest { kind, library: LIB, staged: STAGED, keyed: true, now_ms: 1_000 }, &|_| Ok(())).unwrap();
}

fn ok_check() -> impl Fn(&Path, Option<&KeyBytes>) -> Result<(), BackupError> {
    |_, _| Ok(())
}

#[test]
fn the_switch_moves_the_staged_library_in_and_leaves_db_key_alone() {
    let root = scratch("moves");
    staged(&root, Kind::NewComputer);
    let secrets = secrets_with(Some(1), Some(2));
    let seen = std::sync::Mutex::new(None);
    let check = |_: &Path, k: Option<&KeyBytes>| {
        *seen.lock().unwrap() = k.cloned();
        Ok(())
    };
    let m = resume_with_check(&root, &secrets, 2_000, &check).unwrap();
    assert_eq!(m.phase, Phase::Active);
    assert_eq!(std::fs::read(root.join(LIB)).unwrap(), b"restored library");
    assert_eq!(seen.lock().unwrap().as_ref(), Some(&key(2)), "the installed file is checked with the restore key");
    assert!(matches!(DbKeyStore::new(secrets).lookup(), Lookup::Found(k) if k == key(1)), "db-key is never overwritten by the switch");
}

#[test]
fn a_keyed_restore_waits_when_its_key_is_not_stored() {
    let root = scratch("waits");
    staged(&root, Kind::NewComputer);
    let secrets = secrets_with(Some(1), None);
    let m = resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    assert_eq!(m.phase, Phase::Ready, "nothing was moved");
    assert_eq!(std::fs::read(root.join(LIB)).unwrap(), b"old library");
    assert!(root.join(STAGED).exists());
}

#[test]
fn a_failed_check_puts_the_old_library_back() {
    let root = scratch("undo");
    staged(&root, Kind::NewComputer);
    let secrets = secrets_with(Some(1), Some(2));
    let m = resume_with_check(&root, &secrets, 2_000, &|_: &Path, _: Option<&KeyBytes>| Err(BackupError::Invalid("bad".into()))).unwrap();
    assert_eq!(m.phase, Phase::Failed);
    assert_eq!(std::fs::read(root.join(LIB)).unwrap(), b"old library");
}

#[test]
fn no_marker_means_nothing_happens() {
    let root = scratch("none");
    assert!(resume_with_check(&root, &secrets_with(Some(1), None), 2_000, &ok_check()).is_none());
}

fn aware(root: &Path, secrets: &Arc<dyn SecretStore>) -> RestoreAwareKeys {
    RestoreAwareKeys { base: LiveKeys(DbKeyStore::new(secrets.clone())), root: root.to_path_buf() }
}

#[test]
fn the_restore_key_is_served_only_while_the_restored_library_is_live() {
    let root = scratch("aware");
    let secrets = secrets_with(Some(1), Some(2));
    let keys = aware(&root, &secrets);
    assert!(matches!(keys.lookup(), Lookup::Found(k) if k == key(1)), "no restore on record: db-key");
    staged(&root, Kind::NewComputer);
    assert!(matches!(keys.lookup(), Lookup::Found(k) if k == key(1)), "Ready: the old library is still the live one");
    resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    assert!(matches!(keys.lookup(), Lookup::Found(k) if k == key(2)), "Active: the restore key opens the library");
    swap::keep(&root).unwrap();
    assert!(matches!(keys.lookup(), Lookup::Found(k) if k == key(2)), "Kept but not promoted: still the restore key");
    promote_if_kept(&root, &DbKeyStore::new(secrets.clone()));
    assert!(matches!(keys.lookup(), Lookup::Found(k) if k == key(2)), "promoted: db-key is now the restore key");
    assert!(matches!(DbKeyStore::new(secrets).lookup(), Lookup::Found(k) if k == key(2)));
}

#[test]
fn promoting_keeps_the_old_key_in_a_previous_slot_and_can_run_twice() {
    let root = scratch("promote");
    staged(&root, Kind::NewComputer);
    let secrets = secrets_with(Some(1), Some(2));
    resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    swap::keep(&root).unwrap();
    let store = DbKeyStore::new(secrets.clone());
    promote_if_kept(&root, &store);
    promote_if_kept(&root, &store);
    assert!(swap::status(&root).unwrap().unwrap().promoted);
    assert!(matches!(secrets.get(SYNC_SERVICE, "db-key-previous").unwrap(), Some(b) if b == vec![1u8; 32]), "the old key is kept, not lost");
}

#[test]
fn a_new_computer_is_kept_and_promoted_at_once_without_sync() {
    let root = scratch("newcomp");
    staged(&root, Kind::NewComputer);
    let secrets = secrets_with(Some(1), Some(2));
    resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    finish_new_computer(&root, &secrets, None);
    let m = swap::status(&root).unwrap().unwrap();
    assert_eq!((m.phase, m.promoted), (Phase::Kept, true));
    assert!(matches!(DbKeyStore::new(secrets).lookup(), Lookup::Found(k) if k == key(2)));
}

#[test]
fn a_restore_over_a_library_kept_at_day_30_gets_its_key_at_launch() {
    let root = scratch("day30key");
    staged(&root, Kind::GoBack);
    let secrets = secrets_with(Some(1), Some(2));
    resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    let late = 2_000 + 31 * 86_400_000;
    resume_with_check(&root, &secrets, late, &ok_check()).unwrap();
    assert_eq!(swap::status(&root).unwrap().unwrap().phase, Phase::Kept, "day 30 kept it");
    promote_at_launch(&root, &secrets);
    assert!(swap::status(&root).unwrap().unwrap().promoted);
    assert!(matches!(DbKeyStore::new(secrets.clone()).lookup(), Lookup::Found(k) if k == key(2)));
    assert!(matches!(secrets.get(SYNC_SERVICE, "db-key-previous").unwrap(), Some(b) if b == vec![1u8; 32]));
}

#[test]
fn a_restore_over_an_existing_library_is_not_kept_for_the_person() {
    let root = scratch("goback");
    staged(&root, Kind::GoBack);
    let secrets = secrets_with(Some(1), Some(2));
    resume_with_check(&root, &secrets, 2_000, &ok_check()).unwrap();
    finish_new_computer(&root, &secrets, None);
    let m = swap::status(&root).unwrap().unwrap();
    assert_eq!((m.phase, m.promoted), (Phase::Active, false), "Keep or Go back is the person's choice");
    assert!(matches!(DbKeyStore::new(secrets).lookup(), Lookup::Found(k) if k == key(1)));
}
