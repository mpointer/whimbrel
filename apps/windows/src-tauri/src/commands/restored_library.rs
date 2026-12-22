//! The banner after a restore over an existing library: the commands (backups phase 3, task c4b). The marker is core's
//! (`backup::swap`); `backup::restored_banner` holds what it means. These two commands only read it and carry out the
//! person's choice, then answer with the whole view, so the banner holds no state of its own.

use std::sync::Arc;

use backup::http::{ServerError, StartedFresh};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};

use crate::backup::restored_banner::{self as banner, Hooks, Shown};
use crate::backup::start_fresh::{self, Problem, Steps};
use crate::backup::swap_launch::unix_ms;
use crate::state::AppState;
use crate::store_actor::StoreHandle;
use crate::syncing::controller::SyncController;

#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum BannerAction {
    /// "Keep this library", after the person confirmed.
    Keep,
    /// "Start fresh with this library", after the person confirmed.
    StartFresh,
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
    /// "Start fresh with this library" can be offered: sync is set up and the library is open.
    pub can_start_fresh: bool,
    /// Why the last "Start fresh" did not finish.
    pub start_fresh_problem: Option<Problem>,
}

fn view(state: &AppState, failed: bool) -> BannerView {
    let recording = state.meetings.as_ref().is_some_and(|m| m.is_starting_or_recording());
    let can_start_fresh = state.sync.as_ref().is_some_and(|s| s.backup_base_url().is_ok()) && state.io_store().is_ok();
    BannerView { shown: banner::shown(&state.paths.root, unix_ms()), recording, failed, can_start_fresh, start_fresh_problem: None }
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
    let store = state.io_store().ok().cloned();
    let problem = tauri::async_runtime::spawn_blocking(move || {
        // The old identity is dropped once the way back is closed. The hold is lifted before sync is woken, or the wake does nothing.
        let forget = || {
            // Before sync is woken: the first round must know the old id.
            if let Some(store) = &store {
                crate::backup::restore_identity::list_kept(&root, store);
            }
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
        // Leaving the choice drops an unfinished Start fresh: its id would hand back that old database.
        let left_the_choice = || {
            if let Some(sync) = &sync {
                sync.forget_start_fresh_request();
            }
        };
        match action {
            BannerAction::Keep => {
                let done = banner::keep(&root, &secrets, &hooks);
                if done.is_ok() {
                    left_the_choice();
                }
                (done.err(), None)
            }
            BannerAction::StartFresh => {
                // Only from the choice itself: not after Go back, and not for a library already kept.
                let choosing = matches!(banner::shown(&root, unix_ms()), Shown::Choose { .. });
                match (&sync, &store) {
                    (Some(sync), Some(store)) if choosing => {
                        let keep = || banner::keep(&root, &secrets, &hooks).map_err(|e| tracing::warn!(error = %e, "start fresh: keeping the library failed")).is_ok();
                        (None, start_fresh::run(&LiveSteps { sync, store, keep: &keep }).err())
                    }
                    _ => (Some("start fresh is not offered now".to_string()), None),
                }
            }
            BannerAction::GoBack => {
                let done = banner::go_back(&root, unix_ms());
                if done.is_ok() {
                    left_the_choice();
                }
                (done.err(), None)
            }
            BannerAction::Dismiss => {
                banner::dismiss(&root, unix_ms(), &hooks);
                left_the_choice();
                (None, None)
            }
            BannerAction::Restart => (None, None),
        }
    })
    .await;
    let (problem, start_fresh_problem) = problem.unwrap_or_else(|e| (Some(e.to_string()), None));
    if let Some(p) = &problem {
        tracing::warn!(problem = %p, "the restored library banner's action did not work");
    }
    if restarting {
        tracing::info!("restarting to put the earlier library back");
        crate::restart::relaunch(&app);
    }
    Ok(BannerView { start_fresh_problem, ..view(&state, problem.is_some()) })
}

/// Start fresh over this PC's sign-in and library.
struct LiveSteps<'a> {
    sync: &'a Arc<SyncController>,
    store: &'a StoreHandle,
    keep: &'a dyn Fn() -> bool,
}

impl Steps for LiveSteps<'_> {
    fn request_id(&self) -> Option<String> {
        self.sync.start_fresh_request_id()
    }

    fn forget_request_id(&self) {
        self.sync.forget_start_fresh_request();
    }

    fn server(&self, request_id: &str) -> Result<StartedFresh, ServerError> {
        start_fresh::server_call(self.sync, request_id)
    }

    fn prepare_library(&self) -> bool {
        let done = self.store.call_blocking(|s| s.begin_start_fresh_repush().and_then(|()| s.republish_own_rows()).map_err(|e| e.to_string()));
        match done {
            Ok(Ok(queued)) => {
                tracing::info!(queued, "start fresh: the library is queued for the new sync copy");
                true
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "start fresh: the library could not be queued");
                false
            }
            Err(e) => {
                tracing::warn!(error = %e, "start fresh: the library could not be queued");
                false
            }
        }
    }

    fn adopt(&self, database: &StartedFresh) -> bool {
        self.sync
            .adopt_fresh_database(&database.turso_database_url, &database.turso_token)
            .map_err(|e| tracing::warn!(error = %e, "start fresh: could not record the new sync copy"))
            .is_ok()
    }

    fn keep(&self) -> bool {
        (self.keep)()
    }
}
