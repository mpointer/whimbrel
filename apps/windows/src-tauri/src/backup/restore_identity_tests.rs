//! The old device identity after a restore over a library: recorded before sync can start, dropped only once recorded.

use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use backup::swap::{self, Kind, StageRequest};
use backup::BackupError;

use super::*;
use crate::backup::swap_launch::resume_with_check;
use crate::db_key::KeyBytes;
use crate::identity::DeviceIdentity;
use crate::secrets::MemorySecrets;

const LIB: &str = "core-memory.sqlite";
const STAGED: &str = "restore-staging/core-memory.restored.sqlite";
const START: i64 = 2_000;

#[derive(Default)]
struct FakeKv {
    map: Mutex<HashMap<String, String>>,
    fail_set: Cell<bool>,
}

impl Kv for FakeKv {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        Ok(self.map.lock().unwrap().get(key).cloned())
    }
    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        if self.fail_set.get() {
            return Err("disk full".into());
        }
        self.map.lock().unwrap().insert(key.into(), value.into());
        Ok(())
    }
}

/// A computer that was restored over: a current identity and the old one kept beside it. Returns the old id.
fn rotated() -> (Arc<dyn SecretStore>, String) {
    let s: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    s.set(SYNC_SERVICE, "db-key", &[1u8; 32]).unwrap();
    s.set(SYNC_SERVICE, "db-key-restore", &[2u8; 32]).unwrap();
    let (old, _) = DeviceIdentity::load_or_create(&*s).unwrap();
    identity::rotate(&*s).unwrap();
    s.set_string(SYNC_SERVICE, accounts::SYNC_RECOVERY_HOLD, "1").unwrap();
    (s, old.device_id)
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whimbrel-reid-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("restore-staging")).unwrap();
    dir
}

fn ok(_: &Path, _: Option<&KeyBytes>) -> Result<(), BackupError> {
    Ok(())
}

/// A go-back restore switched to at START (Active), or one whose switch failed.
fn go_back_marker(tag: &str, s: &Arc<dyn SecretStore>, switch_ok: bool) -> PathBuf {
    let root = scratch(tag);
    std::fs::write(root.join(LIB), b"old library").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind: Kind::GoBack, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    if switch_ok {
        resume_with_check(&root, s, START, &ok).unwrap();
    } else {
        resume_with_check(&root, s, START, &|_: &Path, _: Option<&KeyBytes>| Err(BackupError::Invalid("bad".into()))).unwrap();
    }
    root
}

fn hold(s: &Arc<dyn SecretStore>) -> bool {
    s.get_string(SYNC_SERVICE, accounts::SYNC_RECOVERY_HOLD).unwrap().is_some()
}

#[test]
fn the_list_gets_the_id_once_and_a_list_that_cannot_be_read_is_never_replaced() {
    assert_eq!(with_former(None, "a").unwrap(), r#"["a"]"#);
    assert_eq!(with_former(Some(r#"["a"]"#), "a").unwrap(), r#"["a"]"#);
    assert_eq!(with_former(Some(r#"["a"]"#), "b").unwrap(), r#"["a","b"]"#);
    assert!(with_former(Some("not json"), "b").is_err());
}

#[test]
fn settle_records_lifts_the_hold_then_drops_the_secret_in_that_order() {
    let (s, old) = rotated();
    let kv = FakeKv::default();
    let at_release = Cell::new((false, false));
    let release = || at_release.set((kv.get(FORMER_IDS_KEY).unwrap().is_some(), identity::previous_device_id(&*s).unwrap().is_some()));
    assert!(settle(&*s, &kv, &release).unwrap());
    assert_eq!(at_release.get(), (true, true), "on record and the secret still kept when the hold is lifted");
    assert_eq!(kv.get(FORMER_IDS_KEY).unwrap(), Some(format!("[\"{old}\"]")));
    assert_eq!(identity::previous_device_id(&*s).unwrap(), None);
    assert!(!settle(&*s, &kv, &|| {}).unwrap(), "nothing to do the second time");
}

#[test]
fn a_record_that_cannot_be_kept_leaves_the_secret_and_the_hold_alone() {
    let (s, _old) = rotated();
    let kv = FakeKv::default();
    kv.fail_set.set(true);
    let released = Cell::new(false);
    assert!(settle(&*s, &kv, &|| released.set(true)).is_err());
    assert!(!released.get());
    assert!(identity::previous_device_id(&*s).unwrap().is_some());
}

#[test]
fn a_launch_with_no_old_identity_does_nothing() {
    let s: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    assert_eq!(at_launch(&scratch("none"), &s, Some(&FakeKv::default())), Launch::Nothing);
}

#[test]
fn a_launch_with_no_restore_on_record_settles_and_lifts_the_hold() {
    let (s, old) = rotated();
    let kv = FakeKv::default();
    assert_eq!(at_launch(&scratch("norecord"), &s, Some(&kv)), Launch::Settled);
    assert!(!hold(&s));
    assert_eq!(kv.get(FORMER_IDS_KEY).unwrap(), Some(format!("[\"{old}\"]")), "the cancelled restore's old id is on record");
    assert_eq!(identity::previous_device_id(&*s).unwrap(), None);
}

#[test]
fn an_enrolment_with_an_unknown_answer_leaves_everything() {
    let (s, _old) = rotated();
    s.set_string(SYNC_SERVICE, accounts::SYNC_RECOVERY_ENROL_PENDING, "1").unwrap();
    assert_eq!(at_launch(&scratch("pending"), &s, Some(&FakeKv::default())), Launch::Waits);
    assert!(hold(&s));
    assert!(identity::previous_device_id(&*s).unwrap().is_some());
}

#[test]
fn while_the_restored_library_is_in_use_inside_its_window_the_old_identity_and_the_hold_stay() {
    let (s, _old) = rotated();
    let root = go_back_marker("active", &s, true);
    let kv = FakeKv::default();
    assert_eq!(at_launch(&root, &s, Some(&kv)), Launch::Waits);
    assert!(hold(&s));
    assert!(identity::previous_device_id(&*s).unwrap().is_some());
    assert_eq!(kv.get(FORMER_IDS_KEY).unwrap(), None, "going back may still need the old id as the library's own");
}

#[test]
fn a_kept_library_drops_the_old_secret_and_lifts_the_hold_without_a_record() {
    let (s, _old) = rotated();
    let root = go_back_marker("kept", &s, true);
    swap::keep(&root).unwrap();
    let kv = FakeKv::default();
    assert_eq!(at_launch(&root, &s, Some(&kv)), Launch::Forgot);
    assert!(!hold(&s));
    assert_eq!(identity::previous_device_id(&*s).unwrap(), None);
    assert_eq!(kv.get(FORMER_IDS_KEY).unwrap(), None);
}

#[test]
fn going_back_or_a_failed_switch_puts_the_old_id_on_record() {
    for (tag, went_back) in [("wentback", true), ("failedswitch", false)] {
        let (s, old) = rotated();
        let root = go_back_marker(tag, &s, went_back);
        if went_back {
            swap::request_go_back(&root, START + 1).unwrap();
            resume_with_check(&root, &s, START + 2, &ok).unwrap();
        }
        let kv = FakeKv::default();
        assert_eq!(at_launch(&root, &s, Some(&kv)), Launch::Settled, "{tag}");
        assert_eq!(kv.get(FORMER_IDS_KEY).unwrap(), Some(format!("[\"{old}\"]")), "{tag}");
        assert!(!hold(&s), "{tag}");
    }
}

#[test]
fn a_new_computers_restore_is_not_this_modules_business() {
    let (s, _old) = rotated();
    let root = scratch("newcomputer");
    std::fs::write(root.join(LIB), b"placeholder").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind: Kind::NewComputer, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    resume_with_check(&root, &s, START, &ok).unwrap();
    assert_eq!(at_launch(&root, &s, Some(&FakeKv::default())), Launch::Nothing);
    assert!(hold(&s));
}

#[test]
fn without_the_library_nothing_is_dropped() {
    let (s, _old) = rotated();
    assert_eq!(at_launch(&scratch("nolib"), &s, None), Launch::Waits);
    assert!(identity::previous_device_id(&*s).unwrap().is_some());
}

/// A library as a restore leaves it: it names the computer the backup came from.
fn restored_store(tag: &str) -> StoreHandle {
    let dir = scratch(tag);
    let store = StoreHandle::open(dir.join("library.sqlite"), dir.join("models")).unwrap();
    store.call_blocking(|s| s.set_meta("restore_former_device_id", "old-id")).unwrap().unwrap();
    store
}

#[test]
fn the_old_id_is_listed_once_a_restore_over_this_computers_library_is_kept() {
    let (s, _old) = rotated();
    let root = go_back_marker("list-kept", &s, true);
    let store = restored_store("list-kept-lib");
    list_kept(&root, &store);
    assert_eq!(store.get(FORMER_IDS_KEY).unwrap(), None, "not while the way back is open");
    swap::keep(&root).unwrap();
    list_kept(&root, &store);
    list_kept(&root, &store);
    assert_eq!(store.get(FORMER_IDS_KEY).unwrap().as_deref(), Some("[\"old-id\"]"));
}

/// The old computer can sign in again with the same id, and both would then number rows under it.
#[test]
fn a_new_computer_never_lists_the_old_id() {
    let (s, _old) = rotated();
    let root = scratch("list-new");
    std::fs::write(root.join(LIB), b"placeholder").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind: Kind::NewComputer, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    resume_with_check(&root, &s, START, &ok).unwrap();
    swap::keep(&root).unwrap();
    let store = restored_store("list-new-lib");
    list_kept(&root, &store);
    assert_eq!(store.get(FORMER_IDS_KEY).unwrap(), None);
}

/// #1510: a switched restore over a library ends the recovery hold at launch (the marker still pauses sync), and the
/// restored library, not yet chosen about, keeps the identity. A restore not yet switched to keeps its hold.
#[test]
fn a_switched_restore_ends_the_hold_and_keeps_the_identity() {
    use crate::settings::SettingsFile;

    let (s, _) = rotated();
    let current = DeviceIdentity::load_or_create(&*s).unwrap().0.device_id;
    let root = go_back_marker("1510-active", &s, true);
    crate::syncing::new_library::write_record(&*s, &current, "another library").unwrap();
    let store = StoreHandle::open(root.join("library.sqlite"), root.join("models")).unwrap();
    crate::syncing::new_library::at_launch(&root, &s, &Mutex::new(SettingsFile::load(&root.join("settings.json"))), &store);
    assert_eq!(s.get_string(SYNC_SERVICE, accounts::SYNC_RECOVERY_HOLD).unwrap(), None);
    assert_eq!(DeviceIdentity::load_or_create(&*s).unwrap().0.device_id, current);
    assert_eq!(s.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED).unwrap(), None);
}
