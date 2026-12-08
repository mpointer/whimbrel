//! Restore my library on a new computer: the commands (backups phase 3, task d3). One command takes the person's
//! action and returns the whole view, so the screen holds no state of its own. The words, the file's text, the
//! passphrase, the sync key and the tokens stay in [`Session`] (Rust); only the view comes back, and it holds none.
//!
//! The feature ships dark: [`new_computer_live::enabled`] is false in release builds, and every command then answers
//! "off" without touching the account, the server or the sync state.

use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::backup::new_computer::{Env, Session, View};
use crate::backup::new_computer_live::{enabled, LiveRestoreEnv};
use crate::l10n::tr;
use crate::state::AppState;

/// The open screen's session, if any, and whether it is a restore over a library this PC already has. Managed by the app.
#[derive(Default)]
pub struct RestoreState(pub Mutex<Option<(bool, Arc<Session>)>>);

/// What the person does. Carries the words and the passphrase in, never out: no `Debug`, no `Serialize`.
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RestoreAction {
    /// Opens the screen at its first step (a locked account goes straight to the lock line).
    Open,
    ChooseWords,
    ChooseNoKey,
    /// Back to the first step.
    Back,
    SubmitWords { words: Vec<String> },
    SubmitFile { passphrase: String },
    CancelNotice,
    /// "Continue" on the sign-out notice: the one enrolment.
    Continue,
    Select { id: String },
    Restore,
    /// "Restore" on "Restore this backup?" (a computer that has a library): the one yes.
    ConfirmGoBack,
    CancelGoBack,
    Stop,
    TryAgain,
    /// "Continue without restoring" and "Cancel" at the picker: sync starts as for any signed-in computer.
    ContinueWithoutRestore,
    /// "Restart now" on the Ready screen.
    Restart,
    Close,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RestoreReply {
    /// False in a build where this feature is not offered: nothing else is set.
    pub enabled: bool,
    pub view: Option<View>,
}

/// What the file picker found. The text stays in the session.
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum RestoreFileResult {
    Chosen { name: String, view: View },
    Cancelled,
    Unreadable,
    Off,
}

fn off() -> RestoreReply {
    RestoreReply { enabled: false, view: None }
}

fn live(app: &AppHandle, state: &AppState, existing: bool) -> Option<Arc<dyn Env>> {
    let sync = state.sync.clone()?;
    let meetings = state.meetings.clone();
    let recording: Arc<dyn Fn() -> bool + Send + Sync> = Arc::new(move || meetings.as_ref().is_some_and(|m| m.is_starting_or_recording()));
    let handle = app.clone();
    let restart: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
        tracing::info!("restarting to switch to the restored library");
        crate::restart::relaunch(&handle);
    });
    Some(Arc::new(LiveRestoreEnv::new(sync, state.secrets.clone(), state.paths.clone(), recording, restart, existing, state.backups.clone(), state.io_lane().cloned())))
}

/// The session in use, made for `existing` only when none is. Only opening a screen (`replace`) swaps a session of the
/// other mode for a new one (the two never share steps or secrets): a query from another card never evicts the screen
/// that is mid-flow, which may be past its enrolment.
fn session_of(app: &AppHandle, restore: &RestoreState, state: &AppState, existing: bool, replace: bool) -> Option<Arc<Session>> {
    let mut slot = restore.0.lock().unwrap_or_else(|p| p.into_inner());
    if replace && slot.as_ref().is_some_and(|(mode, _)| *mode != existing) {
        if let Some((_, old)) = slot.take() {
            old.clear_secrets();
        }
    }
    if slot.is_none() {
        *slot = Some((existing, Arc::new(Session::new(live(app, state, existing)?))));
    }
    slot.as_ref().map(|(_, s)| s.clone())
}

/// Whether the entry may be shown now: the build offers it, and the account has a recovery key (or is locked, or a
/// restore is waiting for the person's choice). Asks the server once. Never shows the entry on any doubt.
#[tauri::command]
pub async fn backup_restore_entry(app: AppHandle, state: State<'_, AppState>, restore: State<'_, RestoreState>, existing: bool) -> Result<bool, ()> {
    if !enabled() {
        return Ok(false);
    }
    let Some(session) = session_of(&app, &restore, &state, existing, false) else { return Ok(false) };
    Ok(tauri::async_runtime::spawn_blocking(move || {
        session.probe();
        let v = session.view();
        v.can_offer || v.held
    })
    .await
    .unwrap_or(false))
}

#[tauri::command]
pub async fn backup_restore_do(app: AppHandle, state: State<'_, AppState>, restore: State<'_, RestoreState>, action: RestoreAction, existing: bool) -> Result<RestoreReply, ()> {
    if !enabled() {
        return Ok(off());
    }
    let Some(session) = session_of(&app, &restore, &state, existing, matches!(action, RestoreAction::Open)) else { return Ok(off()) };
    let view = tauri::async_runtime::spawn_blocking(move || {
        match action {
            RestoreAction::Open => session.open(),
            RestoreAction::ChooseWords => session.choose_words(),
            RestoreAction::ChooseNoKey => session.choose_no_key(),
            RestoreAction::Back => session.back(),
            RestoreAction::SubmitWords { words } => session.submit_words(words),
            RestoreAction::SubmitFile { passphrase } => session.submit_file(passphrase),
            RestoreAction::CancelNotice => session.cancel_notice(),
            RestoreAction::Continue => session.continue_after_notice(),
            RestoreAction::Select { id } => session.select(&id),
            RestoreAction::Restore => session.restore_selected(),
            RestoreAction::ConfirmGoBack => session.confirm_go_back(),
            RestoreAction::CancelGoBack => session.cancel_go_back(),
            RestoreAction::Stop => session.stop(),
            RestoreAction::TryAgain => session.try_again(),
            RestoreAction::ContinueWithoutRestore => session.continue_without_restore(),
            RestoreAction::Restart => session.restart_now(),
            RestoreAction::Close => session.close(),
        }
        session.view()
    })
    .await
    .map_err(|_| ())?;
    Ok(RestoreReply { enabled: true, view: Some(view) })
}

/// The current view without doing anything (the screen polls it while a restore runs).
#[tauri::command]
pub fn backup_restore_view(app: AppHandle, state: State<'_, AppState>, restore: State<'_, RestoreState>, existing: bool) -> RestoreReply {
    if !enabled() {
        return off();
    }
    match session_of(&app, &restore, &state, existing, false) {
        Some(s) => RestoreReply { enabled: true, view: Some(s.view()) },
        None => off(),
    }
}

/// "Open recovery file": Windows' own file picker (the shell reads the file, so the text never crosses to the screen).
#[tauri::command]
pub async fn backup_restore_choose_file(app: AppHandle, state: State<'_, AppState>, restore: State<'_, RestoreState>, existing: bool) -> Result<RestoreFileResult, ()> {
    if !enabled() {
        return Ok(RestoreFileResult::Off);
    }
    let Some(session) = session_of(&app, &restore, &state, existing, false) else { return Ok(RestoreFileResult::Off) };
    Ok(tauri::async_runtime::spawn_blocking(move || {
        let picked = super::parented_dialog(&app, &tr("Choose your recovery file", &[])).add_filter("Text", &["txt"]).blocking_pick_file();
        let Some(picked) = picked else { return RestoreFileResult::Cancelled };
        let Ok(path) = picked.into_path() else { return RestoreFileResult::Unreadable };
        let Some(text) = super::launch::read_recovery_file(&path) else { return RestoreFileResult::Unreadable };
        session.set_file(text);
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        RestoreFileResult::Chosen { name, view: session.view() }
    })
    .await
    .unwrap_or(RestoreFileResult::Unreadable))
}
