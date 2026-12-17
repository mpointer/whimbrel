//! The hosted backup C ABI (docs/superpowers/specs/2026-11-29-backups-restore-design.md, section 19): the
//! calls the Mac shell makes over `backup::hosted`. Same conventions as `backup_ffi`: JSON in and out, the
//! pinned `{"ok":false,"code":...}` shape, secrets as (pointer, 32 bytes).
//!
//! The shell passes a fresh Google ID token and the device public key in every request and never stores
//! them here. Nothing in this file logs a token, a key or a session.

use std::ffi::{c_char, c_void};
use std::sync::atomic::{AtomicBool, Ordering};

use backup::hosted::{run_backup, HostedRequest, RunOutcome};
use backup::http::{Auth, AuthSource, BackupClient, Kind, ServerError, Status};
use backup::keys::BackupKeys;
use backup::schedule::{self, Conditions, Decision, SchedulerState, Wait};
use backup::{BackupError, Hooks};
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::backup_ffi::{db_key, error_json, invalid, key32, run, str_field, words_arg};
use crate::{cstr_to_string, StoreHandle};

/// An [`AuthSource`] over the one token the shell passed for this call.
struct CallAuth {
    id_token: Zeroizing<String>,
    device_public_key: String,
}

impl AuthSource for CallAuth {
    fn auth(&self) -> Result<Auth, ServerError> {
        Ok(Auth {
            id_token: self.id_token.to_string(),
            device_public_key: self.device_public_key.clone(),
        })
    }
}

pub(crate) fn parse(request_json: *const c_char) -> Result<Value, String> {
    serde_json::from_str(&cstr_to_string(request_json).ok_or_else(|| invalid("no request"))?)
        .map_err(|_| invalid("request is not JSON"))
}

/// `base_url`, `id_token` and `device_public_key` of a request.
pub(crate) fn client_for(req: &Value) -> Result<BackupClient, String> {
    let auth = CallAuth {
        id_token: Zeroizing::new(str_field(req, "id_token")?.to_string()),
        device_public_key: str_field(req, "device_public_key")?.to_string(),
    };
    Ok(BackupClient::new(str_field(req, "base_url")?, Box::new(auth)))
}

fn server_error_json(e: ServerError) -> String {
    error_json(&BackupError::Server(e))
}

fn status_json(s: &Status) -> Value {
    json!({
        "available": s.available,
        "eligible": s.eligible,
        "access": s.access,
        "reason": s.reason,
        "message": s.message,
        "account_id": s.account_id,
        "last_backup_at": s.last_backup_at,
        "bytes_stored": s.bytes_stored,
        "retired_bytes": s.retired_bytes,
        "soft_cap_bytes": s.soft_cap_bytes,
        "hard_cap_bytes": s.hard_cap_bytes,
        "soft_cap_reached": s.soft_cap_reached,
        "hard_cap_reached": s.hard_cap_reached,
        "series": s.series,
        "restorable_until": s.restorable_until,
        "recovery_key": {
            "exists": s.recovery_key.exists,
            "version": s.recovery_key.version,
            "updated_at": s.recovery_key.updated_at,
            "reconfirm_needed": s.recovery_key.reconfirm_needed,
        },
    })
}

/// What the server says about this account's backups. `request_json`: `base_url`, `id_token`,
/// `device_public_key`. Result: `{"ok":true,"status":{...}}`, the server's fields as they are.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_status(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let status = client_for(&req)?.status().map_err(server_error_json)?;
        Ok(json!({ "ok": true, "status": status_json(&status) }))
    })
}

/// "Remove from backups too" after a client delete (irreversible): deletes every snapshot of the account and its
/// objects on the server. `request_json`: `base_url`, `id_token`, `device_public_key`. One server call, blocking.
/// Result: `{"ok":true,"done":bool,"removed_snapshots":n,"removed_objects":n}`; ask again while `done` is false.
/// `busy` while an upload or cleanup holds the account's slot; `recovery_paused` (with `retry_after_s` when the
/// server says) after too many calls in an hour.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_remove_all(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let r = client_for(&req)?.remove_all().map_err(server_error_json)?;
        Ok(json!({
            "ok": true,
            "done": r.done,
            "removed_snapshots": r.removed_snapshots,
            "removed_objects": r.removed_objects,
        }))
    })
}

/// Start fresh with this library: the server makes a new, empty sync database, signs every other computer out and
/// keeps the old database 30 days. `request_json`: `base_url`, `id_token`, `device_public_key` and `request_id`
/// (made once per attempt, reused on a retry). Result: `{"ok":true,"turso_token":..,"turso_database_url":..}`, or
/// the server's code (`start_fresh_not_available` when this computer did not join by recovery key in the last 30
/// days, `reset_in_progress`). The token is a secret: never log it.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_start_fresh(request_json: *const c_char) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let request_id = str_field(&req, "request_id")?.to_string();
        let r = client_for(&req)?.start_fresh(&request_id).map_err(server_error_json)?;
        Ok(json!({ "ok": true, "turso_token": r.turso_token, "turso_database_url": r.turso_database_url }))
    })
}

/// Stores this account's FIRST recovery key (spec section 8): the sync group key locked under the 24 words, and
/// the verifier. `request_json` carries `base_url`, `id_token`, `device_public_key` and `account_id` exactly as
/// `status` gave it. `{"ok":true}`, or the server's code: a key that already exists answers `proof_required`
/// (replacing one needs the current key, which this call never takes). The words are never sent.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_recovery_put_first(
    request_json: *const c_char,
    words_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let rk = backup::recovery::RecoveryKey::from_words(&words_arg(words_json)?).map_err(|e| error_json(&e))?;
        let gk = key32(group_key, group_key_len)
            .map_err(|_| invalid("the sync key must be 32 bytes"))?
            .ok_or_else(|| invalid("no sync key"))?;
        let account_id = str_field(&req, "account_id")?;
        let client = client_for(&req)?;
        backup::hosted::recovery_set_first(
            &client,
            &rk,
            &sync::GroupKey::from_bytes(*gk),
            account_id,
            i64::from(backup::recovery::WRAP_VERSION),
        )
        .map_err(|e| error_json(&e))?;
        Ok(json!({ "ok": true }))
    })
}

/// A flag a running backup polls at each piece boundary. Make one, give it to
/// [`whimbrel_backup_run`], set it from any thread, free it after the run returned.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_cancel_new() -> *mut c_void {
    Box::into_raw(Box::new(AtomicBool::new(false))) as *mut c_void
}

#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_cancel_set(flag: *mut c_void) {
    if let Some(f) = unsafe { (flag as *const AtomicBool).as_ref() } {
        f.store(true, Ordering::Relaxed);
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_cancel_free(flag: *mut c_void) {
    if !flag.is_null() {
        drop(unsafe { Box::from_raw(flag as *mut AtomicBool) });
    }
}

/// Called from the thread that runs the backup, with `{"table","tables_done","tables_total","rows_done"}`.
/// The string is only valid during the call.
pub type BackupProgressFn = extern "C" fn(json: *const c_char, ctx: *mut c_void);

/// Takes one hosted backup (begin, snapshot, upload what the server lacks, commit, spot check, verify).
/// Blocks until done: call it off the main thread. `request_json`: `base_url`, `id_token`,
/// `device_public_key`, `library`, `scratch_dir`, `device_id`, `device_name`, `app_version`,
/// `created_at_unix_ms`, optional `manual` ("Back up now"). `group_key` (32 bytes) is the sync group key;
/// `library_key` (32 bytes) when the library is encrypted, else NULL. `cancel` may be NULL.
/// Result: `{"ok":true,"outcome":"verified","report":{...}}`, `{"ok":true,"outcome":"already_done"}` or
/// `{"ok":true,"outcome":"busy"}` (neither is a failure), else the pinned error shape.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_run(
    request_json: *const c_char,
    group_key: *const u8,
    group_key_len: usize,
    library_key: *const u8,
    library_key_len: usize,
    cancel: *mut c_void,
    progress: Option<BackupProgressFn>,
    progress_ctx: *mut c_void,
) -> *mut c_char {
    run(|| {
        let req = parse(request_json)?;
        let client = client_for(&req)?;
        let gk = key32(group_key, group_key_len)
            .map_err(|_| invalid("the sync key must be 32 bytes"))?
            .ok_or_else(|| invalid("a sync key is needed"))?;
        let keys = BackupKeys::from_group_key(&sync::GroupKey::from_bytes(*gk));
        let lib_key = db_key(library_key, library_key_len).map_err(|_| invalid("the library key must be 32 bytes"))?;
        let hosted = HostedRequest {
            library: std::path::Path::new(str_field(&req, "library")?),
            library_key: lib_key.as_ref(),
            scratch_dir: std::path::Path::new(str_field(&req, "scratch_dir")?),
            device_id: str_field(&req, "device_id")?,
            device_name: str_field(&req, "device_name")?,
            app_version: str_field(&req, "app_version")?,
            created_at_unix_ms: req.get("created_at_unix_ms").and_then(Value::as_i64).unwrap_or(0),
            kind: Kind::Daily,
            manual: req.get("manual").and_then(Value::as_bool).unwrap_or(false),
        };
        let cancel_flag = unsafe { (cancel as *const AtomicBool).as_ref() };
        let mut report = |p: &backup::Progress| {
            let Some(f) = progress else { return };
            let line = json!({
                "table": p.table, "tables_done": p.tables_done, "tables_total": p.tables_total, "rows_done": p.rows_done,
            })
            .to_string();
            if let Ok(c) = std::ffi::CString::new(line) {
                f(c.as_ptr(), progress_ctx);
            }
        };
        let mut hooks = Hooks { cancel: cancel_flag, progress: Some(&mut report) };
        match run_backup(&client, &hosted, &keys, &mut hooks).map_err(|e| error_json(&e))? {
            RunOutcome::Verified(r) => Ok(json!({
                "ok": true,
                "outcome": "verified",
                "report": {
                    "snapshot_id": r.snapshot_id, "rows": r.rows, "chunks": r.chunks,
                    "chunks_uploaded": r.chunks_uploaded, "bytes_uploaded": r.bytes_uploaded,
                    "bytes_stored": r.bytes_stored, "soft_cap_reached": r.soft_cap_reached,
                    "chunks_checked": r.chunks_checked,
                },
            })),
            RunOutcome::AlreadyDone => Ok(json!({ "ok": true, "outcome": "already_done" })),
            RunOutcome::Busy => Ok(json!({ "ok": true, "outcome": "busy" })),
        }
    })
}

fn opt_i64(v: &Value, k: &str) -> Option<i64> {
    v.get(k).and_then(Value::as_i64)
}

fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn num(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

fn decision_json(d: Decision) -> Value {
    match d {
        Decision::Run => json!({ "ok": true, "decision": "run" }),
        Decision::Wait(w) => {
            let mut v = json!({ "ok": true, "decision": "wait" });
            let (name, extra): (&str, Option<(&str, i64)>) = match w {
                Wait::Off => ("off", None),
                Wait::NeedsKey => ("needs_key", None),
                Wait::SignedOut => ("signed_out", None),
                Wait::NotDue => ("not_due", None),
                Wait::Asleep => ("asleep", None),
                Wait::Power => ("power", None),
                Wait::Disk { needed_bytes } => ("disk", Some(("needed_bytes", needed_bytes as i64))),
                Wait::DailyLimit => ("daily_limit", None),
                Wait::Backoff { until_ms } => ("backoff", Some(("until_ms", until_ms))),
                Wait::Wifi => ("wifi", None),
            };
            v["wait"] = json!(name);
            if let Some((k, n)) = extra {
                v[k] = json!(n);
            }
            v
        }
    }
}

/// Whether a backup should run now (`schedule::decide`, or `decide_manual` for "Back up now").
/// `state_json`: `enabled`, `key_confirmed`, `last_verified_ms`, `last_attempt_ms`, `attempts_today`,
/// `failures_in_row`, `last_test_restore_ms`. `conditions_json`: `signed_in`, `on_ac`, `asleep`,
/// `free_disk_bytes`, `scratch_needed_bytes`, `metered`. Result: `{"ok":true,"decision":"run"}` or
/// `{"ok":true,"decision":"wait","wait":"off|needs_key|signed_out|not_due|asleep|power|disk|daily_limit|backoff|wifi"}`
/// (`disk` adds `needed_bytes`, `backoff` adds `until_ms`).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_decide(now_unix_ms: i64, state_json: *const c_char, conditions_json: *const c_char, manual: bool) -> *mut c_char {
    run(|| {
        let s = parse(state_json)?;
        let c = parse(conditions_json)?;
        let state = SchedulerState {
            enabled: flag(&s, "enabled"),
            key_confirmed: flag(&s, "key_confirmed"),
            last_verified_ms: opt_i64(&s, "last_verified_ms"),
            last_attempt_ms: opt_i64(&s, "last_attempt_ms"),
            attempts_today: num(&s, "attempts_today") as u32,
            failures_in_row: num(&s, "failures_in_row") as u32,
            last_test_restore_ms: opt_i64(&s, "last_test_restore_ms"),
        };
        let cond = Conditions {
            signed_in: flag(&c, "signed_in"),
            on_ac: flag(&c, "on_ac"),
            asleep: flag(&c, "asleep"),
            free_disk_bytes: num(&c, "free_disk_bytes"),
            scratch_needed_bytes: num(&c, "scratch_needed_bytes"),
            metered: flag(&c, "metered"),
        };
        let d = if manual { schedule::decide_manual(&state, &cond) } else { schedule::decide(now_unix_ms, &state, &cond) };
        Ok(decision_json(d))
    })
}

/// `schedule::health`. `last_verified_ms` below zero means never. Result:
/// `{"ok":true,"health":"no_backup_yet|healthy|behind|overdue|failing"}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_health(now_unix_ms: i64, last_verified_ms: i64, failures_in_row: u32) -> *mut c_char {
    run(|| {
        let last = (last_verified_ms >= 0).then_some(last_verified_ms);
        let h = match schedule::health(now_unix_ms, last, failures_in_row) {
            schedule::Health::NoBackupYet => "no_backup_yet",
            schedule::Health::Healthy => "healthy",
            schedule::Health::Behind => "behind",
            schedule::Health::Overdue => "overdue",
            schedule::Health::Failing => "failing",
        };
        Ok(json!({ "ok": true, "health": h }))
    })
}

/// Scratch space a snapshot of `library` needs: `{"ok":true,"bytes":n}`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_scratch_needed(library: *const c_char) -> *mut c_char {
    run(|| {
        let l = cstr_to_string(library).ok_or_else(|| invalid("no library"))?;
        Ok(json!({ "ok": true, "bytes": backup::snapshot::scratch_bytes_needed(std::path::Path::new(&l)) }))
    })
}

/// The library `kv` keys the backup shell may touch. Anything else is refused, so this cannot read or
/// write the rest of the library's settings.
const KV_PREFIX: &str = "backup:";

fn kv_key(key: *const c_char) -> Result<String, String> {
    let k = cstr_to_string(key).ok_or_else(|| invalid("no key"))?;
    if !k.starts_with(KV_PREFIX) || k.len() > 80 {
        return Err(invalid("not a backup key"));
    }
    Ok(k)
}

/// `{"ok":true,"value":"..."|null}`. Keys start with `backup:`. NULL for a null store.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_kv_get(store: *mut StoreHandle, key: *const c_char) -> *mut c_char {
    if store.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &(*store).0 };
    run(|| {
        let k = kv_key(key)?;
        let v = s.get_meta(&k).map_err(|e| error_json(&e.into()))?;
        Ok(json!({ "ok": true, "value": v }))
    })
}

/// Sets a `backup:` key, or deletes it when `value` is NULL: `{"ok":true}`. NULL for a null store.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_backup_kv_set(store: *mut StoreHandle, key: *const c_char, value: *const c_char) -> *mut c_char {
    if store.is_null() {
        return std::ptr::null_mut();
    }
    let s = unsafe { &(*store).0 };
    run(|| {
        let k = kv_key(key)?;
        match cstr_to_string(value) {
            Some(v) => s.set_meta(&k, &v),
            None => s.delete_meta(&k),
        }
        .map_err(|e| error_json(&e.into()))?;
        Ok(json!({ "ok": true }))
    })
}
