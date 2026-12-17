//! Settings → Sync (plan Task 5). Every network action runs in `spawn_blocking`: off
//! the async runtime (the Worker client is blocking `ureq`) and off the store actor
//! (ADR 0001).

use std::sync::Arc;

use tauri::State;

use crate::error::CommandError;
use crate::state::AppState;
use crate::syncing::billing::WhimbrelAiView;
use crate::syncing::controller::{DeviceView, RunnerRegistration, SyncController, SyncState, SyncView};
use crate::l10n::tr;

fn controller(state: &AppState) -> Result<Arc<SyncController>, CommandError> {
    state
        .sync
        .clone()
        .ok_or_else(|| CommandError::not_configured(tr("Sync isn't available because this PC's device identity didn't load (see About).", &[])))
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, CommandError> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| CommandError::network(e.to_string()))?
        .map_err(CommandError::network)
}

#[tauri::command]
pub fn sync_status(state: State<'_, AppState>) -> SyncView {
    match &state.sync {
        Some(c) => c.view(),
        None => SyncView {
            state: SyncState::NotConfigured,
            removed: false,
            join_error: None,
            message: Some(tr("Sync isn't available because this PC's device identity didn't load (see About).", &[])),
            device_id: String::new(),
            content_last_synced_ms: None,
            content_error: None,
            kind_backfill_percent: None,
            settings_last_synced_ms: None,
            settings_error: None,
            device_limit: false,
            plan: None,
            plan_unknown: false,
        },
    }
}

/// Reads the plan again (Settings → Sync & Devices opening, or the window regaining focus).
#[tauri::command]
pub async fn sync_refresh_plan(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    let reading = c.clone();
    let _ = tokio::task::spawn_blocking(move || reading.refresh_plan()).await;
    Ok(c.view())
}

/// Upgrade to Cloud: opens Stripe Checkout (`month` or `year`) in the browser.
#[tauri::command]
pub async fn sync_upgrade(state: State<'_, AppState>, interval: String) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    let opening = c.clone();
    blocking(move || opening.upgrade(&interval)).await?;
    Ok(c.view())
}

/// Manage subscription: opens Stripe's customer portal in the browser.
#[tauri::command]
pub async fn sync_manage_subscription(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    let opening = c.clone();
    blocking(move || opening.manage_subscription()).await?;
    Ok(c.view())
}

/// Settings → AI's Whimbrel AI card: signed in or not, and the last credit read.
#[tauri::command]
pub fn whimbrel_ai_status(state: State<'_, AppState>) -> WhimbrelAiView {
    match &state.sync {
        Some(c) => c.whimbrel_ai_view(),
        None => WhimbrelAiView::new(false, None, None),
    }
}

/// Reads the credit again and freshens the credentials (Settings → AI opening, or the window
/// regaining focus). A failed read keeps the last balance.
#[tauri::command]
pub async fn whimbrel_ai_refresh(state: State<'_, AppState>) -> Result<WhimbrelAiView, CommandError> {
    let c = controller(&state)?;
    let reading = c.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Err(e) = reading.refresh_whimbrel_credentials(crate::whimbrel_ai::BACKGROUND_MIN_VALIDITY) {
            tracing::warn!(error = %e, "could not refresh the Whimbrel AI credentials");
        }
        reading.refresh_ai_balance()
    })
    .await;
    Ok(c.whimbrel_ai_view())
}

/// Where each of the question's inputs is read (`plus_prompt::Sources`), with `note` borrowed from core.
fn plus_prompt_sources<'a>(state: &AppState, routing: &crate::settings::RoutingSettings, note: Option<&'a str>) -> crate::plus_prompt::Sources<'a> {
    crate::plus_prompt::Sources {
        plan_plus: state.sync.as_ref().and_then(|c| c.plan_is_plus()),
        signed_in: state.sync.as_ref().is_some_and(|c| c.whimbrel_ai_view().signed_in),
        token_cached: crate::whimbrel_ai::cached().is_some(),
        prefers_whimbrel: routing.preferred_provider == crate::settings::Provider::Whimbrel,
        local_only: routing.local_only,
        answered: crate::plus_prompt::AnsweredFlag::under(&state.paths.root).is_set(),
        recording: state.meetings.as_ref().is_some_and(|m| m.is_starting_or_recording()),
        data_note: note,
    }
}

/// Core's Whimbrel AI data note (`whimbrel_ai_passthrough`), the one source the question shows.
fn whimbrel_data_note() -> Option<&'static str> {
    api::providers::info("whimbrel").and_then(|p| p.data_terms.as_ref()).map(|t| t.text)
}

/// Whether to ask a Plus account "Use Whimbrel AI?" now (`plus_prompt::check`): show, wait, not
/// Plus, or done. A Plus account already on Whimbrel AI is recorded as answered instead.
#[tauri::command]
pub fn plus_ai_prompt(state: State<'_, AppState>) -> crate::plus_prompt::PlusAiPromptView {
    let routing = state.settings.lock().unwrap().routing();
    let sources = plus_prompt_sources(&state, &routing, whimbrel_data_note());
    crate::plus_prompt::check(&sources, &crate::plus_prompt::AnsweredFlag::under(&state.paths.root))
}

/// The window displayed "Use Whimbrel AI?": from now until it is answered, closing the window is Not now.
#[tauri::command]
pub fn plus_ai_prompt_displayed() {
    crate::plus_prompt::displayed();
}

/// The answer to "Use Whimbrel AI?". Use Whimbrel AI prefers it, saved as Settings → AI saves it and
/// read and written under one settings lock; Keep my current setup changes nothing; both are
/// remembered on this PC. Not now records nothing. Use and Keep check the conditions again first:
/// `false` means the question no longer applied and nothing was written.
#[tauri::command]
pub fn plus_ai_prompt_answer(state: State<'_, AppState>, answer: crate::plus_prompt::PlusAiPromptAnswer) -> Result<bool, CommandError> {
    let routing = state.settings.lock().unwrap().routing();
    let sources = plus_prompt_sources(&state, &routing, whimbrel_data_note());
    let flag = crate::plus_prompt::AnsweredFlag::under(&state.paths.root);
    let applied = crate::plus_prompt::answer(answer, &sources, &flag, || {
        crate::commands::edit_routing(&state, |r| r.preferred_provider = crate::settings::Provider::Whimbrel)
    })?;
    tracing::info!(?answer, applied, "Plus: Use Whimbrel AI answered");
    Ok(applied)
}

/// Add $10 or Add $25 (`pack` "10" or "25"): opens Stripe Checkout in the browser.
#[tauri::command]
pub async fn whimbrel_ai_buy(state: State<'_, AppState>, pack: String) -> Result<WhimbrelAiView, CommandError> {
    let c = controller(&state)?;
    let opening = c.clone();
    blocking(move || opening.buy_ai_credit(&pack)).await?;
    Ok(c.whimbrel_ai_view())
}

#[tauri::command]
pub async fn sync_sign_in(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    let signing_in = c.clone();
    blocking(move || signing_in.sign_in()).await?;
    Ok(c.view())
}

#[tauri::command]
pub async fn sync_request_join_again(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    let asking = c.clone();
    blocking(move || asking.request_join_again()).await?;
    Ok(c.view())
}

#[tauri::command]
pub fn sync_cancel_sign_in(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    c.cancel_sign_in();
    Ok(c.view())
}

#[tauri::command]
pub fn sync_check_again(state: State<'_, AppState>) -> Result<SyncView, CommandError> {
    let c = controller(&state)?;
    c.check_again();
    Ok(c.view())
}

#[tauri::command]
pub async fn sync_devices(state: State<'_, AppState>) -> Result<Vec<DeviceView>, CommandError> {
    let c = controller(&state)?;
    blocking(move || c.refresh_devices()).await
}

#[tauri::command]
pub async fn sync_set_device_name(state: State<'_, AppState>, name: String) -> Result<Vec<DeviceView>, CommandError> {
    let c = controller(&state)?;
    blocking(move || c.set_device_name(&name)).await
}

#[tauri::command]
pub async fn sync_approve_device(state: State<'_, AppState>, id: String) -> Result<Vec<DeviceView>, CommandError> {
    let c = controller(&state)?;
    blocking(move || c.approve(&id)).await
}

#[tauri::command]
pub async fn sync_revoke_device(state: State<'_, AppState>, id: String) -> Result<Vec<DeviceView>, CommandError> {
    let c = controller(&state)?;
    blocking(move || c.revoke(&id)).await
}

/// "Add Whimbrel Cloud": registers the cloud runner from the public key its setup printed. The outcome,
/// including the values for the runner's host on success, goes to the UI only; nothing here logs it.
#[tauri::command]
pub async fn sync_register_runner(state: State<'_, AppState>, public_key: String) -> Result<RunnerRegistration, CommandError> {
    let c = controller(&state)?;
    tokio::task::spawn_blocking(move || c.register_runner(&public_key)).await.map_err(|e| CommandError::network(e.to_string()))
}
