//! The banner after a restore over an existing library: the commands (backups phase 3, task c4b). The marker is core's
//! (`backup::swap`); `backup::restored_banner` holds what it means. These two commands only read it and carry out the
//! person's choice, then answer with the whole view, so the banner holds no state of its own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::backup::restored_banner::{self as banner, Hooks, Shown};
use crate::backup::swap_launch::unix_ms;
use crate::state::AppState;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BannerAction {
    /// "Keep this library", after the person confirmed.
    Keep,
    /// "Go back to what I had": the next launch puts the old library back.
    GoBack,
    /// "Restart now" after Go back.
    Restart,
    /// "Continue" on the day-30 or failure line.
    Dismiss,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BannerView {
    pub shown: Shown,
    /// A meeting is recording: the restart waits ("Finish the recording to restart.").
    pub recording: bool,
    /// The last action did not work (the screen has its own words for it).
    pub failed: bool,
}

fn view(state: &AppState, failed: bool) -> BannerView {
    let recording = state.meetings.as_ref().is_some_and(|m| m.is_starting_or_recording());
    BannerView { shown: banner::shown(&state.paths.root, unix_ms()), recording, failed }
}

/// How far a restored library's search index has got, as a percent, while one is in use and not finished. The Backups
/// card shows "Search by meaning is still being built" from it and asks again until this says `None`.
#[tauri::command]
pub async fn restore_indexing_percent(state: State<'_, AppState>) -> Result<Option<u8>, ()> {
    if !banner::indexing_applies(&state.paths.root) {
        return Ok(None);
    }
    let Ok(store) = state.io_store() else { return Ok(None) };
    let progress = store.call_blocking(|s| s.embedding_rebuild_progress().ok()).ok().flatten();
    Ok(progress.and_then(|(done, total)| banner::indexing_percent(done, total)))
}

#[tauri::command]
pub fn restored_library_view(state: State<'_, AppState>) -> BannerView {
    view(&state, false)
}

#[tauri::command]
pub async fn restored_library_do(app: AppHandle, state: State<'_, AppState>, action: BannerAction) -> Result<BannerView, ()> {
    let root = state.paths.root.clone();
    let secrets = state.secrets.clone();
    let sync = state.sync.clone();
    let recording = state.meetings.as_ref().is_some_and(|m| m.is_starting_or_recording());
    let restarting = matches!(action, BannerAction::Restart) && !recording;
    let problem = tauri::async_runtime::spawn_blocking(move || {
        // The old identity is dropped once the way back is closed. The hold is lifted before sync is woken, or the wake does nothing.
        let forget = || {
            if let Err(e) = crate::identity::forget_previous(&*secrets) {
                tracing::warn!(error = %e, "could not forget the earlier device identity");
            }
        };
        let wake = || {
            match &sync {
                Some(sync) if sync.recovery_hold() => sync.release_recovery_hold(),
                _ => {}
            }
            crate::syncing::content::nudge_activation();
        };
        let hooks = Hooks { forget_old_identity: &forget, wake_sync: &wake };
        match action {
            BannerAction::Keep => banner::keep(&root, &secrets, &hooks).err(),
            BannerAction::GoBack => banner::go_back(&root, unix_ms()).err(),
            BannerAction::Dismiss => {
                banner::dismiss(&root, unix_ms(), &hooks);
                None
            }
            BannerAction::Restart => None,
        }
    })
    .await
    .unwrap_or(None);
    if let Some(p) = &problem {
        tracing::warn!(problem = %p, "the restored library banner's action did not work");
    }
    if restarting {
        tracing::info!("restarting to put the earlier library back");
        crate::restart::relaunch(&app);
    }
    Ok(view(&state, problem.is_some()))
}
