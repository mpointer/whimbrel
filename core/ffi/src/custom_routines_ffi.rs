//! Custom routines C-ABI surface (docs/superpowers/specs/2026-11-29-custom-routines-design.md): save,
//! delete and Run now. Thin wrappers over `memory::custom_routine` and `api::routine_runs::run_now`, called
//! by the Mac's routine screens.

use std::ffi::c_char;
use std::ptr;

use crate::{cstr_to_string, json_to_c_string, parse_routing_config, StoreHandle};

fn error_envelope(code: &str) -> String {
    serde_json::json!({ "ok": false, "error": { "kind": code } }).to_string()
}

/// Longest `detail` a Run now error carries, in characters.
const MAX_DETAIL_CHARS: usize = 300;

/// Why Run now or a scheduled check could not start: `{"ok":false,"error":{"kind":<kind>,"detail":<one
/// line>}}`. `kind` is `bad_input` (an argument the shell sent did not parse) or `db` (the store refused);
/// `detail` is the underlying error on one line, at most [`MAX_DETAIL_CHARS`] characters plus "…".
pub(crate) fn run_now_error(kind: &str, detail: &str) -> String {
    let line = detail.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut kept: String = line.chars().take(MAX_DETAIL_CHARS).collect();
    if line.chars().count() > MAX_DETAIL_CHARS {
        kept.push('…');
    }
    serde_json::json!({ "ok": false, "error": { "kind": kind, "detail": kept } }).to_string()
}

/// Creates (`id` 0) or edits (`id` a live custom routine) a custom routine from `input_json` (a
/// `memory::custom_routine::CustomRoutineInput`). Returns `{"ok":true,"data":{"id":N}}`, or
/// `{"ok":false,"error":{"kind":<code>}}` with a `CustomRoutineError::code` (`limit_reached`,
/// `name_too_long`, ...) or `bad_input` for JSON that does not parse. NULL on a null handle or a null
/// `input_json`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_routine_custom_save(handle: *mut StoreHandle, id: i64, input_json: *const c_char) -> *mut c_char {
    if handle.is_null() {
        return ptr::null_mut();
    }
    let Some(raw) = cstr_to_string(input_json) else {
        return ptr::null_mut();
    };
    let Ok(input) = serde_json::from_str::<memory::custom_routine::CustomRoutineInput>(&raw) else {
        return json_to_c_string(error_envelope("bad_input"));
    };
    let store = unsafe { &(*handle).0 };
    let saved = if id == 0 { store.insert_custom_routine(&input) } else { store.update_custom_routine(id, &input).map(|()| id) };
    json_to_c_string(match saved {
        Ok(id) => api::envelope::ok_envelope(&serde_json::json!({ "id": id }).to_string()),
        Err(e) => error_envelope(e.code()),
    })
}

/// Deletes a custom routine (its past results stay). Same envelope as `whimbrel_routine_custom_save`;
/// `not_found` for a built-in or an unknown id. NULL on a null handle.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_routine_custom_delete(handle: *mut StoreHandle, id: i64) -> *mut c_char {
    if handle.is_null() {
        return ptr::null_mut();
    }
    let store = unsafe { &(*handle).0 };
    json_to_c_string(match store.delete_custom_routine(id) {
        Ok(()) => api::envelope::ok_envelope(&serde_json::json!({ "id": id }).to_string()),
        Err(e) => error_envelope(e.code()),
    })
}

/// Runs one routine now, on this device (built-in or custom). Arguments as `whimbrel_routines_tick`
/// without `gate`. Returns `{"ok":true,"data":{"outcome":"ran","runs":[...],"skipped":[...]}}` (empty
/// `runs` and one `skipped` entry, as in `whimbrel_routines_tick`, when the spend cap, a budget, the
/// providers or a failed save stopped it), or `"outcome"` `recording`, `not_runnable` or
/// `not_found` with no runs. When it cannot start, `{"ok":false,"error":{"kind","detail"}}` (see
/// [`run_now_error`]) says why, so the person sees the cause instead of "try again". NULL only on a null handle.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub extern "C" fn whimbrel_routine_run_now(
    handle: *mut StoreHandle,
    id: i64,
    now_unix_ms: i64,
    ollama_model: *const c_char,
    routing_config_json: *const c_char,
    today_events_json: *const c_char,
    gmail_connected: bool,
    recipient_email: *const c_char,
) -> *mut c_char {
    if handle.is_null() {
        return ptr::null_mut();
    }
    let Some(ollama_model) = cstr_to_string(ollama_model) else {
        return json_to_c_string(run_now_error("bad_input", "The local model name was missing or not text."));
    };
    let today_events: Vec<routines::CalendarEventSummary> = match cstr_to_string(today_events_json) {
        None => Vec::new(),
        Some(raw) => match serde_json::from_str(&raw) {
            Ok(events) => events,
            Err(e) => return json_to_c_string(run_now_error("bad_input", &format!("Today's calendar events did not read: {e}"))),
        },
    };
    let recipient_email = cstr_to_string(recipient_email);
    let routing = parse_routing_config(routing_config_json);
    let store = unsafe { &(*handle).0 };
    let report = match api::routine_runs::run_now_report(
        store,
        id,
        now_unix_ms,
        &ollama_model,
        &routing,
        &today_events,
        gmail_connected,
        recipient_email.as_deref(),
    ) {
        Ok(report) => report,
        Err(e) => return json_to_c_string(run_now_error("db", &e.to_string())),
    };
    use api::routine_runs::RunNowOutcome;
    let (name, runs) = match report.outcome {
        RunNowOutcome::Ran(runs) => ("ran", runs),
        RunNowOutcome::Recording => ("recording", Vec::new()),
        RunNowOutcome::NotRunnable => ("not_runnable", Vec::new()),
        RunNowOutcome::NotFound => ("not_found", Vec::new()),
    };
    json_to_c_string(api::envelope::ok_envelope(
        &serde_json::json!({ "outcome": name, "runs": runs, "skipped": report.skipped }).to_string(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};

    fn take(p: *mut c_char) -> serde_json::Value {
        assert!(!p.is_null());
        let s = unsafe { CStr::from_ptr(p) }.to_str().unwrap().to_string();
        crate::whimbrel_core_free_string(p);
        serde_json::from_str(&s).unwrap()
    }

    #[test]
    fn save_edit_delete_and_run_now_through_the_c_abi() {
        let handle = Box::into_raw(Box::new(StoreHandle(memory::Store::open_in_memory().unwrap())));
        let input = CString::new(r#"{"name":"Promises","instructions":"List them.","cadence":{"kind":"daily"},"schedule_hhmm":"09:00"}"#).unwrap();
        let saved = take(whimbrel_routine_custom_save(handle, 0, input.as_ptr()));
        assert_eq!(saved["ok"], true);
        let id = saved["data"]["id"].as_i64().unwrap();
        let long = CString::new(format!(r#"{{"name":"{}","instructions":"x","cadence":{{"kind":"daily"}}}}"#, "n".repeat(61))).unwrap();
        assert_eq!(take(whimbrel_routine_custom_save(handle, id, long.as_ptr()))["error"]["kind"], "name_too_long");
        let junk = CString::new("{").unwrap();
        assert_eq!(take(whimbrel_routine_custom_save(handle, 0, junk.as_ptr()))["error"]["kind"], "bad_input");
        // The list carries the custom routine with its own part.
        let list = take(crate::whimbrel_routines_list(handle));
        let custom = list.as_array().unwrap().iter().find(|r| r["template"] == "custom").expect("custom routine listed");
        assert_eq!(custom["id"].as_i64(), Some(id));
        assert_eq!(custom["custom"]["instructions"], "List them.");
        assert_eq!(custom["custom"]["cadence"]["kind"], "daily");
        assert_eq!(custom["custom"]["notify"], true);
        assert!(list.as_array().unwrap().iter().filter(|r| r["template"] != "custom").all(|r| r.get("custom").is_none()));
        let model = CString::new("gemma4:12b").unwrap();
        let ran = take(whimbrel_routine_run_now(handle, 9_999, 1, model.as_ptr(), ptr::null(), ptr::null(), false, ptr::null()));
        assert_eq!(ran["data"]["outcome"], "not_found");
        // Events that do not parse say so, instead of a bare NULL the screen can only call "try again".
        let bad_events = CString::new("{").unwrap();
        let refused = take(whimbrel_routine_run_now(handle, id, 1, model.as_ptr(), ptr::null(), bad_events.as_ptr(), false, ptr::null()));
        assert_eq!(refused["ok"], false);
        assert_eq!(refused["error"]["kind"], "bad_input");
        assert!(refused["error"]["detail"].as_str().unwrap().starts_with("Today's calendar events did not read"));
        let no_model = take(whimbrel_routine_run_now(handle, id, 1, ptr::null(), ptr::null(), ptr::null(), false, ptr::null()));
        assert_eq!(no_model["error"]["kind"], "bad_input");
        assert_eq!(take(whimbrel_routine_custom_delete(handle, id))["ok"], true);
        assert_eq!(take(whimbrel_routine_custom_delete(handle, id))["error"]["kind"], "not_found");
        unsafe { drop(Box::from_raw(handle)) };
    }

    #[test]
    fn a_run_now_error_is_one_capped_line() {
        let e: serde_json::Value = serde_json::from_str(&run_now_error("db", "database is locked\n  in   routines")).unwrap();
        assert_eq!(e["ok"], false);
        assert_eq!(e["error"]["kind"], "db");
        assert_eq!(e["error"]["detail"], "database is locked in routines");
        let long: serde_json::Value = serde_json::from_str(&run_now_error("db", &"x".repeat(400))).unwrap();
        let detail = long["error"]["detail"].as_str().unwrap();
        assert_eq!(detail.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(detail.ends_with('…'));
    }
}
