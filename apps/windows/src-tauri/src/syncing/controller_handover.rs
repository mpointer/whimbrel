//! Handing a replaced identity over (#1510, `new_library.rs`): the new key asks to replace the old entry, the old key
//! approves it (which removes the old entry), and the old secret is dropped. Every step can be done again after a stop
//! at any point. Until it has finished, nothing signs in with the new key, so nothing syncs.

use base64::{engine::general_purpose::STANDARD, Engine as _};

use api::sync_ops::enrollment::GoogleAuthResult;

use super::*;

impl SyncController {
    /// `Ok` when nothing stands in the way of signing in with the current key. `asked` is the "Ask to Join Again"
    /// button: a computer removed from sync does not ask to join by itself (#1339).
    pub(super) fn hand_over(&self, worker: &dyn WorkerApi, id_token: &str, asked: bool) -> Result<(), StepError> {
        let local = |message: String| StepError::TokenTransient(message);
        let kept = self.secrets.get_string(crate::secrets::SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED).map_err(|e| local(e.to_string()))?;
        let Some(kept) = kept else { return Ok(()) };
        let secret: [u8; 32] = STANDARD
            .decode(kept.trim())
            .ok()
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| local("the replaced device secret is not readable".into()))?;
        let old = DeviceIdentity::from_secret(secret);
        let new = self.identity();
        // The new key was never saved: nothing was replaced, and this entry is the one in use. Revoke nothing.
        if old.device_id == new.device_id {
            return self.drop_replaced();
        }
        let group_key = keys::load_group_key(&*self.secrets).map_err(|e| local(e.to_string()))?;
        if group_key.is_none() && !self.flag(accounts::SYNC_REMOVED) {
            return self.retire(&old.device_id);
        }
        // The old key signs in first. A new key has no account to the server when the account was deleted from another
        // computer, and would be given a new one. Never "start fresh" or "ask to join" with the old key.
        match worker.authenticate_google(id_token, &old.device_id) {
            Ok(GoogleAuthResult::Approved { .. }) => {}
            // Removed elsewhere or never approved: the new key asks to join as any new computer does.
            Ok(_) => return self.retire(&old.device_id),
            Err(e) if e.user_code().0 == "device_revoked" => {
                // Revoked by this handover's own approval, stopped before the old secret was dropped? Listing answers
                // only to an approved key and enrols nothing.
                return match worker.list_devices(id_token, &new.device_id) {
                    Ok(_) => self.retire(&old.device_id),
                    Err(WorkerError::Http { status: 403, .. }) if asked => self.retire(&old.device_id),
                    // Still removed: the new key is not sent.
                    Err(WorkerError::Http { status: 403, .. }) => Err(StepError::Worker(e)),
                    Err(other) => Err(StepError::Worker(other)),
                };
            }
            Err(e) => return Err(StepError::Worker(e)),
        }
        let Some(group_key) = group_key else { return self.retire(&old.device_id) };
        let unexpected = || StepError::Worker(WorkerError::MalformedResponse);
        let mut devices = worker.list_devices(id_token, &old.device_id).map_err(StepError::Worker)?;
        let entry = devices.iter().find(|d| d.public_key == old.device_id).cloned().ok_or_else(unexpected)?;
        if !devices.iter().any(|d| d.public_key == new.device_id && d.status == "approved") {
            worker.swap_device(id_token, &new.device_id, &entry.id).map_err(StepError::Worker)?;
            if let Some(name) = entry.name.as_deref().filter(|n| !n.is_empty()) {
                if let Err(e) = worker.set_device_name(id_token, &new.device_id, name) {
                    tracing::warn!(error = ?e, "the new sync identity could not take this computer's name");
                }
            }
            devices = worker.list_devices(id_token, &old.device_id).map_err(StepError::Worker)?;
            let asking = devices.iter().find(|d| d.public_key == new.device_id).ok_or_else(unexpected)?;
            let wrapped = keys::wrap_for(&old.keypair(), &new.device_id, &group_key).ok_or_else(|| local("the account key could not be wrapped".into()))?;
            worker.approve_device(id_token, &old.device_id, &asking.id, &wrapped).map_err(StepError::Worker)?;
        }
        if !matches!(worker.authenticate_google(id_token, &new.device_id).map_err(StepError::Worker)?, GoogleAuthResult::Approved { .. }) {
            return Err(unexpected());
        }
        // The approval removes the old entry. If that part failed, remove it now.
        let devices = worker.list_devices(id_token, &new.device_id).map_err(StepError::Worker)?;
        if let Some(left) = devices.iter().find(|d| d.public_key == old.device_id && d.status != "revoked") {
            worker.revoke_device(id_token, &new.device_id, &left.id).map_err(StepError::Worker)?;
        }
        self.retire(&old.device_id)
    }

    /// Records the replaced id, then drops its secret. Never the other way round.
    fn retire(&self, old: &str) -> Result<(), StepError> {
        let recorded = self.record_replaced.lock().unwrap().as_ref().is_some_and(|record| record(old));
        if !recorded {
            return Err(StepError::TokenTransient(tr("Sync is busy. Try again in a moment.", &[])));
        }
        self.drop_replaced()
    }

    fn drop_replaced(&self) -> Result<(), StepError> {
        self.secrets
            .delete(crate::secrets::SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED)
            .map_err(|e| StepError::TokenTransient(e.to_string()))
    }
}

#[cfg(test)]
#[path = "controller_handover_tests.rs"]
mod tests;
