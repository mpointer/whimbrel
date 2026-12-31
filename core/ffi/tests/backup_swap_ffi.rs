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

/// The live library after a restore of `kind` was switched to and kept. The restored library says it came from `OLD`.
fn kept_library(root: &std::path::Path, kind: &str) -> *mut StoreHandle {
    let models = root.join("models");
    lib(&root.join("core-memory.sqlite"), &models, "old-dev");
    std::fs::create_dir_all(root.join("restore-staging")).unwrap();
    let staged = root.join("restore-staging/core-memory.restored.sqlite");
    lib(&staged, &models, "new-dev");
    rusqlite::Connection::open(&staged)
        .unwrap()
        .execute_batch("INSERT INTO kv_meta (key, value) VALUES ('restore_former_device_id', 'OLD'); PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let req = json!({ "root": root, "library": "core-memory.sqlite", "staged": "restore-staging/core-memory.restored.sqlite", "kind": kind, "now_unix_ms": 1 });
    assert_eq!(take(whimbrel_backup_swap_stage(c(&req).as_ptr(), std::ptr::null(), 0))["ok"], true);
    let resumed = take(whimbrel_backup_swap_resume(c(&json!({ "root": root, "now_unix_ms": 2 })).as_ptr(), std::ptr::null(), 0));
    assert_eq!(resumed["state"]["phase"], "active", "{resumed}");
    let path = CString::new(root.join("core-memory.sqlite").to_str().unwrap()).unwrap();
    let models = CString::new(models.to_str().unwrap()).unwrap();
    let handle = whimbrel_memory_open(path.as_ptr(), models.as_ptr());
    assert!(!handle.is_null());
    handle
}

fn standing(handle: *mut StoreHandle, id: &str) -> (bool, bool) {
    let out = take(whimbrel_backup_device_standing(handle, CString::new(id).unwrap().as_ptr()));
    assert_eq!(out["ok"], true, "{out}");
    (out["former"].as_bool().unwrap(), out["restored_from"].as_bool().unwrap())
}

#[test]
fn a_library_kept_over_this_computers_own_lists_the_old_id_once_it_is_kept() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let folder = CString::new(root.to_str().unwrap()).unwrap();
    let handle = kept_library(root, "go_back");
    // Still being chosen about: going back would put the old library, and its id, back in use.
    assert_eq!(take(whimbrel_backup_list_kept_former_device(handle, folder.as_ptr()))["listed"], false);
    assert_eq!(standing(handle, "OLD"), (false, true));
    let kept = take(whimbrel_backup_swap_act(c(&json!({ "root": root, "now_unix_ms": 3, "action": "keep" })).as_ptr()));
    assert_eq!(kept["state"]["phase"], "kept", "{kept}");
    assert_eq!(take(whimbrel_backup_list_kept_former_device(handle, folder.as_ptr()))["listed"], true);
    assert_eq!(take(whimbrel_backup_list_kept_former_device(handle, folder.as_ptr()))["listed"], false, "once");
    assert_eq!(standing(handle, "OLD"), (true, true));
    assert_eq!(standing(handle, "SOMEONE-ELSE"), (false, false));
    whimbrel_memory_close(handle);
    assert!(whimbrel_backup_list_kept_former_device(std::ptr::null_mut(), folder.as_ptr()).is_null());
    assert!(whimbrel_backup_device_standing(std::ptr::null_mut(), folder.as_ptr()).is_null());
}

/// The old computer can come back with its id, so a new computer never sends under it.
#[test]
fn a_new_computer_never_lists_the_old_id() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path();
    let folder = CString::new(root.to_str().unwrap()).unwrap();
    let handle = kept_library(root, "new_computer");
    let kept = take(whimbrel_backup_swap_act(c(&json!({ "root": root, "now_unix_ms": 3, "action": "keep" })).as_ptr()));
    assert_eq!(kept["state"]["phase"], "kept", "{kept}");
    let out = take(whimbrel_backup_list_kept_former_device(handle, folder.as_ptr()));
    assert_eq!((&out["ok"], &out["listed"]), (&json!(true), &json!(false)), "{out}");
    assert_eq!(standing(handle, "OLD"), (false, true), "its meetings can still be edited, under this computer's id");
    whimbrel_memory_close(handle);
}

#[test]
fn the_header_declares_the_kept_library_functions() {
    let header = include_str!("../include/whimbrel_core.h");
    for name in ["whimbrel_backup_list_kept_former_device", "whimbrel_backup_device_standing"] {
        assert!(header.contains(name), "{name} is not in whimbrel_core.h");
    }
}
