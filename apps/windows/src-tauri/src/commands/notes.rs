//! Notes written without a recording (issue 1402, Task 4): the commands the Notes page, a topic page and a citation use.
//! Contract: `docs/superpowers/plans/2026-12-27-notes-interface-contract.md`, sections 2 and 3.
//!
//! What a person can cause (a full note, one deleted on another computer) is a result with a `status`; only a database failure or a
//! missing device id is an error, and neither ever holds note text.

use memory::notes::{DeleteOutcome, FiledTopic, Note, NoteError, NoteSummary, SavedFrom, MAX_NOTE_CHARS};
use memory::Store;
use schemars::JsonSchema;
use serde::Serialize;
use tauri::State;

use super::topic_page::TopicRefView;
use crate::error::CommandError;
use crate::state::AppState;

/// The ids of notes that rows from other computers changed or removed.
pub const NOTES_CHANGED_EVENT: &str = "notes-changed";

/// How many notes the page lists. Everything a person typed is well under it; search reaches the rest.
const LIST_LIMIT: usize = 5_000;

#[derive(Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteTextView {
    pub id: String,
    pub body: String,
    pub created_ms: i64,
    pub edited_ms: i64,
    pub author_device_id: String,
    pub conflict_of: Option<String>,
}

/// Never prints the text.
impl std::fmt::Debug for NoteTextView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NoteTextView").field("id", &self.id).field("edited_ms", &self.edited_ms).finish_non_exhaustive()
    }
}

impl From<Note> for NoteTextView {
    fn from(n: Note) -> Self {
        NoteTextView { id: n.id, body: n.body, created_ms: n.created_ms, edited_ms: n.edited_ms, author_device_id: n.author_device_id, conflict_of: n.conflict_of }
    }
}

/// A note as a list shows it.
#[derive(Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct NoteSummaryView {
    pub id: String,
    pub title: String,
    pub preview: String,
    pub created_ms: i64,
    pub edited_ms: i64,
    pub conflict_of: Option<String>,
    /// None: the note is unfiled.
    pub topic_keys: Vec<String>,
}

impl From<NoteSummary> for NoteSummaryView {
    fn from(n: NoteSummary) -> Self {
        NoteSummaryView {
            id: n.id,
            title: n.title,
            preview: n.preview,
            created_ms: n.created_ms,
            edited_ms: n.edited_ms,
            conflict_of: n.conflict_of,
            topic_keys: n.topic_keys,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum NoteResult {
    Ok { note: NoteTextView },
    /// The text sent is what was stored.
    Unchanged { note: NoteTextView },
    /// Nothing was typed since `loaded`, and another computer changed the note: this is its text.
    Newer { note: NoteTextView },
    /// Both changed. `note` holds what was typed, `copy` the other text.
    Conflict { note: NoteTextView, copy: NoteTextView },
    Deleted,
    /// Not deleted: the text is no longer the one that was seen.
    Changed { note: NoteTextView },
    Empty,
    Full { limit: usize },
    /// Deleted, or never there.
    Missing,
    /// Deleted for good with its client: the text must not be saved again as a new note.
    Purged,
    UnknownTopic,
    EmptyName,
    Filed { note: NoteTextView, topic: TopicRefView, existed: bool },
}

#[derive(Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TopicNotesView {
    pub notes: Vec<NoteSummaryView>,
    pub total: i64,
}

/// A device that holds notes sync back until it is updated or removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WaitingDevice {
    /// Pass to `client_retire_device`.
    pub id: String,
    pub name: String,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn store_error(e: impl std::fmt::Display) -> CommandError {
    CommandError::store(e.to_string())
}

fn device_id(state: &AppState) -> Result<String, CommandError> {
    state.identity.as_ref().map(|i| i.device_id.clone()).ok_or_else(|| store_error(NoteError::NoDevice))
}

/// What a person can cause as a result, the rest as an error.
fn outcome(e: NoteError) -> Result<NoteResult, CommandError> {
    Ok(match e {
        NoteError::Empty => NoteResult::Empty,
        NoteError::TooLong { .. } => NoteResult::Full { limit: MAX_NOTE_CHARS },
        NoteError::NotFound => NoteResult::Missing,
        NoteError::UnknownTopic => NoteResult::UnknownTopic,
        NoteError::EmptyName => NoteResult::EmptyName,
        NoteError::NoDevice | NoteError::Db(_) => return Err(store_error(e)),
    })
}

/// Missing or purged, read in the same store job as the call that found nothing.
fn gone(s: &Store, id: &str) -> Result<NoteResult, CommandError> {
    Ok(if s.note_was_purged(id).map_err(store_error)? { NoteResult::Purged } else { NoteResult::Missing })
}

fn read(s: &Store, id: &str) -> Result<NoteResult, CommandError> {
    match s.get_note(id).map_err(store_error)? {
        Some(note) => Ok(NoteResult::Ok { note: note.into() }),
        None => gone(s, id),
    }
}

fn create(s: &Store, body: &str, device: &str, now: i64) -> Result<NoteResult, CommandError> {
    s.create_note(body, device, now).map(|n| NoteResult::Ok { note: n.into() }).or_else(outcome)
}

fn save(s: &Store, id: &str, loaded: &str, body: &str, device: &str, now: i64) -> Result<NoteResult, CommandError> {
    match s.save_note_from(id, loaded, body, device, now) {
        Ok(SavedFrom::Saved(n)) => Ok(NoteResult::Ok { note: n.into() }),
        Ok(SavedFrom::Unchanged(n)) => Ok(NoteResult::Unchanged { note: n.into() }),
        Ok(SavedFrom::Newer(n)) => Ok(NoteResult::Newer { note: n.into() }),
        Ok(SavedFrom::Conflict { note, copy }) => Ok(NoteResult::Conflict { note: note.into(), copy: copy.into() }),
        Err(NoteError::NotFound) => gone(s, id),
        Err(e) => outcome(e),
    }
}

fn delete(s: &Store, id: &str, seen: &str, device: &str, now: i64) -> Result<NoteResult, CommandError> {
    match s.delete_note_if_unchanged(id, seen, device, now) {
        Ok(DeleteOutcome::Deleted(_)) => Ok(NoteResult::Deleted),
        Ok(DeleteOutcome::Changed(n)) => Ok(NoteResult::Changed { note: n.into() }),
        Err(NoteError::NotFound) => gone(s, id),
        Err(e) => outcome(e),
    }
}

/// The note after its topics changed.
fn after(s: &Store, id: &str, done: Result<(), NoteError>) -> Result<NoteResult, CommandError> {
    match done {
        Ok(()) => read(s, id),
        Err(NoteError::NotFound) => gone(s, id),
        Err(e) => outcome(e),
    }
}

fn create_topic(s: &Store, id: &str, name: &str, now: i64) -> Result<NoteResult, CommandError> {
    match s.create_topic_and_file(name, id, now) {
        Ok(FiledTopic { topic, existed }) => Ok(match read(s, id)? {
            NoteResult::Ok { note } => NoteResult::Filed { note, topic: topic.into(), existed },
            other => other,
        }),
        Err(NoteError::NotFound) => gone(s, id),
        Err(e) => outcome(e),
    }
}

/// Whether the app shows notes at all. It hides screens only.
#[tauri::command]
pub fn notes_enabled() -> bool {
    memory::notes::notes_enabled()
}

#[tauri::command]
pub async fn note_create(state: State<'_, AppState>, body: String) -> Result<NoteResult, CommandError> {
    let device = device_id(&state)?;
    state.store()?.call(move |s| create(s, &body, &device, now_ms())).await?
}

/// `loaded`: the text the editor loaded or last saved.
#[tauri::command]
pub async fn note_save(state: State<'_, AppState>, id: String, loaded: String, body: String) -> Result<NoteResult, CommandError> {
    let device = device_id(&state)?;
    state.store()?.call(move |s| save(s, &id, &loaded, &body, &device, now_ms())).await?
}

#[tauri::command]
pub async fn note_get(state: State<'_, AppState>, id: String) -> Result<NoteResult, CommandError> {
    state.store()?.call(move |s| read(s, &id)).await?
}

#[tauri::command]
pub async fn note_list(state: State<'_, AppState>, query: Option<String>) -> Result<Vec<NoteSummaryView>, CommandError> {
    let list = state.store()?.call(move |s| s.list_notes(query.as_deref(), 0, LIST_LIMIT)).await?.map_err(store_error)?;
    Ok(list.into_iter().map(Into::into).collect())
}

/// Called when Undo has ended. `seen`: the text the person deleted.
#[tauri::command]
pub async fn note_delete(state: State<'_, AppState>, id: String, seen: String) -> Result<NoteResult, CommandError> {
    let device = device_id(&state)?;
    state.store()?.call(move |s| delete(s, &id, &seen, &device, now_ms())).await?
}

/// The editor closed: its last save is sent now, not after ten seconds.
#[tauri::command]
pub async fn note_editor_closed(state: State<'_, AppState>, id: String) -> Result<(), CommandError> {
    state.store()?.call(move |s| s.note_editor_closed(&id)).await?.map_err(store_error)
}

/// The note behind a citation or a search result.
#[tauri::command]
pub async fn note_for_item(state: State<'_, AppState>, item_id: i64) -> Result<Option<String>, CommandError> {
    state.store()?.call(move |s| s.note_id_for_item(item_id)).await?.map_err(store_error)
}

#[tauri::command]
pub async fn note_topics(state: State<'_, AppState>, id: String) -> Result<Vec<TopicRefView>, CommandError> {
    match state.store()?.call(move |s| s.note_topics(&id)).await? {
        Ok(topics) => Ok(topics.into_iter().map(Into::into).collect()),
        // Deleted meanwhile: the next save or read says so.
        Err(NoteError::NotFound) => Ok(Vec::new()),
        Err(e) => Err(store_error(e)),
    }
}

#[tauri::command]
pub async fn note_file(state: State<'_, AppState>, id: String, topic_key: String) -> Result<NoteResult, CommandError> {
    state.store()?.call(move |s| after(s, &id, s.file_note(&id, &topic_key, now_ms()))).await?
}

#[tauri::command]
pub async fn note_unfile(state: State<'_, AppState>, id: String, topic_key: String) -> Result<NoteResult, CommandError> {
    state.store()?.call(move |s| after(s, &id, s.unfile_note(&id, &topic_key, now_ms()))).await?
}

/// May load the local model, so it runs on the slow lane: a save never waits for it.
#[tauri::command]
pub async fn note_suggest_topic(state: State<'_, AppState>, id: String) -> Result<Option<TopicRefView>, CommandError> {
    match state.slow_store()?.call(move |s| s.suggest_topic(&id)).await? {
        Ok(topic) => Ok(topic.map(Into::into)),
        Err(NoteError::NotFound) => Ok(None),
        Err(e) => Err(store_error(e)),
    }
}

#[tauri::command]
pub async fn note_leave_unfiled(state: State<'_, AppState>, id: String) -> Result<NoteResult, CommandError> {
    state.store()?.call(move |s| after(s, &id, s.leave_note_unfiled(&id, now_ms()))).await?
}

#[tauri::command]
pub async fn note_create_topic_and_file(state: State<'_, AppState>, id: String, name: String) -> Result<NoteResult, CommandError> {
    state.store()?.call(move |s| create_topic(s, &id, &name, now_ms())).await?
}

#[tauri::command]
pub async fn topic_notes(state: State<'_, AppState>, topic_id: i64, limit: usize) -> Result<TopicNotesView, CommandError> {
    match state.store()?.call(move |s| s.topic_notes(topic_id, limit)).await? {
        Ok((notes, total)) => Ok(TopicNotesView { notes: notes.into_iter().map(Into::into).collect(), total }),
        // Deleted while its page was open: the page goes on its next reload.
        Err(NoteError::UnknownTopic) => Ok(TopicNotesView { notes: Vec::new(), total: 0 }),
        Err(e) => Err(store_error(e)),
    }
}

/// The devices that hold notes sync back; empty when it is not held back.
#[tauri::command]
pub async fn notes_waiting_devices(state: State<'_, AppState>) -> Result<Vec<WaitingDevice>, CommandError> {
    let labeler = state.device_labeler();
    let ids = state.store()?.call(|s| s.notes_waiting_device_ids()).await?.map_err(store_error)?;
    Ok(ids.into_iter().map(|id| WaitingDevice { name: labeler.label(&id), id }).collect())
}

/// The page holds text not saved yet, or a delete that Undo can still stop (see `notes_closing`).
#[tauri::command]
pub fn notes_unsaved(unsaved: bool) {
    crate::notes_closing::set_unsaved(unsaved);
}

/// The page's answer to `notes-save-now`.
#[tauri::command]
pub fn notes_saved_now(request: u64, saved: bool) {
    crate::notes_closing::answered(request, saved);
}

static APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

/// The app whose main window hears about notes a sync round changed. Set before sync starts.
pub fn set_app(app: &tauri::AppHandle) {
    let _ = APP.set(app.clone());
}

/// After every sync round, failed ones too (a round can apply rows before it fails). The only caller of `take_changed_note_ids`:
/// a call empties the list. With no window open the ids are dropped; a new page reads everything.
pub fn tell_changed() {
    let ids = memory::notes::take_changed_note_ids();
    if let (false, Some(app)) = (ids.is_empty(), APP.get()) {
        let _ = tauri::Emitter::emit_to(app, crate::app::MAIN_WINDOW, NOTES_CHANGED_EVENT, ids);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PC: &str = "this-pc";

    fn store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn made(s: &Store, body: &str) -> NoteTextView {
        match create(s, body, PC, 1_000).unwrap() {
            NoteResult::Ok { note } => note,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_a_person_can_cause_is_a_result_and_not_an_error() {
        let s = store();
        let n = made(&s, "Offsite");
        assert_eq!(create(&s, " \n", PC, 1).unwrap(), NoteResult::Empty);
        assert_eq!(create(&s, &"x".repeat(MAX_NOTE_CHARS + 1), PC, 1).unwrap(), NoteResult::Full { limit: MAX_NOTE_CHARS });
        assert_eq!(save(&s, "nope", "", "text", PC, 1).unwrap(), NoteResult::Missing);
        assert_eq!(after(&s, &n.id, s.file_note(&n.id, "nope", 1)).unwrap(), NoteResult::UnknownTopic);
        assert_eq!(create_topic(&s, &n.id, "  ", 1).unwrap(), NoteResult::EmptyName);
        assert!(create(&s, "text", "", 1).is_err(), "no device id is an error");
    }

    #[test]
    fn a_save_says_which_of_the_four_things_happened() {
        let s = store();
        let n = made(&s, "one");
        assert!(matches!(save(&s, &n.id, "one", "one", PC, 2).unwrap(), NoteResult::Unchanged { .. }));
        assert!(matches!(save(&s, &n.id, "one", "two", PC, 3).unwrap(), NoteResult::Ok { note } if note.body == "two"));
        assert!(matches!(save(&s, &n.id, "one", "one", PC, 4).unwrap(), NoteResult::Newer { note } if note.body == "two"));
        match save(&s, &n.id, "one", "three", PC, 5).unwrap() {
            NoteResult::Conflict { note, copy } => {
                assert_eq!((note.body.as_str(), copy.body.as_str()), ("three", "two"));
                assert_eq!(copy.conflict_of, Some(n.id));
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_delete_keeps_a_note_whose_text_changed_since_it_was_seen() {
        let s = store();
        let n = made(&s, "one");
        assert!(matches!(delete(&s, &n.id, "older", PC, 2).unwrap(), NoteResult::Changed { note } if note.body == "one"));
        assert_eq!(delete(&s, &n.id, "one", PC, 3).unwrap(), NoteResult::Deleted);
        assert_eq!(save(&s, &n.id, "one", "two", PC, 4).unwrap(), NoteResult::Missing, "deleted, so the page saves the text as a new note");
    }

    #[test]
    fn a_new_topic_is_filed_at_once_and_a_taken_name_says_so() {
        let s = store();
        let (a, b) = (made(&s, "one"), made(&s, "two"));
        assert!(matches!(create_topic(&s, &a.id, "Offsite 2027", 2).unwrap(), NoteResult::Filed { existed: false, .. }));
        assert!(matches!(create_topic(&s, &b.id, "offsite  2027", 3).unwrap(), NoteResult::Filed { existed: true, .. }));
    }

    #[test]
    fn results_have_the_shape_the_contract_gives() {
        let s = store();
        let v = serde_json::to_value(NoteResult::Ok { note: made(&s, "one") }).unwrap();
        assert_eq!(v["status"], "ok");
        assert_eq!(v["note"]["createdMs"], 1_000);
        assert!(v["note"].get("version").is_none());
        assert_eq!(serde_json::to_value(NoteResult::UnknownTopic).unwrap()["status"], "unknownTopic");
        assert_eq!(serde_json::to_value(NoteResult::Full { limit: 5 }).unwrap(), serde_json::json!({ "status": "full", "limit": 5 }));
    }

    #[test]
    fn a_note_never_prints_its_text() {
        assert!(!format!("{:?}", NoteResult::Ok { note: made(&store(), "private words") }).contains("private"));
    }
}
