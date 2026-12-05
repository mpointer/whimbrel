//! Backups and restore over the C ABI (docs/superpowers/specs/2026-11-29-backups-restore-design.md).
//!
//! Every call takes JSON for its plain arguments and passes secrets (the group key, the library key) as
//! `(pointer, 32)` byte arguments and the file passphrase as a C string, all wiped after use. Every call
//! returns a JSON string the caller frees with `whimbrel_core_free_string` (`whimbrel_core_free_secret_string`
//! for the two calls that return a secret):
//! `{"ok":true,...}` or `{"ok":false,"code":"...","message":"..."}`. Codes are pinned (shells switch on
//! them): wrong_passphrase, newer_than_this_app, damaged, incomplete, source_corrupt, incompatible, io,
//! invalid, cancelled. The messages are plain words and never carry a key or a row.

use std::ffi::c_char;
use std::path::PathBuf;

use backup::file::{backup_to_file, open_backup_file, restore_from_file, FileProtection};
use backup::{BackupError, Hooks, RestoreRequest, SnapshotRequest};
use memory::DbKey;
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::{cstr_to_string, json_to_c_string, StoreHandle};

pub(crate) fn error_json(e: &BackupError) -> String {
    let code = match e {
        BackupError::WrongPassphrase => "wrong_passphrase",
        BackupError::NewerThanThisApp { .. } => "newer_than_this_app",
        BackupError::Tampered(_) | BackupError::RestoredLibraryInvalid(_) => "damaged",
        BackupError::Format(_) | BackupError::MissingChunk(_) => "incomplete",
        BackupError::SourceCorrupt(_) => "source_corrupt",
        BackupError::Incompatible(_) | BackupError::TooLarge(_) => "incompatible",
        BackupError::Io(_) | BackupError::Db(_) => "io",
        BackupError::Cancelled => "cancelled",
        BackupError::Invalid(_) => "invalid",
        BackupError::Server(e) => e.user_code(),
    };
    let mut out = json!({ "ok": false, "code": code, "message": e.to_string() });
    // The lock lasts as long as the server says: the shell shows when it opens.
    if let BackupError::Server(backup::http::ServerError::RecoveryPaused { retry_after_s: Some(s) }) = e {
        out["retry_after_s"] = json!(s);
    }
    out.to_string()
}

pub(crate) fn invalid(msg: &str) -> String {
    json!({ "ok": false, "code": "invalid", "message": msg }).to_string()
}

pub(crate) fn key32(ptr: *const u8, len: usize) -> Result<Option<Zeroizing<[u8; 32]>>, ()> {
    if ptr.is_null() {
        return Ok(None);
    }
    if len != 32 {
        return Err(());
    }
    let mut b = Zeroizing::new([0u8; 32]);
    b.copy_from_slice(unsafe { std::slice::from_raw_parts(ptr, 32) });
    Ok(Some(b))
}

pub(crate) fn db_key(ptr: *const u8, len: usize) -> Result<Option<DbKey>, ()> {
    Ok(key32(ptr, len)?.map(|k| DbKey::new(*k)))
}

struct Args {
    group_key: Option<sync::GroupKey>,
    passphrase: Option<Zeroizing<String>>,
}

impl Args {
    fn parse(group_key: *const u8, group_key_len: usize, passphrase: *const c_char) -> Result<Args, String> {
        let gk = key32(group_key, group_key_len).map_err(|_| invalid("the sync key must be 32 bytes"))?;
        let mut pass = cstr_to_string(passphrase);
        let passphrase = pass.take().map(Zeroizing::new);
        match (&gk, &passphrase) {
            (Some(_), Some(_)) => return Err(invalid("give a sync key or a passphrase, not both")),
            (None, None) => return Err(invalid("a sync key or a passphrase is needed")),
            _ => {}
        }
        Ok(Args { group_key: gk.map(|k| sync::GroupKey::from_bytes(*k)), passphrase })
    }

    fn protection<'a>(&'a self, account_id: &'a str) -> FileProtection<'a> {
        match (&self.group_key, &self.passphrase) {
            (Some(gk), _) => FileProtection::GroupKey { group_key: gk, account_id },
            (None, Some(p)) => FileProtection::Passphrase(p.as_str()),
            (None, None) => unreachable!("checked in parse"),
        }
    }
}

pub(crate) fn str_field<'a>(v: &'a Value, k: &str) -> Result<&'a str, String> {
    v.get(k).and_then(Value::as_str).ok_or_else(|| invalid(&format!("missing {k}")))
}

fn manifest_json(m: &backup::Manifest) -> Value {
    json!({
        "created_at_unix_ms": m.created_at_unix_ms,
        "device_name": m.device_name,
        "old_device_id": m.old_device_id,
        "app_version": m.app_version,
        "rows": m.total_rows(),
        "tables": m.tables.len(),
        "chunks": m.chunk_ids().len(),
    })
}

pub(crate) fn run(f: impl FnOnce() -> Result<Value, String>) -> *mut c_char {
    let out = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(Ok(v)) => v.to_string(),
        Ok(Err(e)) => e,
        Err(_) => json!({ "ok": false, "code": "io", "message": "internal error" }).to_string(),
    };
    json_to_c_string(out)
}

/// Backs the library up into one file. `request_json`: `library`, `scratch_dir`, `out`, `device_id`,
/// `device_name`, `app_version`, `created_at_unix_ms`, optional `account_id` (group-key mode; required
/// there). Give `group_key` (32 bytes) or `passphrase`, not both. `library_key` (32 bytes) when the library
/// is encrypted, else NULL. Result: `{"ok":true,"manifest":{...},"stats":{...}}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_to_file(
    request_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    passphrase: *const c_char,
    library_key: *const u8,
    library_key_len: usize,
) -> *mut c_char {
    run(|| {
        let req: Value = serde_json::from_str(&cstr_to_string(request_json).ok_or_else(|| invalid("no request"))?)
            .map_err(|_| invalid("request is not JSON"))?;
        let args = Args::parse(group_key, group_key_len, passphrase)?;
        let lib_key = db_key(library_key, library_key_len).map_err(|_| invalid("the library key must be 32 bytes"))?;
        let (library, scratch, out) = (str_field(&req, "library")?, str_field(&req, "scratch_dir")?, str_field(&req, "out")?);
        let account_id = req.get("account_id").and_then(Value::as_str).unwrap_or("");
        let snap = SnapshotRequest {
            library: std::path::Path::new(library),
            library_key: lib_key.as_ref(),
            scratch_dir: std::path::Path::new(scratch),
            device_id: str_field(&req, "device_id")?,
            device_name: str_field(&req, "device_name")?,
            app_version: str_field(&req, "app_version")?,
            created_at_unix_ms: req.get("created_at_unix_ms").and_then(Value::as_i64).unwrap_or(0),
            account_id,
        };
        let o = backup_to_file(&snap, std::path::Path::new(out), args.protection(account_id), &mut Hooks::default())
            .map_err(|e| error_json(&e))?;
        Ok(json!({
            "ok": true,
            "manifest": manifest_json(&o.manifest),
            "stats": { "rows": o.stats.rows, "chunks": o.stats.chunks, "raw_bytes": o.stats.raw_bytes, "sealed_bytes": o.stats.sealed_bytes },
        }))
    })
}

/// What a backup file holds, for the restore screen: `{"ok":true,"manifest":{...}}`. `account_id` is read
/// from the file's own header for a group-key file, so only the key is needed.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_inspect_file(
    path: *const c_char,
    app_version: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    passphrase: *const c_char,
) -> *mut c_char {
    run(|| {
        let path = cstr_to_string(path).ok_or_else(|| invalid("no path"))?;
        let app = cstr_to_string(app_version).ok_or_else(|| invalid("no app version"))?;
        let args = Args::parse(group_key, group_key_len, passphrase)?;
        let o = open_backup_file(std::path::Path::new(&path), args.protection(""), &app).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "manifest": manifest_json(&o.manifest) }))
    })
}

/// Restores a backup file into a NEW library. `request_json`: `file`, `dest_library` (must not exist),
/// `models_dir`, `new_device_id` (must differ from the file's), `app_version`. `new_library_key` (32
/// bytes) makes the new library encrypted. The current library is not touched. After it, open the new
/// library and let the next sync round run: it first sends what the old computer had not pushed. Result:
/// `{"ok":true,"manifest":{...},"rows":n,"tables_loaded":n,"tables_skipped":[...]}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_file(
    request_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    passphrase: *const c_char,
    new_library_key: *const u8,
    new_library_key_len: usize,
) -> *mut c_char {
    run(|| {
        let req: Value = serde_json::from_str(&cstr_to_string(request_json).ok_or_else(|| invalid("no request"))?)
            .map_err(|_| invalid("request is not JSON"))?;
        let args = Args::parse(group_key, group_key_len, passphrase)?;
        let key = db_key(new_library_key, new_library_key_len).map_err(|_| invalid("the new library key must be 32 bytes"))?;
        let dest = PathBuf::from(str_field(&req, "dest_library")?);
        let models = PathBuf::from(str_field(&req, "models_dir")?);
        let rr = RestoreRequest {
            dest_library: &dest,
            dest_key: key.as_ref(),
            models_dir: &models,
            new_device_id: str_field(&req, "new_device_id")?,
            app_version: str_field(&req, "app_version")?,
            account_id: "",
        };
        let (m, r) = restore_from_file(std::path::Path::new(str_field(&req, "file")?), args.protection(""), &rr, &mut Hooks::default())
            .map_err(|e| error_json(&e))?;
        Ok(json!({
            "ok": true,
            "manifest": manifest_json(&m),
            "rows": r.rows,
            "tables_loaded": r.tables_loaded,
            "tables_skipped": r.tables_skipped,
        }))
    })
}

/// Moves the (closed) library and its sidecar files aside for 30 days: `{"ok":true,"folder":"..."}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_set_aside(library: *const c_char, aside_root: *const c_char, now_unix_ms: i64) -> *mut c_char {
    run(|| {
        let (l, r) = (
            cstr_to_string(library).ok_or_else(|| invalid("no library"))?,
            cstr_to_string(aside_root).ok_or_else(|| invalid("no folder"))?,
        );
        let f = backup::aside::set_aside(std::path::Path::new(&l), std::path::Path::new(&r), now_unix_ms).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "folder": f.to_string_lossy() }))
    })
}

/// The libraries set aside: `{"ok":true,"items":[{"folder":"...","set_aside_at_unix_ms":n}]}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_list_aside(aside_root: *const c_char) -> *mut c_char {
    run(|| {
        let r = cstr_to_string(aside_root).ok_or_else(|| invalid("no folder"))?;
        let items: Vec<Value> = backup::aside::list_aside(std::path::Path::new(&r))
            .into_iter()
            .map(|(p, t)| json!({ "folder": p.to_string_lossy(), "set_aside_at_unix_ms": t }))
            .collect();
        Ok(json!({ "ok": true, "items": items }))
    })
}

/// Deletes what was set aside more than 30 days before `now_unix_ms`: `{"ok":true,"removed":n}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_purge_expired(aside_root: *const c_char, now_unix_ms: i64) -> *mut c_char {
    run(|| {
        let r = cstr_to_string(aside_root).ok_or_else(|| invalid("no folder"))?;
        let gone = backup::aside::purge_expired(std::path::Path::new(&r), now_unix_ms).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "removed": gone.len() }))
    })
}

/// "Go back to what I had": moves a set-aside library back to `library`, which must not exist.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_put_back(aside_folder: *const c_char, library: *const c_char) -> *mut c_char {
    run(|| {
        let (a, l) = (
            cstr_to_string(aside_folder).ok_or_else(|| invalid("no folder"))?,
            cstr_to_string(library).ok_or_else(|| invalid("no library"))?,
        );
        backup::aside::put_back(std::path::Path::new(&a), std::path::Path::new(&l)).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true }))
    })
}

/// Which snapshots a series keeps. `snapshots_json`: `[{"id":"..","created_at_unix_ms":n}]`.
/// Result: `{"ok":true,"keep":["id",...]}` (14 daily, 8 weekly, 12 monthly).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_retention_keep(snapshots_json: *const c_char) -> *mut c_char {
    run(|| {
        let v: Vec<Value> = serde_json::from_str(&cstr_to_string(snapshots_json).ok_or_else(|| invalid("no list"))?).map_err(|_| invalid("not a list"))?;
        let snaps: Vec<backup::retention::SnapshotRef> = v
            .iter()
            .filter_map(|s| Some(backup::retention::SnapshotRef { id: s.get("id")?.as_str()?.to_string(), created_at_unix_ms: s.get("created_at_unix_ms")?.as_i64()? }))
            .collect();
        let mut keep: Vec<String> = backup::retention::select_keep(&snaps, Default::default()).into_iter().collect();
        keep.sort();
        Ok(json!({ "ok": true, "keep": keep }))
    })
}

/// After a restore: `{"done":n,"total":n}` of the embedding rebuild, and the former computer's id while its
/// unpushed rows are still owed to the relay (`"flush_owed":null` once sent). Returns NULL on a null store.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_state(store: *mut StoreHandle) -> *mut c_char {
    if store.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &(*store).0 };
    run(|| {
        let (done, total) = s.embedding_rebuild_progress().map_err(|e| error_json(&e.into()))?;
        let owed = s.restore_flush_owed().map_err(|e| error_json(&e.into()))?;
        Ok(json!({ "ok": true, "done": done, "total": total, "flush_owed": owed }))
    })
}

pub(crate) fn words_arg(p: *const c_char) -> Result<Vec<String>, String> {
    let s = Zeroizing::new(cstr_to_string(p).ok_or_else(|| invalid("no words"))?);
    serde_json::from_str::<Vec<String>>(&s).map_err(|_| invalid("words must be a JSON list"))
}

/// A new account recovery key as 24 words: `{"ok":true,"words":[...]}`. The words are the secret: free the string
/// with `whimbrel_core_free_secret_string`, which wipes it.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_key_generate() -> *mut c_char {
    run(|| Ok(json!({ "ok": true, "words": backup::recovery::RecoveryKey::generate().to_words() })))
}

/// Three random positions (1 to 24, ascending) to ask the person to type back: `[a,b,c]`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_check_positions() -> *mut c_char {
    json_to_c_string(serde_json::to_string(&backup::recovery::pick_check_positions()).expect("positions serialize"))
}

/// 1 when the three typed words match `words` at `positions` (both JSON), else 0.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_check_words(words_json: *const c_char, positions_json: *const c_char, typed_json: *const c_char) -> i32 {
    let go = || -> Option<bool> {
        let words = words_arg(words_json).ok()?;
        let pos: [usize; 3] = serde_json::from_str(&cstr_to_string(positions_json)?).ok()?;
        let typed: [String; 3] = serde_json::from_str(&Zeroizing::new(cstr_to_string(typed_json)?)).ok()?;
        Some(backup::recovery::check_typed_words(&words, &pos, &typed))
    };
    i32::from(go().unwrap_or(false))
}

/// Locks the group key (32 bytes) under the recovery key words: `{"ok":true,"blob_base64":"..."}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_wrap_group_key(words_json: *const c_char, group_key: *const u8, group_key_len: usize, account_id: *const c_char) -> *mut c_char {
    run(|| {
        let rk = backup::recovery::RecoveryKey::from_words(&words_arg(words_json)?).map_err(|e| error_json(&e))?;
        let gk = key32(group_key, group_key_len).map_err(|_| invalid("the sync key must be 32 bytes"))?.ok_or_else(|| invalid("no sync key"))?;
        let acct = cstr_to_string(account_id).ok_or_else(|| invalid("no account"))?;
        let blob = rk.wrap_group_key(&sync::GroupKey::from_bytes(*gk), &acct);
        Ok(json!({ "ok": true, "blob_base64": base64_encode(&blob) }))
    })
}

/// Opens a locked group key: `{"ok":true,"group_key_base64":"..."}` (a secret: free with `whimbrel_core_free_secret_string`). A wrong key or
/// account fails with code `damaged` and no further detail.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_unwrap_group_key(words_json: *const c_char, blob_base64: *const c_char, account_id: *const c_char) -> *mut c_char {
    run(|| {
        let rk = backup::recovery::RecoveryKey::from_words(&words_arg(words_json)?).map_err(|e| error_json(&e))?;
        let blob = base64_decode(&cstr_to_string(blob_base64).ok_or_else(|| invalid("no blob"))?).ok_or_else(|| invalid("blob is not base64"))?;
        let acct = cstr_to_string(account_id).ok_or_else(|| invalid("no account"))?;
        let gk = rk.unwrap_group_key(&blob, &acct).map_err(|e| error_json(&e))?;
        let mut bytes = gk.to_bytes();
        let out = json!({ "ok": true, "group_key_base64": base64_encode(&bytes) });
        bytes.zeroize();
        Ok(out)
    })
}

/// The account recovery key sealed under a passphrase, as file text: `{"ok":true,"file":"..."}`. The file opens only
/// with that passphrase and is not the library key's file (its first line is `whimbrel-account-recovery 1`). A
/// passphrase under the minimum fails with code `invalid`. Free with `whimbrel_core_free_secret_string`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_make_file(words_json: *const c_char, passphrase: *const c_char) -> *mut c_char {
    run(|| {
        let rk = backup::recovery::RecoveryKey::from_words(&words_arg(words_json)?).map_err(|e| error_json(&e))?;
        let pass = Zeroizing::new(cstr_to_string(passphrase).ok_or_else(|| invalid("no passphrase"))?);
        let file = rk.sealed_file(&pass).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "file": file }))
    })
}

fn base64_encode(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}

fn base64_decode(s: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.decode(s).ok()
}
