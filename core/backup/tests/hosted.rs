//! The hosted client against a fake Worker (tests/common/fake_server.rs). Never the live server.

mod common;
use common::fake_server::{Fake, ACCOUNT_ID, ID_TOKEN};
use common::*;

use backup::hosted::{
    open_remote_snapshot, recover_enrol, recovery_confirm_enrolled, recovery_replace, recovery_set_first, run_backup,
    HostedRequest, HttpSource, RunOutcome,
};
use backup::http::{
    Auth, AuthSource, BackupClient, BeginRequest, Kind, Mode, RetryPolicy, ServerError,
};
use backup::recovery::RecoveryKey;
use backup::{BackupError, Hooks};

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

fn hosted_req<'a>(lib: &'a Lib, scratch: &'a std::path::Path, manual: bool) -> HostedRequest<'a> {
    HostedRequest {
        library: &lib.path,
        library_key: None,
        scratch_dir: scratch,
        device_id: OLD,
        device_name: "Test Mac",
        app_version: APP,
        created_at_unix_ms: 1_700_000_000_000,
        kind: Kind::Daily,
        manual,
    }
}

fn run(f: &Fake, lib: &Lib, manual: bool) -> backup::Result<RunOutcome> {
    let scratch = lib.scratch();
    run_backup(
        &client(f),
        &hosted_req(lib, &scratch, manual),
        &keys(),
        &mut Hooks::default(),
    )
}

fn verified(o: backup::Result<RunOutcome>) -> backup::hosted::RunReport {
    match o.unwrap() {
        RunOutcome::Verified(r) => r,
        other => panic!("expected Verified, got {other:?}"),
    }
}

// ---- upload ----

#[test]
fn a_second_backup_of_an_unchanged_library_uploads_nothing() {
    let f = Fake::start();
    let lib = library();
    let first = verified(run(&f, &lib, false));
    assert!(first.chunks_uploaded > 5 && first.chunks_uploaded == first.chunks);
    assert_eq!(first.chunks_checked, 5);
    let puts = f.state.lock().unwrap().puts;
    assert_eq!(puts, first.chunks_uploaded);
    let second = verified(run(&f, &lib, false));
    assert_eq!(second.chunks_uploaded, 0, "nothing changed");
    assert_eq!(f.state.lock().unwrap().puts, puts);
    // One `missing` call per batch of 32, not one per chunk.
    assert!(f.state.lock().unwrap().missing_calls <= 2 * (first.chunks / 32 + 1));
    assert_eq!(f.state.lock().unwrap().verified.len(), 2);
}

#[test]
fn an_interrupted_upload_resumes_and_sends_only_the_rest() {
    let f = Fake::start();
    let lib = library();
    f.state.lock().unwrap().fail_puts_after = Some(3);
    assert!(run(&f, &lib, false).is_err());
    {
        let s = f.state.lock().unwrap();
        assert_eq!(s.puts, 3);
        assert!(s.manifests.is_empty(), "a half snapshot has no manifest");
        assert!(s.committed.is_empty() && s.verified.is_empty());
    }
    f.state.lock().unwrap().fail_puts_after = None;
    let r = verified(run(&f, &lib, false));
    assert_eq!(
        r.chunks_uploaded,
        r.chunks - 3,
        "the three stored chunks are reused"
    );
    assert_eq!(f.state.lock().unwrap().verified.len(), 1);
}

#[test]
fn a_failed_commit_is_retried_on_the_same_session() {
    let f = Fake::start();
    let lib = library();
    f.fault(
        "POST /v1/backup/commit",
        502,
        serde_json::json!({"error": "r2"}),
    );
    verified(run(&f, &lib, false));
    assert_eq!(f.count("POST /v1/backup/commit"), 2);
    assert_eq!(f.count("POST /v1/backup/begin"), 1, "no new session");

    // Six failures in a row give up with the server's status, and nothing is marked verified.
    let f = Fake::start();
    for _ in 0..6 {
        f.fault(
            "POST /v1/backup/commit",
            502,
            serde_json::json!({"error": "r2"}),
        );
    }
    match run(&f, &lib, false) {
        Err(BackupError::Server(ServerError::Server(502))) => {}
        other => panic!("{other:?}"),
    }
    assert!(f.state.lock().unwrap().verified.is_empty());
}

#[test]
fn a_missing_manifest_at_commit_is_sent_again_once() {
    let f = Fake::start();
    let lib = library();
    f.fault(
        "POST /v1/backup/commit",
        409,
        serde_json::json!({"error": "manifest_missing"}),
    );
    verified(run(&f, &lib, false));
    assert_eq!(f.count("PUT /v1/backup/manifest"), 2);
}

#[test]
fn a_repeated_commit_answers_already_committed_and_is_success() {
    let f = Fake::start();
    let c = client(&f);
    let s = c
        .begin(BeginRequest {
            mode: Mode::Upload,
            kind: Kind::Daily,
            manual: false,
        })
        .unwrap();
    c.put_manifest(&s, &[1u8; 40]).unwrap();
    assert!(!c.commit(&s, &[]).unwrap().already_committed);
    assert!(c.commit(&s, &[]).unwrap().already_committed);

    // The race the server cannot resolve (409 already_committed) does not fail the run.
    let lib = library();
    f.fault(
        "POST /v1/backup/commit",
        409,
        serde_json::json!({"error": "already_committed"}),
    );
    verified(run(&f, &lib, false));
}

#[test]
fn a_chunk_that_does_not_open_after_commit_is_not_verified() {
    let f = Fake::start();
    let lib = library();
    f.state.lock().unwrap().corrupt_on_get = true;
    match run(&f, &lib, false) {
        Err(BackupError::Tampered(_)) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(f.count("POST /v1/backup/verify"), 0);
    assert!(f.state.lock().unwrap().verified.is_empty());
}

#[test]
fn busy_and_already_done_are_outcomes_not_failures_and_manual_skips_the_20_hour_rule() {
    let f = Fake::start();
    let lib = library();
    f.state.lock().unwrap().slot_held_by_other = true;
    assert_eq!(run(&f, &lib, false).unwrap(), RunOutcome::Busy);
    f.state.lock().unwrap().slot_held_by_other = false;
    f.state.lock().unwrap().already_done = true;
    assert_eq!(run(&f, &lib, false).unwrap(), RunOutcome::AlreadyDone);
    verified(run(&f, &lib, true));
    assert_eq!(f.state.lock().unwrap().verified.len(), 1);
}

#[test]
fn a_401_right_after_begin_is_retried_once_then_it_is_a_real_failure() {
    let f = Fake::start();
    let lib = library();
    f.state.lock().unwrap().object_401s = 1;
    verified(run(&f, &lib, false));

    let f = Fake::start();
    f.state.lock().unwrap().object_401s = 2;
    match run(&f, &lib, false) {
        Err(BackupError::Server(ServerError::SessionExpired)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_single_row_over_the_server_limit_is_too_large_before_any_upload_of_it() {
    let f = Fake::start();
    let lib = library();
    // Random printable text compresses to about 82 percent, so 22 MB seals to more than 16 MiB.
    let big: String = {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        (0..22 * 1024 * 1024)
            .map(|_| rng.gen_range(b' '..=b'~') as char)
            .collect()
    };
    capture(lib.s(), OLD, 900, &big);
    match run(&f, &lib, false) {
        Err(BackupError::TooLarge(_)) => {}
        other => panic!("{other:?}"),
    }
    assert!(f.state.lock().unwrap().verified.is_empty());
}

// ---- restore ----

#[test]
fn a_hosted_backup_restores_into_a_new_library() {
    let f = Fake::start();
    let lib = library();
    let report = verified(run(&f, &lib, false));
    let c = client(&f);
    let snaps = c.snapshots().unwrap();
    assert_eq!(snaps.account_id, ACCOUNT_ID);
    assert_eq!(snaps.snapshots.len(), 1);
    assert_eq!(snaps.snapshots[0].id, report.snapshot_id);
    let (session, manifest) =
        open_remote_snapshot(&c, &keys(), &snaps.snapshots[0].id, APP).unwrap();
    let dest = lib.dir.path().join("restored.sqlite");
    let mut source = HttpSource {
        client: &c,
        session: &session,
    };
    backup::restore_snapshot(
        &backup::RestoreRequest {
            dest_library: &dest,
            dest_key: None,
            models_dir: &lib.models(),
            new_device_id: NEW,
            app_version: APP,
            account_id: &session.account_id,
        },
        &keys(),
        &manifest,
        &mut source,
        &mut Hooks::default(),
    )
    .unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    assert_eq!(dump(&lib.raw(), "items"), dump(&dst, "items"));
}

#[test]
fn a_manifest_sealed_under_another_key_does_not_open() {
    let f = Fake::start();
    let lib = library();
    let r = verified(run(&f, &lib, false));
    match open_remote_snapshot(&client(&f), &other_keys(), &r.snapshot_id, APP) {
        Err(BackupError::Tampered(_)) => {}
        other => panic!("{:?}", other.err()),
    }
}

// ---- recovery ----

#[test]
fn recovery_enrol_opens_the_group_key_only_with_the_right_words() {
    let f = Fake::start();
    let c = client(&f);
    let rk = RecoveryKey::generate();
    let gk = sync::GroupKey::from_bytes([42u8; 32]);
    recovery_set_first(&c, &rk, &gk, ACCOUNT_ID, 1).unwrap();

    let got = recover_enrol(&c, &rk, "DEVICE-KEY==", Some("macos")).unwrap();
    assert_eq!(got.group_key.to_bytes(), [42u8; 32]);
    assert_eq!(got.account_id, ACCOUNT_ID);

    // Typed words that are valid but wrong: the server refuses the proof and counts it.
    let wrong = RecoveryKey::generate();
    for _ in 0..5 {
        match recover_enrol(&c, &wrong, "DEVICE-KEY==", None) {
            Err(BackupError::Server(ServerError::ChallengeInvalid)) => {}
            other => panic!("{:?}", other.err()),
        }
    }
    match recover_enrol(&c, &rk, "DEVICE-KEY==", None) {
        Err(BackupError::Server(ServerError::RecoveryPaused {
            retry_after_s: Some(600),
        })) => {}
        other => panic!("{:?}", other.err()),
    }
}

#[test]
fn replacing_the_recovery_key_needs_a_proof_from_the_current_key() {
    let f = Fake::start();
    let c = client(&f);
    let (a, b) = (RecoveryKey::generate(), RecoveryKey::generate());
    let gk = sync::GroupKey::from_bytes([42u8; 32]);
    recovery_set_first(&c, &a, &gk, ACCOUNT_ID, 1).unwrap();
    // No proof: refused.
    match recovery_set_first(&c, &b, &gk, ACCOUNT_ID, 1) {
        Err(BackupError::Server(ServerError::RecoveryProofRequired)) => {}
        other => panic!("{:?}", other.err()),
    }
    // A proof by the wrong current key: refused. By the right one: accepted, and only the new key enrols.
    match recovery_replace(&c, &b, &b, &gk, ACCOUNT_ID, "DEVICE-KEY==", 1) {
        Err(BackupError::Server(ServerError::ChallengeInvalid)) => {}
        other => panic!("{:?}", other.err()),
    }
    // `version` is the wrap format (the blob's first byte), not a counter: the Worker refuses anything else.
    assert!(recovery_replace(&c, &a, &b, &gk, ACCOUNT_ID, "DEVICE-KEY==", 2).is_err());
    recovery_replace(&c, &a, &b, &gk, ACCOUNT_ID, "DEVICE-KEY==", 1).unwrap();
    assert!(recover_enrol(&c, &a, "DEVICE-KEY==", None).is_err());
    assert_eq!(
        recover_enrol(&c, &b, "DEVICE-KEY==", None)
            .unwrap()
            .group_key
            .to_bytes(),
        [42u8; 32]
    );
}

/// Issue 1383: confirming the key on file is replacing it with itself. The current key signs, the same key is stored,
/// and it still enrols; someone holding another key cannot do it.
#[test]
fn confirming_the_recovery_key_saves_the_same_key_with_a_proof_from_it() {
    let f = Fake::start();
    let c = client(&f);
    let (a, other) = (RecoveryKey::generate(), RecoveryKey::generate());
    let gk = sync::GroupKey::from_bytes([42u8; 32]);
    recovery_set_first(&c, &a, &gk, ACCOUNT_ID, 1).unwrap();
    match recovery_replace(&c, &other, &other, &gk, ACCOUNT_ID, "DEVICE-KEY==", 1) {
        Err(BackupError::Server(ServerError::ChallengeInvalid)) => {}
        other => panic!("{:?}", other.err()),
    }
    recovery_replace(&c, &a, &a, &gk, ACCOUNT_ID, "DEVICE-KEY==", 1).unwrap();
    assert_eq!(
        recover_enrol(&c, &a, "DEVICE-KEY==", None)
            .unwrap()
            .group_key
            .to_bytes(),
        [42u8; 32]
    );
    assert!(recover_enrol(&c, &other, "DEVICE-KEY==", None).is_err());
}

/// Issue 1383: after a restore the key is confirmed with the server's own bytes, so nothing about it changes there.
#[test]
fn confirming_after_an_enrolment_sends_the_servers_own_blob_back() {
    let f = Fake::start();
    let c = client(&f);
    let rk = RecoveryKey::generate();
    let gk = sync::GroupKey::from_bytes([42u8; 32]);
    recovery_set_first(&c, &rk, &gk, ACCOUNT_ID, 1).unwrap();
    let before = f.state.lock().unwrap().recovery.clone();
    let got = recover_enrol(&c, &rk, "DEVICE-KEY==", None).unwrap();
    recovery_confirm_enrolled(&c, &rk, &got.recovery_blob, got.recovery_version, "DEVICE-KEY==").unwrap();
    assert_eq!(f.state.lock().unwrap().recovery, before);
    assert_eq!(f.count("POST /v1/recovery/put"), 2, "the first save and the confirm");
}

/// A put that carries a proof is sent once: the proof is used up, so a retry would read as a wrong key.
#[test]
fn a_put_with_a_proof_is_never_sent_twice() {
    let f = Fake::start();
    let c = client(&f);
    let rk = RecoveryKey::generate();
    let gk = sync::GroupKey::from_bytes([42u8; 32]);
    recovery_set_first(&c, &rk, &gk, ACCOUNT_ID, 1).unwrap();
    let before = f.count("POST /v1/recovery/put");
    f.fault("POST /v1/recovery/put", 503, serde_json::json!({"error": "down"}));
    assert!(recovery_replace(&c, &rk, &rk, &gk, ACCOUNT_ID, "DEVICE-KEY==", 1).is_err());
    assert_eq!(f.count("POST /v1/recovery/put") - before, 1);
}

#[test]
fn status_decodes_what_the_server_said() {
    let f = Fake::start();
    let st = client(&f).status().unwrap();
    assert!(st.available && st.eligible);
    assert_eq!(st.access, "full");
    assert_eq!(st.account_id, ACCOUNT_ID);
    assert!(!st.recovery_key.exists);
}

#[test]
fn remove_all_deletes_every_snapshot_and_says_when_it_is_done() {
    let f = Fake::start();
    let c = client(&f);
    let r = c.remove_all().unwrap();
    assert!(r.done);
    assert_eq!(c.snapshots().unwrap().snapshots.len(), 0);
    assert_eq!(f.count("POST /v1/backup/remove_all"), 1);
}

#[test]
fn remove_all_answers_busy_while_an_upload_holds_the_slot_and_more_when_it_is_not_done() {
    let f = Fake::start();
    f.state.lock().unwrap().slot_held_by_other = true;
    assert_eq!(client(&f).remove_all().unwrap_err(), ServerError::UploadInProgress);
    f.state.lock().unwrap().slot_held_by_other = false;
    f.fault("POST /v1/backup/remove_all", 429, serde_json::json!({"error": "rate_limited"}));
    assert!(matches!(client(&f).remove_all(), Err(ServerError::RecoveryPaused { .. })));
}

// ---- every server answer ----

fn status_error(status: u16, body: serde_json::Value) -> ServerError {
    let f = Fake::start();
    // Enough copies that a retried status still shows up at the end.
    for _ in 0..6 {
        f.fault("POST /v1/backup/status", status, body.clone());
    }
    client(&f).status().unwrap_err()
}

#[test]
fn every_server_answer_maps_to_one_error() {
    use serde_json::json;
    use ServerError::*;
    let cases: Vec<(u16, serde_json::Value, ServerError)> = vec![
        (
            403,
            json!({"error": "backups_not_available", "reason": "free_plan", "message": "Included in Plus."}),
            NotAvailable {
                reason: "free_plan".into(),
                message: "Included in Plus.".into(),
            },
        ),
        (
            403,
            json!({"error": "backups_not_available", "reason": "not_rolled_out"}),
            NotRolledOut,
        ),
        (
            403,
            json!({"error": "backup_cap_reached"}),
            CapReached { retired: false },
        ),
        (
            403,
            json!({"error": "backup_cap_reached", "reason": "retired_bytes"}),
            CapReached { retired: true },
        ),
        (
            403,
            json!({"error": "recovery_proof_required"}),
            RecoveryProofRequired,
        ),
        (403, json!({"error": "challenge_invalid"}), ChallengeInvalid),
        (
            403,
            json!({"error": "recovery_proof_invalid"}),
            ChallengeInvalid,
        ),
        (
            403,
            json!({"error": "device revoked"}),
            Forbidden("device revoked".into()),
        ),
        (
            404,
            json!({"error": "recovery_unavailable"}),
            RecoveryUnavailable,
        ),
        (404, json!({"error": "not_found"}), NotFound),
        (409, json!({"error": "already_done"}), AlreadyDone),
        (409, json!({"error": "too_many_series"}), TooManySeries),
        (
            409,
            json!({"error": "upload_in_progress"}),
            UploadInProgress,
        ),
        (409, json!({"error": "manifest_missing"}), ManifestMissing),
        (409, json!({"error": "missing_chunks"}), MissingChunks),
        (409, json!({"error": "already_committed"}), AlreadyCommitted),
        (
            409,
            json!({"error": "device_unavailable"}),
            DeviceUnavailable,
        ),
        (413, json!({"error": "too_large"}), TooLarge),
        (
            429,
            json!({"error": "rate_limited"}),
            RecoveryPaused {
                retry_after_s: None,
            },
        ),
        (503, json!({"error": "backups_unavailable"}), Unavailable),
        (401, json!({"error": "unauthorized"}), Unauthorized),
        (
            400,
            json!({"error": "bad_object"}),
            Other {
                status: 400,
                code: "bad_object".into(),
            },
        ),
    ];
    for (status, body, want) in cases {
        let got = status_error(status, body.clone());
        assert_eq!(got, want, "{status} {body}");
        assert!(!got.retryable());
        assert!(!got.user_code().is_empty());
    }
}

#[test]
fn only_network_errors_and_5xx_are_retried() {
    // A 409 is asked once.
    let f = Fake::start();
    f.fault(
        "POST /v1/backup/status",
        409,
        serde_json::json!({"error": "upload_in_progress"}),
    );
    let _ = client(&f).status();
    assert_eq!(f.count("POST /v1/backup/status"), 1);
    // A 500 is asked six times, then reported.
    let f = Fake::start();
    for _ in 0..8 {
        f.fault("POST /v1/backup/status", 500, serde_json::json!({}));
    }
    assert_eq!(client(&f).status().unwrap_err(), ServerError::Server(500));
    assert_eq!(f.count("POST /v1/backup/status"), 6);
    // A 500 that clears is retried into success.
    let f = Fake::start();
    f.fault("POST /v1/backup/status", 503, serde_json::json!({}));
    assert!(client(&f).status().is_ok());
}

static SLEPT: std::sync::Mutex<Vec<std::time::Duration>> = std::sync::Mutex::new(Vec::new());

#[test]
fn network_errors_back_off_with_doubling_delays_then_give_up() {
    let c = BackupClient::new("http://127.0.0.1:1", Box::new(TestAuth)).with_retry(RetryPolicy {
        attempts: 6,
        base_delay: std::time::Duration::from_millis(500),
        sleep: |d| SLEPT.lock().unwrap().push(d),
    });
    assert_eq!(c.status().unwrap_err(), ServerError::Network);
    let ms: Vec<u128> = SLEPT
        .lock()
        .unwrap()
        .iter()
        .map(|d| d.as_millis())
        .collect();
    assert_eq!(ms, vec![500, 1000, 2000, 4000, 8000]);
}

#[test]
fn a_bad_id_token_is_unauthorized_not_retried() {
    struct Bad;
    impl AuthSource for Bad {
        fn auth(&self) -> Result<Auth, ServerError> {
            Ok(Auth {
                id_token: "expired".into(),
                device_public_key: "k".into(),
            })
        }
    }
    let f = Fake::start();
    let c = BackupClient::new(&f.url, Box::new(Bad)).with_retry(RetryPolicy::instant());
    assert_eq!(c.status().unwrap_err(), ServerError::Unauthorized);
    assert_eq!(f.count("POST /v1/backup/status"), 1);
}

#[test]
fn chunk_cap_keeps_every_sealed_chunk_under_the_server_limit() {
    let lib = library();
    // About 40 MB of poorly compressible text in rows that fit under the cap.
    for n in 0..30 {
        let text: String = (0..1_300_000u32)
            .map(|i| {
                (b'!' + (((i ^ (n * 7919)).wrapping_mul(2654435761) >> 13) % 90) as u8) as char
            })
            .collect();
        capture(lib.s(), OLD, 1000 + n as i64, &text);
    }
    let mut sink = backup::MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    assert!(out.manifest.chunk_ids().len() > 3);
    for sealed in sink.chunks.values() {
        assert!(
            sealed.len() < 16 * 1024 * 1024,
            "a chunk of {} bytes",
            sealed.len()
        );
    }
}

#[test]
fn start_fresh_sends_the_request_id_and_returns_the_new_database() {
    let f = Fake::start();
    let r = client(&f).start_fresh("7c1f0e0e-0000-4000-8000-000000000001").unwrap();
    assert_eq!(r.turso_database_url, "libsql://fresh.example");
    assert_eq!(f.count("POST /v1/backup/start_fresh"), 1);
}

#[test]
fn start_fresh_says_when_this_computer_may_not() {
    let f = Fake::start();
    f.fault("POST /v1/backup/start_fresh", 403, serde_json::json!({"error": "start_fresh_not_available"}));
    let e = client(&f).start_fresh("7c1f0e0e-0000-4000-8000-000000000002").unwrap_err();
    assert_eq!(e.user_code(), "start_fresh_not_available");
    f.fault("POST /v1/backup/start_fresh", 409, serde_json::json!({"error": "start_fresh_superseded"}));
    let e = client(&f).start_fresh("7c1f0e0e-0000-4000-8000-000000000003").unwrap_err();
    assert_eq!(e.user_code(), "start_fresh_superseded");
    f.fault("POST /v1/backup/start_fresh", 409, serde_json::json!({"error": "reset_in_progress"}));
    let e = client(&f).start_fresh("7c1f0e0e-0000-4000-8000-000000000004").unwrap_err();
    assert_eq!(e.user_code(), "reset_in_progress");
}
