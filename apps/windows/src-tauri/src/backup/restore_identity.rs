//! What becomes of this PC's old device identity after a restore over its library (backups phase 3, task c4c; the Mac's
//! `finishGoBack`).
//!
//! The recovery enrolment signs out every earlier identity, so the restore over a library gives this PC a new one and keeps
//! the old secret in `device-secret-key-previous`. Rows the old library wrote under the old id and had not pushed yet are
//! pushed only if that id is listed in `backup:former_device_ids` (core's push scan reads the list). So before sync can
//! start, the old id is recorded and read back, the hold is lifted, and only then is the old secret dropped: a crash at any
//! point re-runs safely, and the secret is never dropped while the id is not on record.
//!
//! The old secret is kept (and content sync stays paused by the swap marker) while the restored library is the one in use inside its 30 days, because
//! going back puts the old library, which writes under the old id, back in place.

use std::path::Path;
use std::sync::Arc;

use backup::swap::{self, Kind, Phase};

use crate::identity;
use crate::secrets::{accounts, SecretStore, SYNC_SERVICE};
use crate::store_actor::StoreHandle;

/// The library's list of the ids this computer used to have.
pub const FORMER_IDS_KEY: &str = "backup:former_device_ids";

/// The library's `kv_meta`, as far as this module needs it.
pub trait Kv {
    fn get(&self, key: &str) -> Result<Option<String>, String>;
    fn set(&self, key: &str, value: &str) -> Result<(), String>;
}

impl Kv for StoreHandle {
    fn get(&self, key: &str) -> Result<Option<String>, String> {
        let key = key.to_string();
        self.call_blocking(move |s| s.get_meta(&key).map_err(|e| e.to_string())).map_err(|e| e.to_string())?
    }

    fn set(&self, key: &str, value: &str) -> Result<(), String> {
        let (key, value) = (key.to_string(), value.to_string());
        self.call_blocking(move |s| s.set_meta(&key, &value).map_err(|e| e.to_string())).map_err(|e| e.to_string())?
    }
}

/// The list with `id` on it once. A list that cannot be read is an error, never replaced: it holds ids that matter.
pub fn with_former(existing: Option<&str>, id: &str) -> Result<String, String> {
    let mut ids: Vec<String> = match existing {
        None => Vec::new(),
        Some(raw) => serde_json::from_str(raw).map_err(|e| format!("the former device ids could not be read: {e}"))?,
    };
    if !ids.iter().any(|i| i == id) {
        ids.push(id.to_string());
    }
    serde_json::to_string(&ids).map_err(|e| e.to_string())
}

/// Records the old identity's id, lifts the hold with `release`, then drops the old secret. Ok(false) when there was no
/// old identity. Any error leaves the old secret where it is and the hold set, so nothing is lost and the next try repeats.
pub fn settle(secrets: &dyn SecretStore, kv: &dyn Kv, release: &dyn Fn()) -> Result<bool, String> {
    let Some(previous) = identity::previous_device_id(secrets).map_err(|e| e.to_string())? else { return Ok(false) };
    let current = kv.get(FORMER_IDS_KEY)?;
    let next = with_former(current.as_deref(), &previous)?;
    if current.as_deref() != Some(next.as_str()) {
        kv.set(FORMER_IDS_KEY, &next)?;
        if kv.get(FORMER_IDS_KEY)?.as_deref() != Some(next.as_str()) {
            return Err("the former device id did not stay on record".into());
        }
    }
    release();
    identity::forget_previous(secrets).map_err(|e| e.to_string())?;
    Ok(true)
}

/// What the launch did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Launch {
    /// No old identity is kept.
    Nothing,
    /// The restored library is still being chosen about (or an enrolment's answer is unknown): nothing was touched.
    Waits,
    /// The old id was recorded, the hold lifted and the old secret dropped.
    Settled,
    /// The restored library was kept: the old secret was dropped and the hold lifted.
    Forgot,
}

fn clear_hold(secrets: &dyn SecretStore) {
    if let Err(e) = secrets.delete(SYNC_SERVICE, accounts::SYNC_RECOVERY_HOLD) {
        tracing::warn!(error = %e, "could not clear the restore hold");
    }
}

/// Run once at launch, after the swap has been resumed and the library opened, BEFORE sync starts (the push scan must
/// know the old id before the first round). Clears the hold flag directly: no controller exists yet, and the controller's
/// first sign-in then runs as for any signed-in computer.
pub fn at_launch(root: &Path, secrets: &Arc<dyn SecretStore>, kv: Option<&dyn Kv>) -> Launch {
    match identity::previous_device_id(&**secrets) {
        Ok(Some(_)) => {}
        Ok(None) => return Launch::Nothing,
        Err(e) => {
            tracing::warn!(error = %e, "the earlier device identity could not be read");
            return Launch::Waits;
        }
    }
    // An enrolment whose answer was never known: which identity the server holds is not known either.
    if matches!(secrets.get_string(SYNC_SERVICE, accounts::SYNC_RECOVERY_ENROL_PENDING), Ok(Some(_))) {
        return Launch::Waits;
    }
    let marker = match swap::status(root) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(error = %e, "the restore record could not be read");
            return Launch::Waits;
        }
    };
    match marker {
        Some(m) if m.kind == Kind::NewComputer => Launch::Nothing,
        // The restored library is in use (or about to be) inside its window: going back needs the old identity.
        Some(m) if matches!(m.phase, Phase::Ready | Phase::Moving | Phase::Active | Phase::GoingBack) => Launch::Waits,
        Some(m) if m.phase == Phase::Kept => {
            clear_hold(&**secrets);
            match identity::forget_previous(&**secrets) {
                Ok(()) => Launch::Forgot,
                Err(e) => {
                    tracing::warn!(error = %e, "the earlier device identity could not be dropped; tried again at the next launch");
                    Launch::Waits
                }
            }
        }
        // Went back, a failed switch, or no restore at all (cancelled, no backups, stopped): the library in use is the old
        // one, which wrote under the old id.
        _ => {
            let Some(kv) = kv else { return Launch::Waits };
            match settle(&**secrets, kv, &|| clear_hold(&**secrets)) {
                Ok(true) => Launch::Settled,
                Ok(false) => Launch::Nothing,
                Err(e) => {
                    tracing::warn!(error = %e, "the earlier device id could not be put on record; tried again at the next launch");
                    Launch::Waits
                }
            }
        }
    }
}

/// A library restored over this computer's own and then kept: core puts the old id on its list, so edits to older meetings
/// still reach the other computers. Not for a new computer: the old one can sign in again with the same id, and the
/// server ignores a row number it already has. Run before sync starts; safe to run again.
pub fn list_kept(root: &Path, store: &StoreHandle) {
    if !matches!(swap::status(root), Ok(Some(m)) if m.kind == Kind::GoBack && m.phase == Phase::Kept) {
        return;
    }
    match store.call_blocking(|s| s.list_kept_former_device().map_err(|e| e.to_string())) {
        Ok(Ok(true)) => tracing::info!("the kept library's earlier device id is on record"),
        Ok(Ok(false)) => {}
        Ok(Err(e)) => tracing::warn!(error = %e, "the kept library's earlier device id could not be put on record; tried again at the next launch"),
        Err(e) => tracing::warn!(error = %e, "the kept library's earlier device id could not be put on record; tried again at the next launch"),
    }
}

#[cfg(test)]
#[path = "restore_identity_tests.rs"]
mod tests;
