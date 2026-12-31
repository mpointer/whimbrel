//! The switch onto a restored library over the C ABI (docs/superpowers/specs/2026-11-29-backups-restore-design.md,
//! sections 9.2 and 9.3; `backup::swap`). The shell stages the finished library, quits, and the next launch calls
//! `whimbrel_backup_swap_resume` before it opens anything. The restore key is passed as 32 bytes and wiped after
//! the check. Every answer is JSON: `{"ok":true,"state":{...}|null}` or the pinned error shape.

use std::ffi::c_char;
use std::path::{Path, PathBuf};

use backup::swap::{self, Kind, Marker, StageRequest};
use backup::BackupError;
use serde_json::{json, Value};

use crate::backup_ffi::{db_key, error_json, invalid, run, str_field};
use crate::backup_hosted_ffi::parse;
use crate::{cstr_to_string, StoreHandle};

/// Opens `path` with `key` (plain when none) and runs the full `integrity_check`.
fn check_library(path: &Path, key: Option<&memory::DbKey>) -> Result<(), BackupError> {
    let conn = memory::backup_io::open_raw(path, key).map_err(|_| BackupError::Invalid("the library did not open".into()))?;
    let verdict: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(BackupError::Invalid(format!("integrity_check: {}", verdict.chars().take(120).collect::<String>())));
    }
    Ok(())
}

fn state_json(m: &Option<Marker>) -> Value {
    match m {
        None => Value::Null,
        Some(m) => json!({
            "kind": m.kind, "phase": m.phase, "keyed": m.keyed, "started_ms": m.started_ms,
            "window_ends_ms": m.window_ends_ms, "promoted": m.promoted, "failure": m.failure,
            "restored_is_live": m.restored_is_live(),
        }),
    }
}

fn root_of(req: &Value) -> Result<PathBuf, String> {
    Ok(PathBuf::from(str_field(req, "root")?))
}

fn now_of(req: &Value) -> Result<i64, String> {
    req.get("now_unix_ms").and_then(Value::as_i64).ok_or_else(|| invalid("missing now_unix_ms"))
}

/// Records that the staged library is built, closed and ready for the next launch. `request_json`: `root` (the
/// data folder), `library` (the live file's name), `staged` (relative to `root`), `kind` (`new_computer` or
/// `go_back`), `now_unix_ms`. `library_key` is the restored library's key, or NULL when it is plain. Runs the
/// full integrity check first (it can take minutes: call it off the main thread). Result:
/// `{"ok":true,"state":{...}}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_swap_stage(request_json: *const c_char, library_key: *const u8, library_key_len: usize) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let key = db_key(library_key, library_key_len).map_err(|_| invalid("the library key must be 32 bytes"))?;
        let kind = match str_field(&req, "kind")? {
            "new_computer" => Kind::NewComputer,
            "go_back" => Kind::GoBack,
            _ => return Err(invalid("unknown kind")),
        };
        let m = swap::stage_ready(
            &root_of(&req)?,
            &StageRequest {
                kind,
                library: str_field(&req, "library")?,
                staged: str_field(&req, "staged")?,
                keyed: key.is_some(),
                now_ms: now_of(&req)?,
            },
            &|p| check_library(p, key.as_ref()),
        )
        .map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "state": state_json(&Some(m)) }))
    })
}

/// Run at launch before the library is opened: finishes or undoes a half-done switch, keeps the restored library
/// when its window is over, and removes set-aside folders past 30 days. `request_json`: `root`, `now_unix_ms`.
/// `library_key` is the restored library's key (NULL when it is plain), used to check the installed file.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_swap_resume(request_json: *const c_char, library_key: *const u8, library_key_len: usize) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let key = db_key(library_key, library_key_len).map_err(|_| invalid("the library key must be 32 bytes"))?;
        let m = swap::resume(&root_of(&req)?, now_of(&req)?, &|p| check_library(p, key.as_ref())).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "state": state_json(&m) }))
    })
}

/// What is on record: `{"ok":true,"state":null}` or the state (`kind`, `phase`, `window_ends_ms`, `restored_is_live`...).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_swap_status(root: *const c_char) -> *mut c_char {
    run(|| {
        let root = cstr_to_string(root).ok_or_else(|| invalid("no folder"))?;
        let m = swap::status(Path::new(&root)).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "state": state_json(&m) }))
    })
}

/// One choice about a restored library. `request_json`: `root`, `now_unix_ms`, `action`: `keep` ("Keep this
/// library"), `go_back` (the next launch puts the old library back), `promoted` (the shell made the restore key
/// the library key) or `clear_ready` (a staged library that was never switched to is forgotten).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_swap_act(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let root = root_of(&req)?;
        let m = match str_field(&req, "action")? {
            "keep" => Some(swap::keep(&root)),
            "go_back" => Some(swap::request_go_back(&root, now_of(&req)?)),
            "promoted" => Some(swap::mark_promoted(&root)),
            "clear_ready" => None,
            _ => return Err(invalid("unknown action")),
        };
        match m {
            Some(r) => Ok(json!({ "ok": true, "state": state_json(&Some(r.map_err(|e| error_json(&e))?)) })),
            None => {
                swap::clear_ready(&root).map_err(|e| error_json(&e))?;
                Ok(json!({ "ok": true, "state": state_json(&swap::status(&root).map_err(|e| error_json(&e))?) }))
            }
        }
    })
}

/// A backup restored over this computer's own library, then kept: puts the id the library had before the restore on the
/// list of ids this computer sends for (`Store::list_kept_former_device`), so edits to meetings recorded before the
/// restore reach the other computers. `root` is the data folder; the swap marker there must say a `go_back` restore that
/// was `kept`. Anything else lists nothing: on a new computer the old computer can come back with that id, and rows
/// would be lost. Core refuses after a Start fresh. Call before sync starts, at Keep and at every launch; safe to call
/// again. `{"ok":true,"listed":true}` when the id was added now. NULL for a null store.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_list_kept_former_device(store: *mut StoreHandle, root: *const c_char) -> *mut c_char {
    if store.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &(*store).0 };
    run(|| {
        let root = cstr_to_string(root).ok_or_else(|| invalid("no folder"))?;
        let kept_over_own = matches!(
            swap::status(Path::new(&root)).map_err(|e| error_json(&e))?,
            Some(m) if m.kind == Kind::GoBack && m.phase == swap::Phase::Kept
        );
        if !kept_over_own {
            return Ok(json!({ "ok": true, "listed": false }));
        }
        let listed = s.list_kept_former_device().map_err(|e| error_json(&BackupError::from(e)))?;
        Ok(json!({ "ok": true, "listed": listed }))
    })
}

/// What this library knows about the computer `device_id`, for deciding whether a change to one of its meetings
/// reaches the other devices: `{"ok":true,"former":bool,"restored_from":bool}`. `former`: an id this computer had
/// before, whose meetings it still sends whole. `restored_from`: the computer the library was restored from, whose
/// meetings' titles and summaries go up as edits under this computer's id (`memory::meeting_edit`). NULL for a null
/// store.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_device_standing(store: *mut StoreHandle, device_id: *const c_char) -> *mut c_char {
    if store.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &(*store).0 };
    run(|| {
        let id = cstr_to_string(device_id).ok_or_else(|| invalid("no device id"))?;
        let former = s.is_former_device(&id).map_err(|e| error_json(&BackupError::from(e)))?;
        let restored_from = s.restored_from_device_id().map_err(|e| error_json(&BackupError::from(e)))?.is_some_and(|from| from == id);
        Ok(json!({ "ok": true, "former": former, "restored_from": restored_from }))
    })
}
