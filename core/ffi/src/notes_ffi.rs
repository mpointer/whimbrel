//! Notes C-ABI (issue 1402), for the Mac and the phones. JSON results are freed with
//! `whimbrel_core_free_string` and use snake_case keys.
//!
//! Unlike most topic calls, the outcomes a person can cause come back as JSON (`{"status":..}`).
//! NULL means only a null handle, an unreadable argument, an empty device id or a database error.
//! No note text is ever logged here.

use std::ffi::c_char;
use std::ptr;

use memory::notes::{take_changed_note_ids, DeleteOutcome, Note, NoteError, SavedFrom, MAX_NOTE_CHARS};
use memory::Store;
use serde_json::{json, Value};

use crate::{cstr_to_string, json_to_c_string, StoreHandle};

/// Every note a list asks for: more than a person keeps, and a bound on the reply.
const LIST_LIMIT: usize = 10_000;

fn store<'a>(handle: *mut StoreHandle) -> Option<&'a Store> {
    (!handle.is_null()).then(|| unsafe { &(*handle).0 })
}

fn out(v: Option<Value>) -> *mut c_char {
    v.map_or(ptr::null_mut(), |v| json_to_c_string(v.to_string()))
}

fn note_json(n: &Note) -> Value {
    json!({
        "id": n.id,
        "body": n.body,
        "created_ms": n.created_ms,
        "edited_ms": n.edited_ms,
        "author_device_id": n.author_device_id,
        "conflict_of": n.conflict_of,
    })
}

fn ok(n: &Note) -> Value {
    json!({ "status": "ok", "note": note_json(n) })
}

/// The outcomes a person can cause, as a status. `None`: no device id or a database error.
fn refused(e: &NoteError) -> Option<Value> {
    match e {
        NoteError::Empty => Some(json!({ "status": "empty" })),
        NoteError::TooLong { .. } => Some(json!({ "status": "full", "limit": MAX_NOTE_CHARS })),
        NoteError::NotFound => Some(json!({ "status": "missing" })),
        NoteError::UnknownTopic => Some(json!({ "status": "unknown_topic" })),
        NoteError::EmptyName => Some(json!({ "status": "empty_name" })),
        NoteError::NoDevice | NoteError::Db(_) => None,
    }
}

/// `{"status":"ok","note":Note}` for the note as it now is, `missing` when it is gone.
fn current(s: &Store, id: &str) -> Option<Value> {
    match s.get_note(id).ok()? {
        Some(n) => Some(ok(&n)),
        None => Some(json!({ "status": "missing" })),
    }
}

/// Whether the apps show notes. False in every release until notes are finished everywhere.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_notes_enabled() -> bool {
    memory::notes::notes_enabled()
}

/// A new note. `ok`, `empty` or `full`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_create_json(
    handle: *mut StoreHandle,
    body: *const c_char,
    device_id: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(body), Some(device)) = (store(handle), cstr_to_string(body), cstr_to_string(device_id)) else {
        return ptr::null_mut();
    };
    out(match s.create_note(&body, &device, api::util::now_unix_ms()) {
        Ok(n) => Some(ok(&n)),
        Err(e) => refused(&e),
    })
}

/// Saves what an editor holds. `loaded` is the text it loaded or last saved. `ok`, `unchanged`,
/// `newer` (nothing typed since `loaded` and the stored text changed: show `note`), `conflict`
/// (both changed: `note` holds what was typed, `copy` the other text), `empty`, `full`, `missing`
/// (deleted while open: keep the text as a new note) or `purged` (deleted for good with its
/// client: do not keep the text).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_save_json(
    handle: *mut StoreHandle,
    id: *const c_char,
    loaded: *const c_char,
    body: *const c_char,
    device_id: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(id), Some(loaded), Some(body), Some(device)) = (
        store(handle),
        cstr_to_string(id),
        cstr_to_string(loaded),
        cstr_to_string(body),
        cstr_to_string(device_id),
    ) else {
        return ptr::null_mut();
    };
    out(match s.save_note_from(&id, &loaded, &body, &device, api::util::now_unix_ms()) {
        Ok(SavedFrom::Saved(n)) => Some(ok(&n)),
        Ok(SavedFrom::Unchanged(n)) => Some(json!({ "status": "unchanged", "note": note_json(&n) })),
        Ok(SavedFrom::Newer(n)) => Some(json!({ "status": "newer", "note": note_json(&n) })),
        Ok(SavedFrom::Conflict { note, copy }) => {
            Some(json!({ "status": "conflict", "note": note_json(&note), "copy": note_json(&copy) }))
        }
        Err(NoteError::NotFound) => match s.note_was_purged(&id) {
            Ok(true) => Some(json!({ "status": "purged" })),
            Ok(false) => Some(json!({ "status": "missing" })),
            Err(_) => None,
        },
        Err(e) => refused(&e),
    })
}

/// One note. `ok` or `missing`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_get_json(handle: *mut StoreHandle, id: *const c_char) -> *mut c_char {
    let (Some(s), Some(id)) = (store(handle), cstr_to_string(id)) else {
        return ptr::null_mut();
    };
    out(current(s, &id))
}

/// `[NoteSummary]`, newest edit first. `query` NULL or empty: every note.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_list_json(handle: *mut StoreHandle, query: *const c_char) -> *mut c_char {
    let Some(s) = store(handle) else {
        return ptr::null_mut();
    };
    let query = cstr_to_string(query).filter(|q| !q.trim().is_empty());
    out(s
        .list_notes(query.as_deref(), 0, LIST_LIMIT)
        .ok()
        .and_then(|l| serde_json::to_value(l).ok()))
}

/// Deletes a note whose text is still `seen`. `deleted`, `changed` (the text is no longer `seen`:
/// nothing was deleted, `note` is how it now reads) or `missing`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_delete_json(
    handle: *mut StoreHandle,
    id: *const c_char,
    seen: *const c_char,
    device_id: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(id), Some(seen), Some(device)) = (
        store(handle),
        cstr_to_string(id),
        cstr_to_string(seen),
        cstr_to_string(device_id),
    ) else {
        return ptr::null_mut();
    };
    out(match s.delete_note_if_unchanged(&id, &seen, &device, api::util::now_unix_ms()) {
        Ok(DeleteOutcome::Deleted(_)) => Some(json!({ "status": "deleted" })),
        Ok(DeleteOutcome::Changed(n)) => Some(json!({ "status": "changed", "note": note_json(&n) })),
        Err(e) => refused(&e),
    })
}

/// The editor closed: the waiting save is sent now instead of after ten seconds. `0` ok, `-1` failure.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_editor_closed(handle: *mut StoreHandle, id: *const c_char) -> i32 {
    let (Some(s), Some(id)) = (store(handle), cstr_to_string(id)) else {
        return -1;
    };
    match s.note_editor_closed(&id) {
        Ok(()) => 0,
        Err(_) => -1,
    }
}

/// `{"note_id":"…"|null}`: the note whose copy is `items` row `item_id` (what a citation holds).
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_for_item_json(handle: *mut StoreHandle, item_id: i64) -> *mut c_char {
    out(store(handle)
        .and_then(|s| s.note_id_for_item(item_id).ok())
        .map(|id| json!({ "note_id": id })))
}

/// `["device id", ..]`: the devices holding notes sync back until they update. Empty: notes sync.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_notes_waiting_devices_json(handle: *mut StoreHandle) -> *mut c_char {
    out(store(handle)
        .and_then(|s| s.notes_waiting_device_ids().ok())
        .map(|ids| json!(ids)))
}

/// `["note id", ..]`: the notes that rows from other computers changed or removed since the last
/// call. Call after each sync round, from one place: a call empties the list for the whole process.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_notes_take_changed_json() -> *mut c_char {
    out(Some(json!(take_changed_note_ids())))
}

/// `[{"topic_id","key","name"}]`: the note's live topics, following merges.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_topics_json(handle: *mut StoreHandle, id: *const c_char) -> *mut c_char {
    let (Some(s), Some(id)) = (store(handle), cstr_to_string(id)) else {
        return ptr::null_mut();
    };
    out(match s.note_topics(&id) {
        Ok(topics) => serde_json::to_value(topics).ok(),
        Err(NoteError::NotFound) => Some(json!([])),
        Err(_) => None,
    })
}

/// Files the note under the topic with `topic_key`. `ok`, `missing` or `unknown_topic`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_file_json(
    handle: *mut StoreHandle,
    id: *const c_char,
    topic_key: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(id), Some(key)) = (store(handle), cstr_to_string(id), cstr_to_string(topic_key)) else {
        return ptr::null_mut();
    };
    out(match s.file_note(&id, &key, api::util::now_unix_ms()) {
        Ok(()) => current(s, &id),
        Err(e) => refused(&e),
    })
}

/// Takes the note out of the topic with `topic_key`. `ok`, `missing` or `unknown_topic`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_unfile_json(
    handle: *mut StoreHandle,
    id: *const c_char,
    topic_key: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(id), Some(key)) = (store(handle), cstr_to_string(id), cstr_to_string(topic_key)) else {
        return ptr::null_mut();
    };
    out(match s.unfile_note(&id, &key, api::util::now_unix_ms()) {
        Ok(()) => current(s, &id),
        Err(e) => refused(&e),
    })
}

/// `{"topic":{"topic_id","key","name"}|null}`: the topic to offer for the note. null: under 20
/// words, already filed, "Leave unfiled" chosen, or nothing close enough. No hosted model call.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_suggest_topic_json(handle: *mut StoreHandle, id: *const c_char) -> *mut c_char {
    let (Some(s), Some(id)) = (store(handle), cstr_to_string(id)) else {
        return ptr::null_mut();
    };
    out(match s.suggest_topic(&id) {
        Ok(topic) => Some(json!({ "topic": topic })),
        Err(NoteError::NotFound) => Some(json!({ "topic": null })),
        Err(_) => None,
    })
}

/// Remembers "Leave unfiled", so no topic is offered for the note again. `ok` or `missing`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_leave_unfiled_json(handle: *mut StoreHandle, id: *const c_char) -> *mut c_char {
    let (Some(s), Some(id)) = (store(handle), cstr_to_string(id)) else {
        return ptr::null_mut();
    };
    out(match s.leave_note_unfiled(&id, api::util::now_unix_ms()) {
        Ok(()) => current(s, &id),
        Err(e) => refused(&e),
    })
}

/// Creates a topic named `name` and files the note under it, in one transaction.
/// `{"status":"filed","note":Note,"topic":{..},"existed":bool}` (`existed`: a topic of that name
/// was already there and the note is filed under it), `missing` or `empty_name`.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_note_create_topic_and_file_json(
    handle: *mut StoreHandle,
    id: *const c_char,
    name: *const c_char,
) -> *mut c_char {
    let (Some(s), Some(id), Some(name)) = (store(handle), cstr_to_string(id), cstr_to_string(name)) else {
        return ptr::null_mut();
    };
    out(match s.create_topic_and_file(&name, &id, api::util::now_unix_ms()) {
        Ok(filed) => match s.get_note(&id) {
            Ok(Some(n)) => Some(json!({
                "status": "filed",
                "note": note_json(&n),
                "topic": filed.topic,
                "existed": filed.existed,
            })),
            Ok(None) => Some(json!({ "status": "missing" })),
            Err(_) => None,
        },
        Err(e) => refused(&e),
    })
}

/// `{"notes":[NoteSummary],"total":N}`: a topic's notes, newest edit first, and how many there are.
#[unsafe(no_mangle)]
pub extern "C" fn whimbrel_topic_notes_json(handle: *mut StoreHandle, topic_id: i64, limit: u32) -> *mut c_char {
    out(store(handle)
        .and_then(|s| s.topic_notes(topic_id, limit as usize).ok())
        .and_then(|(notes, total)| Some(json!({ "notes": serde_json::to_value(notes).ok()?, "total": total }))))
}
