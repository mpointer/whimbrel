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
