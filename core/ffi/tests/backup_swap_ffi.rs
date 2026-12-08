//! The restore switch C ABI on real SQLite libraries in a temp folder (never the live library).

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use serde_json::{json, Value};
use whimbrel_core::*;

fn c(v: &Value) -> CString {
    CString::new(v.to_string()).unwrap()
}

fn take(p: *mut c_char) -> Value {
    assert!(!p.is_null());
    let text = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
    whimbrel_core_free_string(p);
    serde_json::from_str(&text).unwrap()
}

/// A real library file that says who it is, in its own `kv_meta`.
fn lib(path: &std::path::Path, models: &std::path::Path, who: &str) {
    drop(memory::Store::open(path, models).unwrap());
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.execute("INSERT INTO kv_meta (key, value) VALUES ('swap_test_who', ?1)", [who]).unwrap();
    conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
}

fn device_of(path: &std::path::Path, _models: &std::path::Path) -> String {
    let conn = rusqlite::Connection::open(path).unwrap();
    conn.query_row("SELECT value FROM kv_meta WHERE key = 'swap_test_who'", [], |r| r.get(0)).unwrap_or_default()
}

#[test]
fn stage_resume_keep_and_go_back_over_real_libraries() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let models = root.join("models");
    lib(&root.join("core-memory.sqlite"), &models, "old-dev");
    std::fs::create_dir_all(root.join("restore-staging")).unwrap();
    lib(&root.join("restore-staging/core-memory.restored.sqlite"), &models, "new-dev");
    let day = 86_400_000i64;
    let req = |extra: Value| {
        let mut v = json!({ "root": root, "library": "core-memory.sqlite", "staged": "restore-staging/core-memory.restored.sqlite", "kind": "go_back", "now_unix_ms": 10 * day });
        for (k, val) in extra.as_object().unwrap() {
            v[k] = val.clone();
        }
        v
    };
    let staged = take(whimbrel_backup_swap_stage(c(&req(json!({}))).as_ptr(), std::ptr::null(), 0));
    assert_eq!(staged["ok"], true, "{staged}");
    assert_eq!(staged["state"]["phase"], "ready");
    assert_eq!(device_of(&root.join("core-memory.sqlite"), &models), "old-dev", "nothing moved before the next launch");

    let resumed = take(whimbrel_backup_swap_resume(c(&json!({ "root": root, "now_unix_ms": 11 * day })).as_ptr(), std::ptr::null(), 0));
    assert_eq!(resumed["state"]["phase"], "active", "{resumed}");
    assert_eq!(device_of(&root.join("core-memory.sqlite"), &models), "new-dev");

    let again = take(whimbrel_backup_swap_act(c(&json!({ "root": root, "now_unix_ms": 12 * day, "action": "go_back" })).as_ptr()));
    assert_eq!(again["state"]["phase"], "going_back");
    let back = take(whimbrel_backup_swap_resume(c(&json!({ "root": root, "now_unix_ms": 13 * day })).as_ptr(), std::ptr::null(), 0));
    assert_eq!(back["state"]["phase"], "went_back");
    assert_eq!(device_of(&root.join("core-memory.sqlite"), &models), "old-dev", "the library you had is back");
    let status = take(whimbrel_backup_swap_status(CString::new(root.to_str().unwrap()).unwrap().as_ptr()));
    assert_eq!(status["state"]["phase"], "went_back");
}

#[test]
fn a_damaged_staged_library_is_refused_before_anything_moves() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    lib(&root.join("core-memory.sqlite"), &root.join("models"), "old-dev");
    std::fs::create_dir_all(root.join("restore-staging")).unwrap();
    std::fs::write(root.join("restore-staging/core-memory.restored.sqlite"), vec![7u8; 8192]).unwrap();
    let req = json!({ "root": root, "library": "core-memory.sqlite", "staged": "restore-staging/core-memory.restored.sqlite", "kind": "new_computer", "now_unix_ms": 1 });
    let out = take(whimbrel_backup_swap_stage(c(&req).as_ptr(), std::ptr::null(), 0));
    assert_eq!(out["ok"], false);
    assert_eq!(take(whimbrel_backup_swap_status(CString::new(root.to_str().unwrap()).unwrap().as_ptr()))["state"], Value::Null);
}
