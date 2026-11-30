mod common;
use common::*;

use backup::file::{backup_to_file, open_backup_file, restore_from_file, FileProtection};
use backup::{BackupError, Hooks, RestoreRequest};

fn req<'a>(lib: &'a Lib, dest: &'a std::path::Path) -> RestoreRequest<'a> {
    RestoreRequest {
        dest_library: dest,
        dest_key: None,
        models_dir: Box::leak(Box::new(lib.models())),
        new_device_id: NEW,
        app_version: APP,
        account_id: "",
    }
}

#[test]
fn a_passphrase_file_round_trips_and_a_wrong_passphrase_is_refused() {
    let lib = library();
    let file = lib.dir.path().join("my.whimbrel-backup");
    let scratch = lib.scratch();
    let out = backup_to_file(
        &request(&lib, &scratch),
        &file,
        FileProtection::Passphrase("correct horse battery"),
        &mut Hooks::default(),
    )
    .unwrap();
    assert!(file.exists() && !lib.dir.path().join("my.whimbrel-backup.partial").exists());
    let bytes = std::fs::read(&file).unwrap();
    assert!(!bytes.windows(14).any(|w| w == b"secret-canary-"));
    let wrong = open_backup_file(&file, FileProtection::Passphrase("not the right one!"), APP);
    assert!(matches!(wrong, Err(BackupError::WrongPassphrase)));
    let dest = lib.dir.path().join("restored.sqlite");
    let (m, r) = restore_from_file(
        &file,
        FileProtection::Passphrase("correct horse battery"),
        &req(&lib, &dest),
        &mut Hooks::default(),
    )
    .unwrap();
    assert_eq!(m.old_device_id, OLD);
    assert_eq!(r.rows, out.manifest.total_rows());
    let dst = rusqlite::Connection::open(&dest).unwrap();
    for t in ["items", "meeting", "transcript_segment", "kv_meta"] {
        let n: i64 = dst
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap();
        assert!(n > 0, "{t}");
    }
}

#[test]
fn a_group_key_file_opens_with_that_key_only() {
    let lib = library();
    let file = lib.dir.path().join("g.whimbrel-backup");
    let gk = sync::GroupKey::from_bytes([3u8; 32]);
    backup_to_file(
        &request(&lib, &lib.scratch()),
        &file,
        FileProtection::GroupKey {
            group_key: &gk,
            account_id: "acct-9",
        },
        &mut Hooks::default(),
    )
    .unwrap();
    let other = sync::GroupKey::from_bytes([4u8; 32]);
    assert!(open_backup_file(
        &file,
        FileProtection::GroupKey {
            group_key: &other,
            account_id: "acct-9"
        },
        APP
    )
    .is_err());
    assert!(open_backup_file(&file, FileProtection::Passphrase("whatever whatever"), APP).is_err());
    let o = open_backup_file(
        &file,
        FileProtection::GroupKey {
            group_key: &gk,
            account_id: "acct-9",
        },
        APP,
    )
    .unwrap();
    assert_eq!(o.account_id, "acct-9");
}

#[test]
fn a_short_passphrase_and_an_existing_file_are_refused_and_leave_nothing() {
    let lib = library();
    let file = lib.dir.path().join("x.whimbrel-backup");
    let r = backup_to_file(
        &request(&lib, &lib.scratch()),
        &file,
        FileProtection::Passphrase("short"),
        &mut Hooks::default(),
    );
    assert!(matches!(r, Err(BackupError::Invalid(_))));
    assert!(!file.exists() && !lib.dir.path().join("x.whimbrel-backup.partial").exists());
    std::fs::write(&file, b"keep me").unwrap();
    let r = backup_to_file(
        &request(&lib, &lib.scratch()),
        &file,
        FileProtection::Passphrase("long enough passphrase"),
        &mut Hooks::default(),
    );
    assert!(r.is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"keep me");
}

#[test]
fn truncation_and_bit_flips_fail_closed() {
    let lib = library();
    let file = lib.dir.path().join("t.whimbrel-backup");
    backup_to_file(
        &request(&lib, &lib.scratch()),
        &file,
        FileProtection::Passphrase("correct horse battery"),
        &mut Hooks::default(),
    )
    .unwrap();
    let good = std::fs::read(&file).unwrap();
    let p = FileProtection::Passphrase("correct horse battery");
    let dest = lib.dir.path().join("restored.sqlite");
    // Cut at several points: never accepted as a finished backup.
    for cut in [0, 5, 20, good.len() / 3, good.len() / 2, good.len() - 1] {
        let f = lib.dir.path().join("cut.whimbrel-backup");
        std::fs::write(&f, &good[..cut]).unwrap();
        assert!(open_backup_file(&f, p, APP).is_err(), "cut at {cut}");
    }
    // Flip one byte at spread positions: the restore must fail (or never produce a library).
    let step = good.len() / 10;
    for pos in (0..good.len()).step_by(step.max(1)) {
        let mut bad = good.clone();
        bad[pos] ^= 0x04;
        let f = lib.dir.path().join("flip.whimbrel-backup");
        std::fs::write(&f, &bad).unwrap();
        let r = restore_from_file(&f, p, &req(&lib, &dest), &mut Hooks::default());
        assert!(r.is_err(), "flip at {pos}/{} accepted", good.len());
        assert!(!dest.exists());
    }
    let notours = lib.dir.path().join("junk");
    std::fs::write(&notours, b"hello world, this is not a backup").unwrap();
    assert!(matches!(
        open_backup_file(&notours, p, APP),
        Err(BackupError::Format(_))
    ));
}
