//! The hosted backup C ABI against the fake Worker of core/backup (never the live server), on a synthetic
//! library.

#[path = "../../backup/tests/common/fake_server.rs"]
mod fake_server;

use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_void};

use fake_server::{Fake, ID_TOKEN};
use serde_json::{json, Value};
use whimbrel_core::*;

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn take(p: *mut c_char) -> Value {
    assert!(!p.is_null());
    let text = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
    whimbrel_core_free_string(p);
    serde_json::from_str(&text).unwrap()
}

fn library(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("core-memory.sqlite");
    let store = memory::Store::open(&path, &dir.join("models")).unwrap();
    store.set_own_device_id("dev-1");
    for n in 0..30 {
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "dev-1".into(),
                ts_unix_ms: 1000 + n,
                app_bundle_id: "com.x".into(),
                window_title: "w".into(),
                url: None,
                text: format!("text {n}"),
                hash: n * 13 + 1,
                source: "ax".into(),
            })
            .unwrap()
            .unwrap();
    }
    path
}

fn request(f: &Fake, token: &str, extra: Value) -> CString {
    let mut v = json!({ "base_url": f.url, "id_token": token, "device_public_key": "DEVICE-KEY==" });
    for (k, val) in extra.as_object().cloned().unwrap_or_default() {
        v[k] = val;
    }
    c(&v.to_string())
}

fn run_request(f: &Fake, lib: &std::path::Path, scratch: &std::path::Path, manual: bool) -> CString {
    request(
        f,
        ID_TOKEN,
        json!({
            "library": lib.to_str().unwrap(), "scratch_dir": scratch.to_str().unwrap(), "device_id": "dev-1",
            "device_name": "Test Mac", "app_version": "1.0.0", "created_at_unix_ms": 1_700_000_000_000i64, "manual": manual,
        }),
    )
}

const GROUP_KEY: [u8; 32] = [7u8; 32];

fn run_hosted(req: &CString, cancel: *mut c_void) -> Value {
    take(whimbrel_backup_run(req.as_ptr(), GROUP_KEY.as_ptr(), 32, std::ptr::null(), 0, cancel, None, std::ptr::null_mut()))
}

#[test]
fn the_header_declares_every_hosted_function() {
    let header = include_str!("../include/whimbrel_core.h");
    for name in [
        "whimbrel_backup_status",
        "whimbrel_backup_remove_all",
        "whimbrel_backup_run",
        "whimbrel_backup_cancel_new",
        "whimbrel_backup_cancel_set",
        "whimbrel_backup_cancel_free",
        "whimbrel_backup_decide",
        "whimbrel_backup_health",
        "whimbrel_backup_scratch_needed",
        "whimbrel_backup_kv_get",
        "whimbrel_backup_kv_set",
        "whimbrel_backup_progress_fn",
        "whimbrel_backup_recovery_put_first",
        "whimbrel_recovery_make_file",
        "whimbrel_recovery_diagnose_words",
        "whimbrel_backup_recovery_probe",
        "whimbrel_backup_recover_enrol",
        "whimbrel_backup_recovery_confirm_enrolled",
        "whimbrel_backup_recovery_replace",
        "whimbrel_backup_restore_list",
        "whimbrel_backup_restore_check",
        "whimbrel_backup_restore_run",
        "whimbrel_backup_restore_clear_cache",
    ] {
        assert!(header.contains(name), "{name} is not in whimbrel_core.h");
    }
}

#[test]
fn status_returns_the_servers_fields() {
    let f = Fake::start();
    let out = take(whimbrel_backup_status(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["status"]["available"], true);
    assert_eq!(out["status"]["access"], "full");
    assert_eq!(out["status"]["recovery_key"]["exists"], false);
}

#[test]
fn remove_all_deletes_every_backup_and_says_it_is_done() {
    let f = Fake::start();
    let lib_dir = tempfile::tempdir().unwrap();
    let lib = library(lib_dir.path());
    let scratch = tempfile::tempdir().unwrap();
    assert_eq!(run_hosted(&run_request(&f, &lib, scratch.path(), true), std::ptr::null_mut())["outcome"], "verified");
    let out = take(whimbrel_backup_remove_all(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["done"], true);
    assert_eq!(f.count("POST /v1/backup/remove_all"), 1);
    let status = take(whimbrel_backup_status(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(status["status"]["last_backup_at"], Value::Null, "{status}");
}

#[test]
fn remove_all_says_busy_while_an_upload_holds_the_slot_and_rejects_a_bad_request() {
    let f = Fake::start();
    f.state.lock().unwrap().slot_held_by_other = true;
    let out = take(whimbrel_backup_remove_all(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(out["ok"], false);
    assert_eq!(out["code"], "busy", "{out}");
    assert_eq!(take(whimbrel_backup_remove_all(std::ptr::null()))["code"], "invalid");
    assert_eq!(take(whimbrel_backup_remove_all(c("{}").as_ptr()))["code"], "invalid");
}

#[test]
fn a_request_without_a_token_is_invalid_and_a_bad_token_has_a_server_code() {
    let f = Fake::start();
    let bare = c(&json!({ "base_url": f.url }).to_string());
    assert_eq!(take(whimbrel_backup_status(bare.as_ptr()))["code"], "invalid");
    assert_eq!(take(whimbrel_backup_status(std::ptr::null()))["code"], "invalid");
    let bad = take(whimbrel_backup_status(request(&f, "wrong-token", json!({})).as_ptr()));
    assert_eq!(bad["ok"], false);
    assert_eq!(bad["code"], "signed_out", "{bad}");
}

#[test]
fn a_backup_run_is_verified_then_reports_already_done_and_busy() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let req = run_request(&f, &lib, &scratch, false);

    let first = run_hosted(&req, std::ptr::null_mut());
    assert_eq!(first["ok"], true, "{first}");
    assert_eq!(first["outcome"], "verified");
    assert!(first["report"]["chunks_uploaded"].as_u64().unwrap() > 0);
    assert!(first["report"]["chunks_checked"].as_u64().unwrap() > 0);

    f.state.lock().unwrap().already_done = true;
    assert_eq!(run_hosted(&req, std::ptr::null_mut())["outcome"], "already_done");
    f.state.lock().unwrap().already_done = false;
    f.state.lock().unwrap().slot_held_by_other = true;
    assert_eq!(run_hosted(&req, std::ptr::null_mut())["outcome"], "busy");
}

#[test]
fn back_up_now_goes_through_when_a_daily_one_exists() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    f.state.lock().unwrap().already_done = true;
    let scheduled = run_hosted(&run_request(&f, &lib, &scratch, false), std::ptr::null_mut());
    assert_eq!(scheduled["outcome"], "already_done");
    let manual = run_hosted(&run_request(&f, &lib, &scratch, true), std::ptr::null_mut());
    assert_eq!(manual["outcome"], "verified", "{manual}");
}

extern "C" fn count_progress(json: *const c_char, ctx: *mut c_void) {
    let line = unsafe { CStr::from_ptr(json) }.to_str().unwrap();
    let v: Value = serde_json::from_str(line).unwrap();
    assert!(v["tables_total"].as_u64().unwrap() >= 1);
    unsafe { *(ctx as *mut u32) += 1 };
}

#[test]
fn progress_arrives_while_the_run_goes() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let mut seen: u32 = 0;
    let req = run_request(&f, &lib, &scratch, false);
    let out = take(whimbrel_backup_run(
        req.as_ptr(), GROUP_KEY.as_ptr(), 32, std::ptr::null(), 0, std::ptr::null_mut(),
        Some(count_progress), &mut seen as *mut u32 as *mut c_void,
    ));
    assert_eq!(out["outcome"], "verified", "{out}");
    assert!(seen > 0, "no progress line arrived");
}

#[test]
fn a_cancelled_run_stops_with_the_cancelled_code_and_commits_nothing() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let flag = whimbrel_backup_cancel_new();
    whimbrel_backup_cancel_set(flag);
    let out = run_hosted(&run_request(&f, &lib, &scratch, false), flag);
    whimbrel_backup_cancel_free(flag);
    assert_eq!(out["ok"], false);
    assert_eq!(out["code"], "cancelled", "{out}");
    assert!(f.state.lock().unwrap().committed.is_empty());
}

#[test]
fn a_run_needs_a_32_byte_sync_key_and_never_echoes_the_token() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    let req = run_request(&f, &lib, &scratch, false);
    let short = take(whimbrel_backup_run(req.as_ptr(), GROUP_KEY.as_ptr(), 16, std::ptr::null(), 0, std::ptr::null_mut(), None, std::ptr::null_mut()));
    assert_eq!(short["code"], "invalid");
    let none = take(whimbrel_backup_run(req.as_ptr(), std::ptr::null(), 0, std::ptr::null(), 0, std::ptr::null_mut(), None, std::ptr::null_mut()));
    assert_eq!(none["code"], "invalid");
    let bad = request(&f, "secret-token-xyz", json!({
        "library": lib.to_str().unwrap(), "scratch_dir": scratch.to_str().unwrap(), "device_id": "dev-1",
        "device_name": "Test Mac", "app_version": "1.0.0",
    }));
    let out = run_hosted(&bad, std::ptr::null_mut()).to_string();
    assert!(!out.contains("secret-token-xyz"), "the token came back in {out}");
}

#[test]
fn decide_follows_the_schedule_rules() {
    let now: i64 = 1_800_000_000_000;
    let hour = 3_600_000i64;
    let state = |extra: Value| {
        let mut v = json!({ "enabled": true, "key_confirmed": true, "last_verified_ms": now - 21 * hour, "attempts_today": 0, "failures_in_row": 0 });
        for (k, val) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = val;
        }
        c(&v.to_string())
    };
    let cond = |extra: Value| {
        let mut v = json!({ "signed_in": true, "on_ac": true, "asleep": false, "free_disk_bytes": 10_000, "scratch_needed_bytes": 1_000, "metered": false });
        for (k, val) in extra.as_object().cloned().unwrap_or_default() {
            v[k] = val;
        }
        c(&v.to_string())
    };
    let d = |s: &CString, k: &CString, manual: bool| take(whimbrel_backup_decide(now, s.as_ptr(), k.as_ptr(), manual));
    assert_eq!(d(&state(json!({})), &cond(json!({})), false)["decision"], "run");
    assert_eq!(d(&state(json!({ "last_verified_ms": now - 3 * hour })), &cond(json!({})), false)["wait"], "not_due");
    assert_eq!(d(&state(json!({})), &cond(json!({ "on_ac": false })), false)["wait"], "power");
    // Back up now skips the power rule and the 20 hour rule, never the facts that make it impossible.
    assert_eq!(d(&state(json!({ "last_verified_ms": now - hour })), &cond(json!({ "on_ac": false })), true)["decision"], "run");
    assert_eq!(d(&state(json!({})), &cond(json!({ "signed_in": false })), true)["wait"], "signed_out");
    let disk = d(&state(json!({})), &cond(json!({ "free_disk_bytes": 100 })), false);
    assert_eq!(disk["wait"], "disk");
    assert_eq!(disk["needed_bytes"], 1200);
    let backoff = d(&state(json!({ "failures_in_row": 1, "last_attempt_ms": now - 1000 })), &cond(json!({})), false);
    assert_eq!(backoff["wait"], "backoff");
    assert_eq!(backoff["until_ms"], now - 1000 + 5 * 60 * 1000);
    assert_eq!(d(&state(json!({ "enabled": false })), &cond(json!({})), false)["wait"], "off");
    assert_eq!(d(&state(json!({ "key_confirmed": false })), &cond(json!({})), false)["wait"], "needs_key");
    assert_eq!(d(&state(json!({ "attempts_today": 6 })), &cond(json!({})), false)["wait"], "daily_limit");
    assert_eq!(d(&state(json!({})), &cond(json!({ "asleep": true })), false)["wait"], "asleep");
    assert_eq!(take(whimbrel_backup_decide(now, c("not json").as_ptr(), cond(json!({})).as_ptr(), false))["code"], "invalid");
}

#[test]
fn health_has_the_words_the_card_shows() {
    let now: i64 = 1_800_000_000_000;
    let day = 86_400_000i64;
    let h = |last: i64, fails: u32| take(whimbrel_backup_health(now, last, fails))["health"].as_str().unwrap().to_string();
    assert_eq!(h(-1, 0), "no_backup_yet");
    assert_eq!(h(now - day, 0), "healthy");
    assert_eq!(h(now - 3 * day, 0), "behind");
    assert_eq!(h(now - 8 * day, 0), "overdue");
    assert_eq!(h(now - day, 3), "failing");
}

#[test]
fn scratch_needed_counts_the_library_file() {
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let out = take(whimbrel_backup_scratch_needed(c(lib.to_str().unwrap()).as_ptr()));
    assert!(out["bytes"].as_u64().unwrap() >= std::fs::metadata(&lib).unwrap().len());
}

#[test]
fn the_kv_only_touches_backup_keys() {
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let handle = whimbrel_memory_open(c(lib.to_str().unwrap()).as_ptr(), c(dir.path().join("models").to_str().unwrap()).as_ptr());
    assert!(!handle.is_null());
    let key = c("backup:failures_in_row");
    assert!(take(whimbrel_backup_kv_get(handle, key.as_ptr()))["value"].is_null());
    assert_eq!(take(whimbrel_backup_kv_set(handle, key.as_ptr(), c("2").as_ptr()))["ok"], true);
    assert_eq!(take(whimbrel_backup_kv_get(handle, key.as_ptr()))["value"], "2");
    assert_eq!(take(whimbrel_backup_kv_set(handle, key.as_ptr(), std::ptr::null()))["ok"], true);
    assert!(take(whimbrel_backup_kv_get(handle, key.as_ptr()))["value"].is_null());
    let other = c("client_retention:x");
    assert_eq!(take(whimbrel_backup_kv_get(handle, other.as_ptr()))["code"], "invalid");
    assert_eq!(take(whimbrel_backup_kv_set(handle, other.as_ptr(), c("1").as_ptr()))["code"], "invalid");
    whimbrel_memory_close(handle);
    assert!(whimbrel_backup_kv_get(std::ptr::null_mut(), key.as_ptr()).is_null());
}

fn take_secret(p: *mut c_char) -> Value {
    assert!(!p.is_null());
    let text = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
    whimbrel_core_free_secret_string(p);
    serde_json::from_str(&text).unwrap()
}

fn new_words() -> Vec<String> {
    let out = take_secret(whimbrel_recovery_key_generate());
    out["words"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

#[test]
fn a_first_recovery_key_is_stored_locked_and_opens_with_the_words_only() {
    let f = Fake::start();
    let words = new_words();
    let words_json = c(&serde_json::to_string(&words).unwrap());
    let req = request(&f, ID_TOKEN, json!({ "account_id": fake_server::ACCOUNT_ID }));
    let out = take(whimbrel_backup_recovery_put_first(req.as_ptr(), words_json.as_ptr(), GROUP_KEY.as_ptr(), 32));
    assert_eq!(out["ok"], true, "{out}");
    // The server got the locked group key, never the words.
    let (blob, verifier) = f.state.lock().unwrap().recovery.clone().unwrap();
    assert_eq!(verifier.len(), 32);
    // One request, with nothing but the route in its path. Searching the path for each word failed
    // at random: "put", "over", "cover" and "very" are all recovery words inside this route.
    assert_eq!(f.state.lock().unwrap().log, ["POST /v1/recovery/put"]);
    let blob_b64 = {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(&blob)
    };
    let opened = take_secret(whimbrel_recovery_unwrap_group_key(
        words_json.as_ptr(),
        c(&blob_b64).as_ptr(),
        c(fake_server::ACCOUNT_ID).as_ptr(),
    ));
    assert_eq!(opened["ok"], true, "{opened}");
    // A second first-time put is refused: replacing needs the current key.
    let again = take(whimbrel_backup_recovery_put_first(req.as_ptr(), words_json.as_ptr(), GROUP_KEY.as_ptr(), 32));
    assert_eq!(again["code"], "proof_required", "{again}");
}

#[test]
fn a_first_recovery_put_needs_good_words_a_sync_key_and_an_account() {
    let f = Fake::start();
    let words_json = c(&serde_json::to_string(&new_words()).unwrap());
    let req = request(&f, ID_TOKEN, json!({ "account_id": fake_server::ACCOUNT_ID }));
    let bad_words = c(&serde_json::to_string(&vec!["abandon"; 24]).unwrap());
    assert_eq!(take(whimbrel_backup_recovery_put_first(req.as_ptr(), bad_words.as_ptr(), GROUP_KEY.as_ptr(), 32))["ok"], false);
    assert_eq!(take(whimbrel_backup_recovery_put_first(req.as_ptr(), words_json.as_ptr(), GROUP_KEY.as_ptr(), 16))["code"], "invalid");
    let no_account = request(&f, ID_TOKEN, json!({}));
    assert_eq!(take(whimbrel_backup_recovery_put_first(no_account.as_ptr(), words_json.as_ptr(), GROUP_KEY.as_ptr(), 32))["code"], "invalid");
    assert!(f.state.lock().unwrap().recovery.is_none());
}

#[test]
fn the_recovery_file_is_sealed_and_never_holds_the_words() {
    let words = new_words();
    let words_json = c(&serde_json::to_string(&words).unwrap());
    let out = take_secret(whimbrel_recovery_make_file(words_json.as_ptr(), c("a long enough passphrase").as_ptr()));
    assert_eq!(out["ok"], true, "{out}");
    let file = out["file"].as_str().unwrap();
    assert!(file.starts_with("whimbrel-account-recovery 1\n"));
    assert!(!words.iter().any(|w| file.contains(&format!(" {w} "))));
    let short = take_secret(whimbrel_recovery_make_file(words_json.as_ptr(), c("short").as_ptr()));
    assert_eq!(short["code"], "invalid");
}

// ---- restore on a new computer (c3) ----

fn words_of(rk: &backup::recovery::RecoveryKey) -> CString {
    c(&serde_json::to_string(&rk.to_words()).unwrap())
}

fn set_first_key(f: &Fake, rk: &backup::recovery::RecoveryKey) {
    let out = take(whimbrel_backup_recovery_put_first(
        request(f, ID_TOKEN, json!({ "account_id": "acct-1" })).as_ptr(),
        words_of(rk).as_ptr(),
        GROUP_KEY.as_ptr(),
        32,
    ));
    assert_eq!(out["ok"], true, "{out}");
}

fn enrol(f: &Fake, words: &CString) -> Value {
    take(whimbrel_backup_recover_enrol(
        request(f, ID_TOKEN, json!({ "platform": "mac" })).as_ptr(),
        words.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
    ))
}

#[test]
fn the_local_word_check_names_a_position_or_a_checksum_and_never_echoes_a_word() {
    let rk = backup::recovery::RecoveryKey::generate();
    let good = take(whimbrel_recovery_diagnose_words(words_of(&rk).as_ptr()));
    assert_eq!(good["ok"], true);
    let mut w = rk.to_words();
    w[6] = "zzzzzz".into();
    let bad = take(whimbrel_recovery_diagnose_words(c(&serde_json::to_string(&w).unwrap()).as_ptr()));
    assert_eq!((bad["code"].as_str(), bad["word"].as_u64()), (Some("bad_word"), Some(7)));
    assert!(!bad.to_string().contains("zzzzzz"));
    let short = take(whimbrel_recovery_diagnose_words(c(&serde_json::to_string(&rk.to_words()[..5]).unwrap()).as_ptr()));
    assert_eq!(short["code"], "bad_checksum");
}

#[test]
fn the_probe_finds_a_key_for_a_computer_the_server_has_not_approved() {
    let f = Fake::start();
    let none = take(whimbrel_backup_recovery_probe(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(none["code"], "no_recovery_key", "{none}");
    set_first_key(&f, &backup::recovery::RecoveryKey::generate());
    let some = take(whimbrel_backup_recovery_probe(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!((some["ok"].as_bool(), some["account_id"].as_str()), (Some(true), Some("acct-1")));
}

#[test]
fn enrol_opens_the_group_key_from_the_words_or_from_the_file() {
    let f = Fake::start();
    let rk = backup::recovery::RecoveryKey::generate();
    set_first_key(&f, &rk);
    let got = enrol(&f, &words_of(&rk));
    assert_eq!(got["ok"], true, "{got}");
    use base64::Engine as _;
    let gk = base64::engine::general_purpose::STANDARD.decode(got["group_key_base64"].as_str().unwrap()).unwrap();
    assert_eq!(gk, GROUP_KEY);
    assert_eq!(got["account_id"], "acct-1");
    assert!(got["turso_token"].as_str().is_some() && got["turso_database_url"].as_str().is_some());

    let file = rk.sealed_file("a long enough passphrase").unwrap();
    let by_file = |pass: &str| {
        take(whimbrel_backup_recover_enrol(
            request(&f, ID_TOKEN, json!({})).as_ptr(),
            std::ptr::null(),
            c(&file).as_ptr(),
            c(pass).as_ptr(),
        ))
    };
    assert_eq!(by_file("a long enough passphrase")["ok"], true);
    let wrong = by_file("not the passphrase at all");
    assert_eq!(wrong["code"], "wrong_passphrase");
    assert!(!wrong.to_string().contains("not the passphrase"));
}

#[test]
fn a_wrong_key_is_the_fixed_code_five_times_then_the_pause_with_its_length() {
    let f = Fake::start();
    set_first_key(&f, &backup::recovery::RecoveryKey::generate());
    let wrong = words_of(&backup::recovery::RecoveryKey::generate());
    for _ in 0..5 {
        assert_eq!(enrol(&f, &wrong)["code"], "wrong_key");
    }
    let paused = enrol(&f, &wrong);
    assert_eq!(paused["code"], "recovery_paused", "{paused}");
    assert_eq!(paused["retry_after_s"], 600);
}

#[test]
fn list_check_and_restore_a_snapshot_under_a_new_device_and_key() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    assert_eq!(run_hosted(&run_request(&f, &lib, &scratch, true), std::ptr::null_mut())["outcome"], "verified");

    let listed = take(whimbrel_backup_restore_list(request(&f, ID_TOKEN, json!({ "app_version": "1.0.0" })).as_ptr(), GROUP_KEY.as_ptr(), 32));
    assert_eq!(listed["ok"], true, "{listed}");
    let row = &listed["snapshots"][0];
    assert_eq!((row["device_name"].as_str(), row["state"].as_str()), (Some("Test Mac"), Some("openable")));
    let id = row["id"].as_str().unwrap().to_string();

    let cache = dir.path().join("cache");
    let dest = dir.path().join("restored.sqlite");
    let body = json!({
        "snapshot_id": id, "app_version": "1.0.0", "cache_dir": cache.to_str().unwrap(),
        "dest_library": dest.to_str().unwrap(), "models_dir": dir.path().join("models").to_str().unwrap(),
        "new_device_id": "dev-new",
    });
    let mut checked: u64 = 0;
    extern "C" fn last_bytes(json: *const c_char, ctx: *mut c_void) {
        let v: Value = serde_json::from_str(unsafe { CStr::from_ptr(json) }.to_str().unwrap()).unwrap();
        unsafe { *(ctx as *mut u64) = v["bytes_done"].as_u64().unwrap() };
    }
    let check = take(whimbrel_backup_restore_check(
        request(&f, ID_TOKEN, body.clone()).as_ptr(), GROUP_KEY.as_ptr(), 32, std::ptr::null_mut(),
        Some(last_bytes), &mut checked as *mut u64 as *mut c_void,
    ));
    assert_eq!(check["ok"], true, "{check}");
    assert!(checked > 0);

    let new_key = [9u8; 32];
    let done = take(whimbrel_backup_restore_run(
        request(&f, ID_TOKEN, body.clone()).as_ptr(), GROUP_KEY.as_ptr(), 32, new_key.as_ptr(), 32,
        std::ptr::null_mut(), None, std::ptr::null_mut(),
    ));
    // The library here is plain (no SQLCipher in this test build), so a keyed restore is refused cleanly
    // and a plain one works: either way the answer has the pinned shape and no file is left half made.
    if done["ok"] == true {
        assert!(dest.exists());
    } else {
        assert!(done["code"].is_string(), "{done}");
        assert!(!dest.exists());
    }
    if !dest.exists() {
        let plain = take(whimbrel_backup_restore_run(
            request(&f, ID_TOKEN, body).as_ptr(), GROUP_KEY.as_ptr(), 32, std::ptr::null(), 0,
            std::ptr::null_mut(), None, std::ptr::null_mut(),
        ));
        assert_eq!(plain["ok"], true, "{plain}");
        assert!(dest.exists() && !cache.exists());
    }
}

#[test]
fn a_restore_with_the_wrong_group_key_does_not_open_and_a_short_key_is_invalid() {
    let f = Fake::start();
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let scratch = dir.path().join("scratch");
    std::fs::create_dir_all(&scratch).unwrap();
    run_hosted(&run_request(&f, &lib, &scratch, true), std::ptr::null_mut());
    let other = [8u8; 32];
    let listed = take(whimbrel_backup_restore_list(request(&f, ID_TOKEN, json!({ "app_version": "1.0.0" })).as_ptr(), other.as_ptr(), 32));
    assert_eq!(listed["snapshots"][0]["state"], "unreadable", "{listed}");
    let short = take(whimbrel_backup_restore_list(request(&f, ID_TOKEN, json!({ "app_version": "1.0.0" })).as_ptr(), other.as_ptr(), 5));
    assert_eq!(short["code"], "invalid");
}

#[test]
fn start_fresh_returns_the_new_database_and_needs_a_request_id() {
    let f = Fake::start();
    let out = take(whimbrel_backup_start_fresh(
        request(&f, ID_TOKEN, json!({ "request_id": "7c1f0e0e-0000-4000-8000-000000000003" })).as_ptr(),
    ));
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(out["turso_database_url"], "libsql://fresh.example");
    assert_eq!(f.count("POST /v1/backup/start_fresh"), 1);
    let bad = take(whimbrel_backup_start_fresh(request(&f, ID_TOKEN, json!({})).as_ptr()));
    assert_eq!(bad["code"], "invalid", "{bad}");
    assert_eq!(f.count("POST /v1/backup/start_fresh"), 1, "no request id, no call");
}

fn replace(f: &Fake, current: &CString, new: Option<&CString>) -> Value {
    take(whimbrel_backup_recovery_replace(
        request(f, ID_TOKEN, json!({ "account_id": fake_server::ACCOUNT_ID })).as_ptr(),
        current.as_ptr(),
        std::ptr::null(),
        std::ptr::null(),
        new.map_or(std::ptr::null(), |n| n.as_ptr()),
        GROUP_KEY.as_ptr(),
        32,
    ))
}

#[test]
fn confirming_and_replacing_need_the_key_on_file() {
    let f = Fake::start();
    let old = backup::recovery::RecoveryKey::generate();
    let new = backup::recovery::RecoveryKey::generate();
    set_first_key(&f, &old);
    assert_eq!(replace(&f, &words_of(&new), None)["code"], "wrong_key");
    assert_eq!(replace(&f, &words_of(&old), None)["ok"], true);
    assert_eq!(replace(&f, &words_of(&old), Some(&words_of(&new)))["ok"], true);
    assert_eq!(replace(&f, &words_of(&old), None)["code"], "wrong_key");
    assert_eq!(replace(&f, &words_of(&new), None)["ok"], true);
}

#[test]
fn confirming_from_a_file_with_the_wrong_passphrase_sends_nothing() {
    let f = Fake::start();
    let rk = backup::recovery::RecoveryKey::generate();
    set_first_key(&f, &rk);
    let file = rk.sealed_file("a long enough passphrase").unwrap();
    let before = f.state.lock().unwrap().log.len();
    let by_file = |pass: &str| {
        take(whimbrel_backup_recovery_replace(
            request(&f, ID_TOKEN, json!({ "account_id": fake_server::ACCOUNT_ID })).as_ptr(),
            std::ptr::null(),
            c(&file).as_ptr(),
            c(pass).as_ptr(),
            std::ptr::null(),
            GROUP_KEY.as_ptr(),
            32,
        ))
    };
    assert_eq!(by_file("not the passphrase at all")["code"], "wrong_passphrase");
    assert_eq!(f.state.lock().unwrap().log.len(), before);
    assert_eq!(by_file("a long enough passphrase")["ok"], true);
}

#[test]
fn the_enrolment_can_be_confirmed_with_the_servers_own_blob() {
    let f = Fake::start();
    let rk = backup::recovery::RecoveryKey::generate();
    set_first_key(&f, &rk);
    let got = enrol(&f, &words_of(&rk));
    let held = f.state.lock().unwrap().recovery.clone().unwrap().0;
    let req = request(
        &f,
        ID_TOKEN,
        json!({ "recovery_blob": got["recovery_blob"], "recovery_version": got["recovery_version"] }),
    );
    let out = take(whimbrel_backup_recovery_confirm_enrolled(req.as_ptr(), words_of(&rk).as_ptr(), std::ptr::null(), std::ptr::null()));
    assert_eq!(out["ok"], true, "{out}");
    assert_eq!(f.state.lock().unwrap().recovery.clone().unwrap().0, held);
}
