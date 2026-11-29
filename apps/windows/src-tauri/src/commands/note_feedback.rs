//! "How are these notes? Good / Not good" at the foot of a finished note. The answers stay on
//! this PC in one settings key that settings sync does not list (`crate::note_feedback`). The
//! UI asks once per meeting: [`note_feedback_settled`] says whether it already has.

use tauri::State;

use crate::error::CommandError;
use crate::l10n::tr;
use crate::note_feedback::{Entry, NoteRating};
use crate::settings::SettingsFile;
use crate::state::AppState;

fn save(settings: &SettingsFile) -> Result<(), CommandError> {
    settings.save().map_err(|e| CommandError::invalid_input(tr("Could not save settings: {error}", &[("error", &e.to_string())])))
}

/// Whether this meeting's question is done: answered or hidden on this PC.
#[tauri::command]
pub fn note_feedback_settled(state: State<'_, AppState>, meeting_id: i64) -> bool {
    state.settings.lock().unwrap().note_feedback_log().is_settled(meeting_id)
}

/// Logs an answer with the model that wrote the summary on screen.
#[tauri::command]
pub fn note_feedback_record(
    state: State<'_, AppState>,
    meeting_id: i64,
    rating: NoteRating,
    summary_model: Option<String>,
    summary_provider: Option<String>,
) -> Result<(), CommandError> {
    let mut settings = state.settings.lock().unwrap();
    let mut log = settings.note_feedback_log();
    log.record(Entry { meeting_id, rating, summary_model, summary_provider, at_unix_ms: chrono::Utc::now().timestamp_millis() });
    settings.set_note_feedback_log(&log);
    save(&settings)
}

/// Closes the question on this meeting without an answer.
#[tauri::command]
pub fn note_feedback_hide(state: State<'_, AppState>, meeting_id: i64) -> Result<(), CommandError> {
    let mut settings = state.settings.lock().unwrap();
    let mut log = settings.note_feedback_log();
    log.hide(meeting_id);
    settings.set_note_feedback_log(&log);
    save(&settings)
}
