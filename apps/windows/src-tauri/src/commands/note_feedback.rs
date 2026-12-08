//! "How is this summary? Good / Not good" at the foot of a finished note. The answers stay on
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

/// Logs an answer with the model that wrote the summary on screen, and stores it in the core with the summary's
/// facts (model, provider, prompt version, meeting length, language; no text). Returns the `mailto:` link of the
/// optional email about the answer, which the UI opens only if the person asks: the person reads it and sends it.
/// `None` when the core could not store the answer (the answer is still kept in the settings log).
#[tauri::command]
pub async fn note_feedback_record(
    state: State<'_, AppState>,
    meeting_id: i64,
    rating: NoteRating,
    summary_model: Option<String>,
    summary_provider: Option<String>,
) -> Result<Option<String>, CommandError> {
    let now = chrono::Utc::now().timestamp_millis();
    {
        let mut settings = state.settings.lock().unwrap();
        let mut log = settings.note_feedback_log();
        log.record(Entry { meeting_id, rating, summary_model, summary_provider, at_unix_ms: now });
        settings.set_note_feedback_log(&log);
        save(&settings)?;
    }
    let core_rating = match rating {
        NoteRating::Good => memory::summary_feedback::SummaryRating::Up,
        NoteRating::NotGood => memory::summary_feedback::SummaryRating::Down,
    };
    let stored = match state.store() {
        Ok(store) => store.call(move |s| s.record_summary_feedback(meeting_id, core_rating, now)).await.ok(),
        Err(_) => None,
    };
    match stored {
        Some(Ok(Some(fb))) => {
            let app = format!("Whimbrel {} (Windows)", env!("CARGO_PKG_VERSION"));
            Ok(Some(crate::feedback::text_mail_url(&fb.email_subject(), &fb.email_body(&app))))
        }
        Some(Ok(None)) => Ok(None),
        _ => {
            tracing::warn!("could not store the note feedback in the core");
            Ok(None)
        }
    }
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
