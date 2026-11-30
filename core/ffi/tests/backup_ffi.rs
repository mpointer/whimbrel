//! The backup C ABI: file backup and restore, set-aside, retention, the recovery key. Plain library
//! files only (the SQLCipher paths are covered in core/backup).

use std::ffi::{CStr, CString};
use std::os::raw::c_char;

use serde_json::{json, Value};
use whimbrel_core::*;

fn c(s: &str) -> CString {
    CString::new(s).unwrap()
}

fn take(p: *mut c_char) -> Value {
    assert!(!p.is_null());
    let v: Value = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
    whimbrel_core_free_string(p);
    v
}

fn library(dir: &std::path::Path) -> std::path::PathBuf {
    let path = dir.join("core-memory.sqlite");
    let store = memory::Store::open(&path, &dir.join("models")).unwrap();
    store.set_own_device_id("dev-old");
    for n in 0..20 {
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "dev-old".into(),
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

#[test]
fn the_header_declares_every_backup_function() {
    let header = include_str!("../include/whimbrel_core.h");
    for name in [
        "whimbrel_backup_to_file",
        "whimbrel_backup_inspect_file",
        "whimbrel_backup_restore_file",
        "whimbrel_backup_set_aside",
        "whimbrel_backup_list_aside",
        "whimbrel_backup_purge_expired",
        "whimbrel_backup_put_back",
        "whimbrel_backup_retention_keep",
        "whimbrel_backup_restore_state",
        "whimbrel_recovery_key_generate",
        "whimbrel_recovery_check_positions",
        "whimbrel_recovery_check_words",
        "whimbrel_recovery_wrap_group_key",
        "whimbrel_recovery_unwrap_group_key",
    ] {
        assert!(header.contains(&format!("{name}(")), "header lacks {name}");
    }
}

#[test]
fn a_passphrase_backup_round_trips_through_the_c_abi() {
    let dir = tempfile::tempdir().unwrap();
    let lib = library(dir.path());
    let out = dir.path().join("b.whimbrel-backup");
    let req = json!({
        "library": lib, "scratch_dir": dir.path().join("scratch"), "out": out, "device_id": "dev-old",
        "device_name": "Test Mac", "app_version": "0.9.86", "created_at_unix_ms": 1,
    });
    let pass = c("a long enough passphrase");
    let r = take(whimbrel_backup_to_file(c(&req.to_string()).as_ptr(), std::ptr::null(), 0, pass.as_ptr(), std::ptr::null(), 0));
    assert_eq!(r["ok"], true, "{r}");
    assert!(r["manifest"]["rows"].as_u64().unwrap() >= 20);
    // Inspect: wrong passphrase has a pinned code; the right one shows the manifest.
    let wrong = c("not the passphrase!!");
    let i = take(whimbrel_backup_inspect_file(c(out.to_str().unwrap()).as_ptr(), c("0.9.86").as_ptr(), std::ptr::null(), 0, wrong.as_ptr()));
    assert_eq!((i["ok"].clone(), i["code"].clone()), (json!(false), json!("wrong_passphrase")));
    let i = take(whimbrel_backup_inspect_file(c(out.to_str().unwrap()).as_ptr(), c("0.9.86").as_ptr(), std::ptr::null(), 0, pass.as_ptr()));
    assert_eq!(i["manifest"]["old_device_id"], "dev-old");
    // A snapshot from a newer app is refused with its code.
    let newer = take(whimbrel_backup_inspect_file(c(out.to_str().unwrap()).as_ptr(), c("0.9.1").as_ptr(), std::ptr::null(), 0, pass.as_ptr()));
    assert_eq!(newer["code"], "newer_than_this_app");
    // Restore into a new library under a new device id; the same id is refused.
    let dest = dir.path().join("restored.sqlite");
    let rr = |new_id: &str| {
        json!({ "file": out, "dest_library": dest, "models_dir": dir.path().join("models"), "new_device_id": new_id, "app_version": "0.9.86" })
    };
    let bad = take(whimbrel_backup_restore_file(c(&rr("dev-old").to_string()).as_ptr(), std::ptr::null(), 0, pass.as_ptr(), std::ptr::null(), 0));
    assert_eq!(bad["code"], "invalid");
    assert!(!dest.exists());
    let ok = take(whimbrel_backup_restore_file(c(&rr("dev-new").to_string()).as_ptr(), std::ptr::null(), 0, pass.as_ptr(), std::ptr::null(), 0));
    assert_eq!(ok["ok"], true, "{ok}");
    // restore_state through the C ABI on a store handle
    let handle = whimbrel_memory_open(c(dest.to_str().unwrap()).as_ptr(), c(dir.path().join("models").to_str().unwrap()).as_ptr());
    assert!(!handle.is_null());
    let st = take(whimbrel_backup_restore_state(handle));
    assert_eq!(st["flush_owed"], "dev-old");
    assert!(st["total"].as_i64().unwrap() >= 20);
    whimbrel_memory_close(handle);
    assert!(whimbrel_backup_restore_state(std::ptr::null_mut()).is_null());
}

#[test]
fn bad_arguments_are_refused_not_crashed_on() {
    for (gk, len, pass) in [(std::ptr::null(), 0usize, std::ptr::null()), ([0u8; 31].as_ptr(), 31, std::ptr::null())] {
        let r = take(whimbrel_backup_inspect_file(c("/nope").as_ptr(), c("0.9.86").as_ptr(), gk, len, pass));
        assert_eq!(r["code"], "invalid");
    }
    let both = c("both of them");
    let r = take(whimbrel_backup_inspect_file(c("/nope").as_ptr(), c("0.9.86").as_ptr(), [1u8; 32].as_ptr(), 32, both.as_ptr()));
    assert_eq!(r["code"], "invalid");
    let r = take(whimbrel_backup_inspect_file(std::ptr::null(), std::ptr::null(), [1u8; 32].as_ptr(), 32, std::ptr::null()));
    assert_eq!(r["code"], "invalid");
    let r = take(whimbrel_backup_to_file(c("not json").as_ptr(), [1u8; 32].as_ptr(), 32, std::ptr::null(), std::ptr::null(), 0));
    assert_eq!(r["code"], "invalid");
}

#[test]
fn set_aside_lists_purges_and_puts_back() {
    let dir = tempfile::tempdir().unwrap();
    let lib = dir.path().join("core-memory.sqlite");
    std::fs::write(&lib, b"db").unwrap();
    let root = dir.path().join("aside");
    let day = 86_400_000i64;
    let r = take(whimbrel_backup_set_aside(c(lib.to_str().unwrap()).as_ptr(), c(root.to_str().unwrap()).as_ptr(), 100 * day));
    let folder = r["folder"].as_str().unwrap().to_string();
    let l = take(whimbrel_backup_list_aside(c(root.to_str().unwrap()).as_ptr()));
    assert_eq!(l["items"].as_array().unwrap().len(), 1);
    assert_eq!(take(whimbrel_backup_purge_expired(c(root.to_str().unwrap()).as_ptr(), 129 * day))["removed"], 0);
    assert_eq!(take(whimbrel_backup_put_back(c(&folder).as_ptr(), c(lib.to_str().unwrap()).as_ptr()))["ok"], true);
    assert_eq!(std::fs::read(&lib).unwrap(), b"db");
}

#[test]
fn retention_keeps_14_8_12() {
    let day = 86_400_000i64;
    let snaps: Vec<Value> = (0..400).map(|d| json!({ "id": format!("s{d}"), "created_at_unix_ms": 1_767_225_600_000i64 + d * day })).collect();
    let r = take(whimbrel_backup_retention_keep(c(&Value::Array(snaps).to_string()).as_ptr()));
    let keep = r["keep"].as_array().unwrap();
    assert!(keep.len() >= 20 && keep.len() <= 34, "{}", keep.len());
    assert!(keep.iter().any(|k| k == "s399"));
}

#[test]
fn the_recovery_key_round_trips_and_locks_the_group_key() {
    let g = take(whimbrel_recovery_key_generate());
    let words = g["words"].clone();
    assert_eq!(words.as_array().unwrap().len(), 24);
    let words_s = c(&words.to_string());
    let pos = unsafe { CStr::from_ptr(whimbrel_recovery_check_positions()) }.to_str().unwrap().to_string();
    let p: Vec<usize> = serde_json::from_str(&pos).unwrap();
    let typed: Vec<String> = p.iter().map(|i| words[i - 1].as_str().unwrap().to_string()).collect();
    assert_eq!(whimbrel_recovery_check_words(words_s.as_ptr(), c(&pos).as_ptr(), c(&json!(typed).to_string()).as_ptr()), 1);
    let wrong = vec!["x".to_string(), "y".into(), "z".into()];
    assert_eq!(whimbrel_recovery_check_words(words_s.as_ptr(), c(&pos).as_ptr(), c(&json!(wrong).to_string()).as_ptr()), 0);
    let gk = [9u8; 32];
    let w = take(whimbrel_recovery_wrap_group_key(words_s.as_ptr(), gk.as_ptr(), 32, c("acct").as_ptr()));
    let blob = w["blob_base64"].as_str().unwrap().to_string();
    let u = take(whimbrel_recovery_unwrap_group_key(words_s.as_ptr(), c(&blob).as_ptr(), c("acct").as_ptr()));
    use base64::Engine as _;
    assert_eq!(base64::engine::general_purpose::STANDARD.decode(u["group_key_base64"].as_str().unwrap()).unwrap(), gk);
    let bad = take(whimbrel_recovery_unwrap_group_key(words_s.as_ptr(), c(&blob).as_ptr(), c("other").as_ptr()));
    assert_eq!(bad["code"], "damaged");
}
