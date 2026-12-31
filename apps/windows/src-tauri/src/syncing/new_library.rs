//! A library begun again (Delete everything, a data folder removed by hand) under a kept device key counts its row
//! numbers and ids from the start, while the sync server and the other computers still hold the old ones (#1510). Such a
//! library gets a new device identity. Core decides (`api::sync_ops::library_identity`); this is the Credential Manager
//! half. The old entry is handed over at the next sign-in (`controller_handover.rs`), and nothing syncs until it is.
//!
//! [`at_launch`] runs once, after the database opens and before anything is stamped with a device id. No network.

use std::path::Path;
use std::sync::{Arc, Mutex};

use api::sync_ops::library_identity::{check_library, LibraryIdentity, LibraryRecord};
use backup::swap::{self, Kind, Phase};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use memory::client_forget::REPLACED_DEVICE_IDS_KEY;

use crate::backup::restore_identity::{with_former, Kv};
use crate::identity::DeviceIdentity;
use crate::secrets::{accounts, SecretError, SecretStore, SYNC_SERVICE};
use crate::settings::SettingsFile;
use crate::store_actor::StoreHandle;

/// Whether a credential is there. A failed read is an error, never "no".
fn present(secrets: &dyn SecretStore, account: &str) -> Result<bool, SecretError> {
    Ok(secrets.get_string(SYNC_SERVICE, account)?.is_some())
}

/// A replaced identity is still to be handed over. A slot that cannot be read counts as one.
pub fn handover_owed(secrets: &dyn SecretStore) -> bool {
    !matches!(present(secrets, accounts::DEVICE_SECRET_KEY_REPLACED), Ok(false))
}

/// The library last opened under `device_id` is `library`.
pub fn write_record(secrets: &dyn SecretStore, device_id: &str, library: &str) -> Result<(), String> {
    let record = LibraryRecord { device_id: device_id.to_string(), library: library.to_string() };
    let json = serde_json::to_string(&record).map_err(|e| e.to_string())?;
    secrets.set_string(SYNC_SERVICE, accounts::LIBRARY_RECORD, &json).map_err(|e| e.to_string())
}

/// Puts a replaced id on record in the library and reads it back. The next desktop round marks it removed on the relay.
pub fn record_replaced(kv: &dyn Kv, id: &str) -> Result<(), String> {
    let current = kv.get(REPLACED_DEVICE_IDS_KEY)?;
    let next = with_former(current.as_deref(), id)?;
    if current.as_deref() != Some(next.as_str()) {
        kv.set(REPLACED_DEVICE_IDS_KEY, &next)?;
        if kv.get(REPLACED_DEVICE_IDS_KEY)?.as_deref() != Some(next.as_str()) {
            return Err("the replaced device id did not stay on record".into());
        }
    }
    Ok(())
}

/// A restore over a library that has been switched to (or put back, or undone) has nothing left for the enrolment's hold
/// to protect: the swap marker pauses sync by itself. The hold is saved, and left set it would keep a library begun
/// again from ever being seen.
fn release_hold_of_switched_restore(root: &Path, secrets: &dyn SecretStore) {
    if matches!(swap::status(root), Ok(Some(m)) if m.kind == Kind::GoBack && m.phase != Phase::Ready) {
        if let Err(e) = secrets.delete(SYNC_SERVICE, accounts::SYNC_RECOVERY_HOLD) {
            tracing::warn!(error = %e, "could not clear the hold of a switched restore");
        }
    }
}

/// A restore is under way or not yet chosen about, so the open library may be a placeholder or be swapped back.
/// Anything that cannot be read counts as unsettled.
fn restore_unsettled(root: &Path, secrets: &dyn SecretStore) -> bool {
    let flagged = |account| present(secrets, account).unwrap_or(true);
    flagged(accounts::SYNC_RECOVERY_HOLD)
        || flagged(accounts::SYNC_RECOVERY_ENROL_PENDING)
        || match swap::status(root) {
            Ok(None) => false,
            Ok(Some(m)) => matches!(m.phase, Phase::Ready | Phase::Moving | Phase::GoingBack) || (m.kind == Kind::GoBack && m.phase == Phase::Active),
            Err(_) => true,
        }
}

/// Each step leaves a state the next launch reads right: the old secret is aside before the new one is current, and a
/// record that was not written names a key that is no longer current, so nothing is replaced twice.
fn replace(secrets: &dyn SecretStore, settings: &Mutex<SettingsFile>, old: &str, library: &str) -> Result<(), String> {
    let read = |account| secrets.get_string(SYNC_SERVICE, account).map_err(|e: SecretError| e.to_string());
    let current = read(accounts::DEVICE_SECRET_KEY)?.ok_or("there is no device secret to replace")?;
    // A removed computer keeps the old key even with no group key: it is what says the new one may not ask (#1339).
    if read(accounts::GROUP_KEY)?.is_none() && read(accounts::SYNC_REMOVED)?.is_none() {
        // Sync was never set up here, or the account is gone: there is nothing to hand over.
        secrets.delete(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED).map_err(|e| e.to_string())?;
    } else if read(accounts::DEVICE_SECRET_KEY_REPLACED)?.is_none() {
        // One already aside is the identity the account last approved: it stays.
        secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED, current.trim()).map_err(|e| e.to_string())?;
    }
    let secret = sync::DeviceKeypair::generate().to_secret_bytes();
    secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, &STANDARD.encode(secret)).map_err(|e| e.to_string())?;
    let new = DeviceIdentity::from_secret(secret).device_id;
    tracing::info!("the library was begun again; this computer has a new sync identity");
    // The routines computer is named by device id. (The Away computer is only ever a Mac.)
    {
        let mut file = settings.lock().unwrap_or_else(|p| p.into_inner());
        if file.primary_device_id() == old {
            crate::syncing::settings::edit(&mut file, |f| f.set_primary_device_id(&new));
            // Saved before the record is written: no later launch moves it again.
            file.save().map_err(|e| e.to_string())?;
        }
    }
    write_record(secrets, &new, library)
}

/// Once per launch. A library begun again under this computer's key gets a new key; the old one is kept aside for the
/// handover. A failure leaves everything as it was and the next launch looks again.
pub fn at_launch(root: &Path, secrets: &Arc<dyn SecretStore>, settings: &Mutex<SettingsFile>, store: &StoreHandle) {
    release_hold_of_switched_restore(root, &**secrets);
    if let Err(e) = check(root, &**secrets, settings, store) {
        tracing::warn!(error = %e, "checking the library's sync identity failed");
    }
}

fn check(root: &Path, secrets: &dyn SecretStore, settings: &Mutex<SettingsFile>, store: &StoreHandle) -> Result<(), String> {
    let (identity, _) = DeviceIdentity::load_or_create(secrets).map_err(|e| e.to_string())?;
    // A record that cannot be read is not the same as none: nothing is decided.
    let recorded = secrets.get_string(SYNC_SERVICE, accounts::LIBRARY_RECORD).map_err(|e| e.to_string())?;
    let unsettled = restore_unsettled(root, secrets);
    let id = identity.device_id.clone();
    let found = store
        .call_blocking(move |s| check_library(s, recorded.as_deref(), &id, unsettled).map_err(|e| e.to_string()))
        .map_err(|e| e.to_string())??;
    match found.decision {
        LibraryIdentity::Unchanged => Ok(()),
        LibraryIdentity::Record => write_record(secrets, &identity.device_id, &found.library),
        LibraryIdentity::Replace => replace(secrets, settings, &identity.device_id, &found.library),
    }
}

#[cfg(test)]
#[path = "new_library_tests.rs"]
mod tests;
