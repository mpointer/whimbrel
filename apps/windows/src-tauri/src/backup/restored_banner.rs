//! The banner after a restore on a computer that had a library (backups phase 3, task c4b; the Windows port of the Mac's
//! `RestoredLibraryBannerModel`). It reads core's swap marker, so what it says is what the next launch will do:
//!
//! * `Choose`: the restored library is in use and the person has not chosen. Sync is paused. "Keep this library" or
//!   "Go back to what I had"; on day 30 the next launch keeps it.
//! * `RestartToGoBack`: "Go back" was chosen; the next launch puts the old library back.
//! * `Removed`: day 30 passed and the restored library was kept; the old library is gone.
//! * `Failed`: a switch failed and everything was put back.
//!
//! Only a restore over an existing library (`Kind::GoBack`, task c4c) ever shows anything here: a new computer is kept
//! at once (`swap_launch::finish_new_computer`). Nothing on Windows creates that marker until c4c, so these states are
//! reached only by fixtures for now.

use std::path::Path;
use std::sync::Arc;

use backup::swap::{self, Kind, Marker, Phase};
use schemars::JsonSchema;
use serde::Serialize;

use crate::backup::swap_launch;
use crate::db_key::DbKeyStore;
use crate::secrets::SecretStore;

/// What the banner shows. Times are unix milliseconds; the screen formats them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Shown {
    None,
    Choose { until_ms: i64 },
    RestartToGoBack,
    Removed { on_ms: i64 },
    Failed,
}

/// Edits stay on this computer and do not sync: a restored library on a computer that had one, until the person has
/// kept it (or the 30 days are over). The Mac's `RestoreSwapState.syncPaused`.
pub fn sync_paused_for(m: &Marker) -> bool {
    m.kind == Kind::GoBack && matches!(m.phase, Phase::Active | Phase::Moving | Phase::GoingBack)
}

/// Reads the marker. A marker that cannot be read pauses nothing (the library opens as it is, as at launch).
pub fn sync_paused(root: &Path) -> bool {
    matches!(swap::status(root), Ok(Some(m)) if sync_paused_for(&m))
}

pub fn shown(root: &Path, now_ms: i64) -> Shown {
    let Ok(Some(m)) = swap::status(root) else { return Shown::None };
    if m.kind != Kind::GoBack {
        return Shown::None;
    }
    match m.phase {
        Phase::Active => Shown::Choose { until_ms: m.window_ends_ms },
        Phase::GoingBack => Shown::RestartToGoBack,
        Phase::Kept if now_ms >= m.window_ends_ms => Shown::Removed { on_ms: m.window_ends_ms },
        Phase::Failed => Shown::Failed,
        _ => Shown::None,
    }
}

/// The Backups card's indexing line after a restore ("Keyword search works now. Search by meaning is still being
/// built: 40 percent."): whether the library in use is a restored one. A new computer's counts too (the Mac's
/// `applies`), so this is not limited to `GoBack`.
pub fn indexing_applies(root: &Path) -> bool {
    matches!(swap::status(root), Ok(Some(m)) if matches!(m.phase, Phase::Active | Phase::Kept))
}

/// How far the embedding rebuild is, as a percent. `None` when there is nothing left to build (or nothing to build), so
/// the line is never shown for a finished index. Never 100: a rebuild that is not finished reads at most 99.
pub fn indexing_percent(done: i64, total: i64) -> Option<u8> {
    if total <= 0 || done >= total {
        return None;
    }
    Some(((done.max(0) as f64 / total as f64 * 100.0) as i64).clamp(0, 99) as u8)
}

/// What the shell lends the banner's actions.
pub struct Hooks<'a> {
    /// The old computer identity is dropped once the way back is closed (Keep, or the day-30 line read). Task c4c owns
    /// the identity; until then there is none to drop.
    pub forget_old_identity: &'a dyn Fn(),
    /// Sync may start now: wake its loop.
    pub wake_sync: &'a dyn Fn(),
}

/// "Keep this library" was confirmed: sync may start, and the restored library's key becomes `db-key` (the old key is
/// copied aside first). Nothing is deleted.
pub fn keep(root: &Path, secrets: &Arc<dyn SecretStore>, hooks: &Hooks<'_>) -> Result<(), String> {
    swap::keep(root).map_err(|e| e.to_string())?;
    (hooks.forget_old_identity)();
    swap_launch::promote_if_kept(root, &DbKeyStore::new(secrets.clone()));
    (hooks.wake_sync)();
    Ok(())
}

/// "Go back to what I had": the next launch puts the old library back.
pub fn go_back(root: &Path, now_ms: i64) -> Result<(), String> {
    swap::request_go_back(root, now_ms).map(|_| ()).map_err(|e| e.to_string())
}

/// Reads the failure or day-30 line once.
pub fn dismiss(root: &Path, now_ms: i64, hooks: &Hooks<'_>) {
    if matches!(shown(root, now_ms), Shown::Removed { .. }) {
        (hooks.forget_old_identity)();
    }
    if let Err(e) = swap::clear_ready(root) {
        tracing::warn!(error = %e, "the restore record could not be cleared");
    }
}

#[cfg(test)]
#[path = "restored_banner_tests.rs"]
mod tests;
