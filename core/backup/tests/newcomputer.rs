//! Restore on a new computer (spec section 9.2) against the fake Worker: the picker, the dry run, the
//! restore through the chunk cache, and the entry probe. Never the live server.

mod common;
use common::fake_server::{Fake, ACCOUNT_ID, ID_TOKEN};
use common::*;

use backup::hosted::{recovery_set_first, run_backup, HostedRequest, RunOutcome};
use backup::http::{Auth, AuthSource, BackupClient, Kind, RetryPolicy, ServerError};
use backup::newcomputer::{
    check_snapshot, clear_cache, list_restorable, recovery_probe, restore_new_computer,
    CachingSource, NewComputerRestore, RowState,
};
use backup::recovery::RecoveryKey;
use backup::store::MemoryStore;
use backup::{BackupError, Hooks};
use std::sync::atomic::{AtomicBool, Ordering};

struct TestAuth;
impl AuthSource for TestAuth {
    fn auth(&self) -> Result<Auth, ServerError> {
        Ok(Auth {
            id_token: ID_TOKEN.into(),
            device_public_key: "DEVICE-KEY==".into(),
        })
    }
}

fn client(f: &Fake) -> BackupClient {
    BackupClient::new(&f.url, Box::new(TestAuth)).with_retry(RetryPolicy::instant())
}

fn back_up(f: &Fake, lib: &Lib) -> String {
    let scratch = lib.scratch();
    let req = HostedRequest {
        library: &lib.path,
        library_key: None,
        scratch_dir: &scratch,
        device_id: OLD,
        device_name: "Test Mac",
        app_version: APP,
        created_at_unix_ms: 1_700_000_000_000,
        kind: Kind::Daily,
        manual: true,
    };
    match run_backup(&client(f), &req, &keys(), &mut Hooks::default()).unwrap() {
        RunOutcome::Verified(r) => r.snapshot_id,
        other => panic!("{other:?}"),
    }
}

fn chunk_gets(f: &Fake) -> usize {
    f.count("GET /v1/backup/chunk/")
}

fn restore_req<'a>(
    dir: &'a std::path::Path,
    models: &'a std::path::Path,
    id: &'a str,
    dest: &'a std::path::Path,
) -> NewComputerRestore<'a> {
    NewComputerRestore {
        snapshot_id: id,
        app_version: APP,
        dest_library: dest,
        dest_key: None,
        models_dir: models,
        new_device_id: NEW,
        cache_dir: dir,
    }
}

#[test]
fn the_picker_names_the_computer_from_the_manifest() {
    let f = Fake::start();
    let lib = library();
    let id = back_up(&f, &lib);
    let rows = list_restorable(&client(&f), &keys(), APP).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, id);
    assert_eq!(rows[0].device_name.as_deref(), Some("Test Mac"));
    assert_eq!(rows[0].state, RowState::Openable);
}

#[test]
fn a_manifest_under_another_key_is_a_row_that_cannot_open_not_a_failure() {
    let f = Fake::start();
    let lib = library();
    back_up(&f, &lib);
    let rows = list_restorable(&client(&f), &other_keys(), APP).unwrap();
    assert_eq!(rows[0].state, RowState::Unreadable);
    assert_eq!(rows[0].device_name, None);
}

#[test]
fn an_account_with_no_snapshots_lists_nothing_and_never_begins_a_session() {
    let f = Fake::start();
    assert!(list_restorable(&client(&f), &keys(), APP)
        .unwrap()
        .is_empty());
    assert_eq!(f.count("POST /v1/backup/begin"), 0);
}

#[test]
fn a_plan_that_has_no_backups_surfaces_as_the_servers_refusal() {
    let f = Fake::start();
    f.fault(
        "POST /v1/backup/snapshots",
        403,
        serde_json::json!({"error": "backups_not_available", "reason": "free"}),
    );
    match list_restorable(&client(&f), &keys(), APP) {
        Err(BackupError::Server(ServerError::NotAvailable { .. })) => {}
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn the_dry_run_and_the_restore_download_each_piece_once_and_the_cache_goes_after() {
    let f = Fake::start();
    let lib = library();
    let id = back_up(&f, &lib);
    let work = tempfile::tempdir().unwrap();
    let cache = work.path().join("cache");
    let dest = work.path().join("restored.sqlite");
    let mut seen = 0u64;
    let report = check_snapshot(&client(&f), &keys(), &id, APP, &cache, None, &mut |b| {
        seen = b
    })
    .unwrap();
    assert!(report.chunks > 0 && seen > 0);
    let after_check = chunk_gets(&f);
    // Spot checks of the backup itself read some chunks; the dry run reads each listed chunk once.
    let mut restored_bytes = 0u64;
    let out = restore_new_computer(
        &client(&f),
        &keys(),
        &restore_req(&cache, &lib.models(), &id, &dest),
        None,
        &mut |b| restored_bytes = b,
    )
    .unwrap();
    assert_eq!(
        chunk_gets(&f),
        after_check,
        "the restore reads the cache, not the server"
    );
    assert_eq!(restored_bytes, seen);
    assert!(out.rows > 0);
    assert!(!cache.exists());
    let dst = rusqlite::Connection::open(&dest).unwrap();
    assert_eq!(dump(&lib.raw(), "items"), dump(&dst, "items"));
}

#[test]
fn a_stopped_restore_keeps_the_cache_and_the_next_try_fetches_only_what_is_left() {
    let f = Fake::start();
    let lib = library();
    let id = back_up(&f, &lib);
    let work = tempfile::tempdir().unwrap();
    let cache = work.path().join("cache");
    let dest = work.path().join("restored.sqlite");
    let stop = AtomicBool::new(false);
    let before = chunk_gets(&f);
    let first = restore_new_computer(
        &client(&f),
        &keys(),
        &restore_req(&cache, &lib.models(), &id, &dest),
        Some(&stop),
        &mut |b| {
            if b > 0 {
                stop.store(true, Ordering::Relaxed);
            }
        },
    );
    assert!(
        matches!(first, Err(BackupError::Cancelled)),
        "{:?}",
        first.err()
    );
    assert!(!dest.exists(), "a stopped restore leaves no library behind");
    let fetched = chunk_gets(&f) - before;
    assert!(fetched >= 1 && cache.exists());
    restore_new_computer(
        &client(&f),
        &keys(),
        &restore_req(&cache, &lib.models(), &id, &dest),
        None,
        &mut |_| {},
    )
    .unwrap();
    let total = lib_chunk_count(&f);
    assert_eq!(
        chunk_gets(&f) - before,
        total,
        "every piece was fetched exactly once across both tries"
    );
}

fn lib_chunk_count(f: &Fake) -> usize {
    f.state.lock().unwrap().chunks.len()
}

#[test]
fn a_damaged_piece_stops_the_dry_run_before_anything_is_written() {
    let f = Fake::start();
    let lib = library();
    let id = back_up(&f, &lib);
    f.state.lock().unwrap().corrupt_on_get = true;
    let work = tempfile::tempdir().unwrap();
    let cache = work.path().join("cache");
    match check_snapshot(&client(&f), &keys(), &id, APP, &cache, None, &mut |_| {}) {
        Err(BackupError::Tampered(_)) => {}
        other => panic!("{:?}", other.err()),
    }
    assert!(!work.path().join("restored.sqlite").exists());
}

#[test]
fn the_cache_never_turns_an_id_into_a_path() {
    let work = tempfile::tempdir().unwrap();
    let mut source = CachingSource::new(
        Box::new(MemoryStore::default()),
        &work.path().join("c"),
        None,
    )
    .unwrap();
    use backup::ChunkSource;
    for bad in ["../escape", "a/b", "", &"g".repeat(64), &"a".repeat(63)] {
        assert!(
            matches!(source.get_chunk(bad), Err(BackupError::Tampered(_))),
            "{bad}"
        );
    }
    clear_cache(&work.path().join("c"));
    clear_cache(&work.path().join("never-existed"));
}

#[test]
fn the_probe_says_whether_a_recovery_key_exists_for_a_computer_the_server_has_not_approved() {
    let f = Fake::start();
    let c = client(&f);
    match recovery_probe(&c) {
        Err(BackupError::Server(ServerError::RecoveryUnavailable)) => {}
        other => panic!("{:?}", other.err()),
    }
    recovery_set_first(
        &c,
        &RecoveryKey::generate(),
        &sync::GroupKey::from_bytes([1u8; 32]),
        ACCOUNT_ID,
        1,
    )
    .unwrap();
    assert_eq!(recovery_probe(&c).unwrap(), ACCOUNT_ID);
}

#[test]
fn enrol_is_tried_once_so_a_server_error_cannot_spend_a_wrong_proof() {
    let f = Fake::start();
    let c = client(&f);
    let rk = RecoveryKey::generate();
    recovery_set_first(
        &c,
        &rk,
        &sync::GroupKey::from_bytes([1u8; 32]),
        ACCOUNT_ID,
        1,
    )
    .unwrap();
    f.fault(
        "POST /v1/recovery/enroll",
        500,
        serde_json::json!({"error": "boom"}),
    );
    match backup::hosted::recover_enrol(&c, &rk, "DEVICE-KEY==", Some("mac")) {
        Err(BackupError::Server(ServerError::Server(500))) => {}
        other => panic!("{:?}", other.err()),
    }
    assert_eq!(f.count("POST /v1/recovery/enroll"), 1);
    assert_eq!(f.state.lock().unwrap().wrong_proofs, 0);
    backup::hosted::recover_enrol(&c, &rk, "DEVICE-KEY==", Some("mac")).unwrap();
}
