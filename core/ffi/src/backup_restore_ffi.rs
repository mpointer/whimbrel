//! Restore on a new computer over the C ABI (docs/superpowers/specs/2026-11-29-backups-restore-design.md,
//! section 9.2): the entry check, the local word check, the recovery enrolment, the picker, the dry run and the
//! restore. Same conventions as `backup_hosted_ffi`: JSON in and out, the pinned `{"ok":false,"code":...}` shape,
//! the Google ID token and device key in every request and never stored, secrets as (pointer, 32 bytes).
//!
//! `whimbrel_backup_recover_enrol` answers with the group key and the sync database token. Free its answer
//! with `whimbrel_core_free_secret_string`. Nothing in this file logs a word, a key, a token or a session.

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use backup::hosted::{recover_enrol, recovery_confirm_enrolled, recovery_replace};
use backup::keys::BackupKeys;
use backup::newcomputer::{self, NewComputerRestore, RowState};
use backup::recovery::RecoveryKey;
use serde_json::{json, Value};
use zeroize::{Zeroize, Zeroizing};

use crate::backup_ffi::{db_key, error_json, invalid, key32, run, str_field, words_arg};
use crate::backup_hosted_ffi::{client_for, parse, BackupProgressFn};
use crate::cstr_to_string;

fn group_keys(group_key: *const u8, len: usize) -> Result<BackupKeys, String> {
    let gk = key32(group_key, len)
        .map_err(|_| invalid("the sync key must be 32 bytes"))?
        .ok_or_else(|| invalid("a sync key is needed"))?;
    Ok(BackupKeys::from_group_key(&sync::GroupKey::from_bytes(*gk)))
}

/// Tells the shell how many bytes the restore has read, from the thread that runs it.
fn bytes_reporter(phase: &'static str, progress: Option<BackupProgressFn>, ctx: *mut c_void) -> impl FnMut(u64) {
    move |done| {
        let Some(f) = progress else { return };
        if let Ok(c) = std::ffi::CString::new(json!({ "phase": phase, "bytes_done": done }).to_string()) {
            f(c.as_ptr(), ctx);
        }
    }
}

/// Checks typed words before anything is sent. Result: `{"ok":true}`, or `{"ok":false,"code":"bad_word",
/// "word":7}` (the position, 1 to 24, never the word), or code `bad_checksum` (every word is real but they
/// do not check out, or there are not 24). The words are not echoed.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_recovery_diagnose_words(words_json: *const c_char) -> *mut c_char {
    run(|| {
        let words = words_arg(words_json)?;
        match sealed::recovery::diagnose_words(&words) {
            Ok(()) => Ok(json!({ "ok": true })),
            Err(sealed::recovery::WordsProblem::UnknownWord(n)) => {
                Err(json!({ "ok": false, "code": "bad_word", "word": n, "message": "a word is not in the list" }).to_string())
            }
            Err(_) => Err(json!({ "ok": false, "code": "bad_checksum", "message": "not a valid recovery key" }).to_string()),
        }
    })
}

/// Whether this account has a recovery key, for a computer the server has not approved yet (it asks for a
/// challenge, the one route that answers an unapproved device; the nonce is never used). `request_json`:
/// `base_url`, `id_token`, `device_public_key`. `{"ok":true,"account_id":"..."}`, code `no_recovery_key` when none, or
/// `recovery_paused` (with `retry_after_s` when the server said) while the account is locked.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_recovery_probe(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let account_id = newcomputer::recovery_probe(&client_for(&req)?).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "account_id": account_id }))
    })
}

/// Proves the recovery key to the server, enrols this computer (every earlier one is signed out) and opens the
/// group key locally. `request_json`: `base_url`, `id_token`, `device_public_key`, optional `platform` ("mac").
/// The key is `words_json` (24 words), or `file_text` and `passphrase` (a sealed account recovery file); pass NULL for
/// what is not used. One attempt, never retried. Result (a secret: free with `whimbrel_core_free_secret_string`):
/// `{"ok":true,"account_id","turso_token","turso_database_url","group_key_base64","recovery_version","recovery_blob"}`. A wrong
/// key is code `wrong_key`; five wrong proofs in 10 minutes make `recovery_paused`; a file that does not open
/// is `wrong_passphrase`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_recover_enrol(
    request_json: *const c_char,
    words_json: *const c_char,
    file_text: *const c_char,
    passphrase: *const c_char,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let rk = key_given(words_json, file_text, passphrase)?;
        let platform = req.get("platform").and_then(Value::as_str);
        let device_key = str_field(&req, "device_public_key")?;
        let got = recover_enrol(&client_for(&req)?, &rk, device_key, platform).map_err(|e| error_json(&e))?;
        let mut bytes = got.group_key.to_bytes();
        let out = json!({
            "ok": true,
            "account_id": got.account_id,
            "turso_token": got.turso_token,
            "turso_database_url": got.turso_database_url,
            "group_key_base64": base64_encode(&bytes),
            "recovery_version": got.recovery_version,
            "recovery_blob": got.recovery_blob,
        });
        bytes.zeroize();
        Ok(out)
    })
}

/// The recovery key as the person gave it: `words_json` (24 words), or `file_text` and `passphrase` (a sealed
/// account recovery file) when `words_json` is NULL.
fn key_given(words_json: *const c_char, file_text: *const c_char, passphrase: *const c_char) -> Result<RecoveryKey, String> {
    if !words_json.is_null() {
        return RecoveryKey::from_words(&words_arg(words_json)?).map_err(|e| error_json(&e));
    }
    let file = Zeroizing::new(cstr_to_string(file_text).ok_or_else(|| invalid("no key given"))?);
    let pass = Zeroizing::new(cstr_to_string(passphrase).ok_or_else(|| invalid("no passphrase"))?);
    RecoveryKey::from_sealed_file(&file, &pass).map_err(|_| error_json(&backup::BackupError::WrongPassphrase))
}

/// Confirms the key that just enrolled this computer (issue 1383): the server's own `recovery_blob` and
/// `recovery_version` from `whimbrel_backup_recover_enrol` are stored again with a proof from the same key, so the
/// server records this computer as the one that saved it. `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `recovery_blob`, `recovery_version`. The key is given as for the enrolment. `{"ok":true}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_recovery_confirm_enrolled(
    request_json: *const c_char,
    words_json: *const c_char,
    file_text: *const c_char,
    passphrase: *const c_char,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let rk = key_given(words_json, file_text, passphrase)?;
        let blob = str_field(&req, "recovery_blob")?;
        let version = req.get("recovery_version").and_then(Value::as_i64).ok_or_else(|| invalid("no recovery_version"))?;
        let device_key = str_field(&req, "device_public_key")?;
        recovery_confirm_enrolled(&client_for(&req)?, &rk, blob, version, device_key).map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true }))
    })
}

/// Proves the key given is the one on file and stores a key in its place (issue 1383): `new_words_json`, or the
/// same key when that is NULL, which is all "Confirm key" does. `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `account_id`. The current key is given as for the enrolment. The proof is sent once.
/// `{"ok":true}`; a key that is not the one on file is `wrong_key` and counts toward `recovery_paused`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_recovery_replace(
    request_json: *const c_char,
    words_json: *const c_char,
    file_text: *const c_char,
    passphrase: *const c_char,
    new_words_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let current = key_given(words_json, file_text, passphrase)?;
        let new = if new_words_json.is_null() { None } else { Some(key_given(new_words_json, std::ptr::null(), std::ptr::null())?) };
        let gk = key32(group_key, group_key_len)
            .map_err(|_| invalid("the sync key must be 32 bytes"))?
            .ok_or_else(|| invalid("no sync key"))?;
        let account_id = str_field(&req, "account_id")?;
        let device_key = str_field(&req, "device_public_key")?;
        recovery_replace(
            &client_for(&req)?,
            &current,
            new.as_ref().unwrap_or(&current),
            &sync::GroupKey::from_bytes(*gk),
            account_id,
            device_key,
            i64::from(backup::recovery::WRAP_VERSION),
        )
        .map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true }))
    })
}

fn state_name(s: RowState) -> &'static str {
    match s {
        RowState::Openable => "openable",
        RowState::Newer => "newer",
        RowState::Unreadable => "unreadable",
    }
}

/// The picker: the account's snapshots, newest first, with the computer name from each manifest. `request_json`:
/// `base_url`, `id_token`, `device_public_key`, `app_version`. Result: `{"ok":true,"snapshots":[{"id","series","kind",
/// "created_at","bytes","device_name"|null,"state":"openable"|"newer"|"unreadable"}]}`; an empty list is not an
/// error. A plan with no hosted backups is the server's `not_available` or `not_rolled_out`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_list(request_json: *const c_char, group_key: *const u8, group_key_len: usize) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let keys = group_keys(group_key, group_key_len)?;
        let rows = newcomputer::list_restorable(&client_for(&req)?, &keys, str_field(&req, "app_version")?).map_err(|e| error_json(&e))?;
        let snapshots: Vec<Value> = rows
            .into_iter()
            .map(|r| {
                json!({
                    "id": r.id, "series": r.series, "kind": r.kind, "created_at": r.created_at, "bytes": r.bytes,
                    "device_name": r.device_name, "state": state_name(r.state),
                })
            })
            .collect();
        Ok(json!({ "ok": true, "snapshots": snapshots }))
    })
}

fn cancel_ref<'a>(cancel: *mut c_void) -> Option<&'a AtomicBool> {
    unsafe { (cancel as *const AtomicBool).as_ref() }
}

/// The dry run: every piece of the snapshot exists, opens and holds the rows its manifest says. Writes nothing but
/// the piece cache. `request_json`: `base_url`, `id_token`, `device_public_key`, `snapshot_id`, `app_version`,
/// `cache_dir`. Blocks: call off the main thread. `cancel` (from `whimbrel_backup_cancel_new`) may be NULL.
/// `progress` gets `{"phase":"check","bytes_done":n}`. Result: `{"ok":true,"chunks":n,"rows":n}`, or a code
/// (`damaged`, `incomplete`, `newer_than_this_app`, `offline`, `cancelled`, ...).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_check(
    request_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    cancel: *mut c_void,
    progress: Option<BackupProgressFn>,
    progress_ctx: *mut c_void,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let keys = group_keys(group_key, group_key_len)?;
        let mut report = bytes_reporter("check", progress, progress_ctx);
        let r = newcomputer::check_snapshot(
            &client_for(&req)?,
            &keys,
            str_field(&req, "snapshot_id")?,
            str_field(&req, "app_version")?,
            Path::new(str_field(&req, "cache_dir")?),
            cancel_ref(cancel),
            &mut report,
        )
        .map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "chunks": r.chunks, "rows": r.rows }))
    })
}

/// Builds the restored library at `dest_library` (which must not exist) under `new_library_key` (32 bytes;
/// NULL for a plain library) and the new device id, runs the owed client cleanup, and removes the piece cache on
/// success. The current library is not touched. `request_json`: `base_url`, `id_token`, `device_public_key`,
/// `snapshot_id`, `app_version`, `dest_library`, `models_dir`, `new_device_id`, `cache_dir`. Blocks.
/// `progress` gets `{"phase":"restore","bytes_done":n}`. Result: `{"ok":true,"rows":n,"tables_loaded":n}`. On a
/// failure the piece cache stays, so the next try fetches only what is left.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_run(
    request_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    new_library_key: *const u8,
    new_library_key_len: usize,
    cancel: *mut c_void,
    progress: Option<BackupProgressFn>,
    progress_ctx: *mut c_void,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let keys = group_keys(group_key, group_key_len)?;
        let dest_key = db_key(new_library_key, new_library_key_len).map_err(|_| invalid("the new library key must be 32 bytes"))?;
        let dest = PathBuf::from(str_field(&req, "dest_library")?);
        let models = PathBuf::from(str_field(&req, "models_dir")?);
        let cache = PathBuf::from(str_field(&req, "cache_dir")?);
        let restore = NewComputerRestore {
            snapshot_id: str_field(&req, "snapshot_id")?,
            app_version: str_field(&req, "app_version")?,
            dest_library: &dest,
            dest_key: dest_key.as_ref(),
            models_dir: &models,
            new_device_id: str_field(&req, "new_device_id")?,
            cache_dir: &cache,
        };
        let mut report = bytes_reporter("restore", progress, progress_ctx);
        let o = newcomputer::restore_new_computer(&client_for(&req)?, &keys, &restore, cancel_ref(cancel), &mut report)
            .map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true, "rows": o.rows, "tables_loaded": o.tables_loaded }))
    })
}

/// Removes the piece cache of a restore the person gave up on. `{"ok":true}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_restore_clear_cache(cache_dir: *const c_char) -> *mut c_char {
    run(|| {
        let d = cstr_to_string(cache_dir).ok_or_else(|| invalid("no folder"))?;
        newcomputer::clear_cache(Path::new(&d));
        Ok(json!({ "ok": true }))
    })
}

fn base64_encode(b: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(b)
}
