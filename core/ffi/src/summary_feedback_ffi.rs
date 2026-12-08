//! The thumbs under a meeting summary: thin wrappers over the `Store` methods in
//! `memory::summary_feedback`. Every function returns `{"ok":true,"data":…}`,
//! `{"ok":false,"error":{"kind":"store"}}` on a database error, or NULL on a null handle or an
//! unreadable argument. Free with `whimbrel_core_free_string`. Device-local and content-free.

use std::ffi::c_char;
use std::ptr;

use memory::summary_feedback::SummaryRating;
use memory::Store;

use crate::speaker_names_ffi::envelope;
use crate::{cstr_to_string, StoreHandle};

fn store<'a>(handle: *mut StoreHandle) -> Option<&'a Store> {
    (!handle.is_null()).then(|| unsafe { &(*handle).0 })
}

/// Records an answer about the meeting's summary on screen. `rating`: "up" or "down".
/// data: the stored row ({"id","meeting_id","rating","at_unix_ms","summary_model",
/// "summary_provider","summary_prompt_version","meeting_length_s","spoken_language"}), or null
/// when the meeting does not exist.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_summary_feedback_record(handle: *mut StoreHandle, meeting_id: i64, rating: *const c_char, now_unix_ms: i64) -> *mut c_char {
    let Some(store) = store(handle) else { return ptr::null_mut() };
    let rating = match cstr_to_string(rating).as_deref() {
        Some("up") => SummaryRating::Up,
        Some("down") => SummaryRating::Down,
        _ => return ptr::null_mut(),
    };
    envelope(store.record_summary_feedback(meeting_id, rating, now_unix_ms))
}

/// The text of the optional email about a stored answer, to be shown to the person and sent by
/// them. `app`: the app's name and version. data: {"subject","body"}, or null for an unknown id.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_summary_feedback_email(handle: *mut StoreHandle, id: i64, app: *const c_char) -> *mut c_char {
    let Some(store) = store(handle) else { return ptr::null_mut() };
    let app = cstr_to_string(app).unwrap_or_default();
    envelope(store.get_summary_feedback(id).map(|fb| fb.map(|fb| serde_json::json!({"subject": fb.email_subject(), "body": fb.email_body(&app)}))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::{CStr, CString};

    fn take(p: *mut c_char) -> serde_json::Value {
        assert!(!p.is_null());
        let v = serde_json::from_str(unsafe { CStr::from_ptr(p) }.to_str().unwrap()).unwrap();
        crate::whimbrel_core_free_string(p);
        v
    }

    fn c(s: &str) -> CString {
        CString::new(s).unwrap()
    }

    #[test]
    fn an_answer_is_stored_and_its_email_text_has_no_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = c(dir.path().join("w.db").to_str().unwrap());
        let handle = crate::whimbrel_memory_open(path.as_ptr(), ptr::null());
        let s = unsafe { &(*handle).0 };
        let m = s
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 0,
                end_unix_ms: Some(600_000),
                title: "Private title".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        s.update_meeting_summary(m, "tldr", &[], &[], &[], "ollama", "llama3.2:3b").unwrap();
        let out = take(whimbrel_summary_feedback_record(handle, m, c("down").as_ptr(), 7));
        assert_eq!(out["data"]["rating"], "down");
        assert_eq!(out["data"]["summary_provider"], "ollama");
        assert_eq!(out["data"]["meeting_length_s"], 600);
        let id = out["data"]["id"].as_i64().unwrap();

        let mail = take(whimbrel_summary_feedback_email(handle, id, c("Whimbrel 0.9.95").as_ptr()));
        let text = mail["data"].to_string();
        assert!(text.contains("Model: llama3.2:3b") && text.contains("Whimbrel 0.9.95"));
        assert!(!text.contains("Private title") && !text.contains("tldr"));
        assert_eq!(take(whimbrel_summary_feedback_email(handle, id + 50, c("x").as_ptr()))["data"], serde_json::Value::Null);
        assert_eq!(take(whimbrel_summary_feedback_record(handle, m + 99, c("up").as_ptr(), 7))["data"], serde_json::Value::Null);

        assert!(whimbrel_summary_feedback_record(handle, m, c("sideways").as_ptr(), 7).is_null());
        assert!(whimbrel_summary_feedback_record(ptr::null_mut(), m, c("up").as_ptr(), 7).is_null());
        crate::whimbrel_memory_close(handle);
    }
}
