//! This device's sync identity (plan Decision 4).
//!
//! As on the Mac (`AppState.swift`), the store's `device_id` is the base64 (standard,
//! padded) X25519 public key of the device keypair. The keypair's secret lives in
//! Credential Manager as base64 text under `com.mpointer.kestrel.sync` /
//! `device-secret-key`. It is created on first launch and never regenerated silently:
//! a new keypair is a new device to the sync account and to every peer's timeline.

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;

use crate::secrets::{accounts, SecretError, SecretStore, SYNC_SERVICE};

pub struct DeviceIdentity {
    secret: [u8; 32],
    /// The store's `device_id` and the Worker's `devicePublicKey`.
    pub device_id: String,
}

impl std::fmt::Debug for DeviceIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeviceIdentity").field("device_id", &self.device_id).finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityError {
    Secrets(SecretError),
    /// The stored secret is not 32 bytes of base64. Refused rather than replaced: the
    /// user has to decide to become a new device.
    Malformed,
}

impl std::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            IdentityError::Secrets(e) => write!(f, "{e}"),
            IdentityError::Malformed => write!(
                f,
                "the stored device key ({SYNC_SERVICE} / {}) is malformed; delete it to enroll as a new device",
                accounts::DEVICE_SECRET_KEY
            ),
        }
    }
}

impl std::error::Error for IdentityError {}

impl From<SecretError> for IdentityError {
    fn from(e: SecretError) -> Self {
        IdentityError::Secrets(e)
    }
}

impl DeviceIdentity {
    /// Loads the device keypair, creating and storing one on first launch. The flag is
    /// `true` when a new identity was created.
    pub fn load_or_create(secrets: &dyn SecretStore) -> Result<(Self, bool), IdentityError> {
        if let Some(stored) = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY)? {
            let bytes: [u8; 32] = STANDARD
                .decode(stored.trim())
                .ok()
                .and_then(|b| b.try_into().ok())
                .ok_or(IdentityError::Malformed)?;
            return Ok((Self::from_secret(bytes), false));
        }
        let keypair = sync::DeviceKeypair::generate();
        let secret = keypair.to_secret_bytes();
        secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, &STANDARD.encode(secret))?;
        Ok((Self::from_secret(secret), true))
    }

    pub(crate) fn from_secret(secret: [u8; 32]) -> Self {
        let keypair = sync::DeviceKeypair::from_bytes(secret);
        DeviceIdentity { secret, device_id: STANDARD.encode(keypair.public_key_bytes()) }
    }

    /// The keypair, for wrapping and unwrapping the group key (Task 5).
    pub fn keypair(&self) -> sync::DeviceKeypair {
        sync::DeviceKeypair::from_bytes(self.secret)
    }

    /// A log-safe prefix of the device id.
    pub fn short_id(&self) -> &str {
        &self.device_id[..8]
    }
}

/// Decodes a stored secret; `Malformed` when it is not 32 bytes of base64.
fn decode(stored: &str) -> Result<[u8; 32], IdentityError> {
    STANDARD.decode(stored.trim()).ok().and_then(|b| b.try_into().ok()).ok_or(IdentityError::Malformed)
}

/// A restore over a library this PC already has gives the restored library a new identity (backups phase 3, c4c; the
/// Mac's `rotateDeviceIdentityForRestore`). The current secret is copied to the previous slot first, and only when that
/// slot is empty, so an earlier rotation's copy is never lost; then the new secret replaces it. A crash between the two
/// leaves both slots holding the old secret, which is the old identity still.
pub fn rotate(secrets: &dyn SecretStore) -> Result<DeviceIdentity, IdentityError> {
    if let Some(current) = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY)? {
        decode(&current)?;
        if secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS)?.is_none() {
            secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS, current.trim())?;
        }
    }
    let keypair = sync::DeviceKeypair::generate();
    let secret = keypair.to_secret_bytes();
    secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, &STANDARD.encode(secret))?;
    Ok(DeviceIdentity::from_secret(secret))
}

/// The enrolment certainly did not go through: the previous secret is the identity again, and its slot is emptied.
/// `None` when there is no previous secret (nothing was rotated).
pub fn rollback(secrets: &dyn SecretStore) -> Result<Option<DeviceIdentity>, IdentityError> {
    let Some(previous) = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS)? else { return Ok(None) };
    let secret = decode(&previous)?;
    secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, previous.trim())?;
    secrets.delete(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS)?;
    Ok(Some(DeviceIdentity::from_secret(secret)))
}

/// The device id a library begun again replaced (#1510), while it is still to be handed over.
pub fn replaced_device_id(secrets: &dyn SecretStore) -> Result<Option<String>, IdentityError> {
    let Some(replaced) = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED)? else { return Ok(None) };
    Ok(Some(DeviceIdentity::from_secret(decode(&replaced)?).device_id))
}

/// The device id this PC had before a restore over its library, while its secret is still kept.
pub fn previous_device_id(secrets: &dyn SecretStore) -> Result<Option<String>, IdentityError> {
    let Some(previous) = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS)? else { return Ok(None) };
    Ok(Some(DeviceIdentity::from_secret(decode(&previous)?).device_id))
}

/// The restored library was kept, or its 30 days are over: the old secret is no longer needed.
pub fn forget_previous(secrets: &dyn SecretStore) -> Result<(), IdentityError> {
    Ok(secrets.delete(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_PREVIOUS)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    #[test]
    fn first_launch_creates_and_stores_an_identity() {
        let secrets = MemorySecrets::default();
        let (id, created) = DeviceIdentity::load_or_create(&secrets).unwrap();
        assert!(created);
        assert_eq!(STANDARD.decode(&id.device_id).unwrap().len(), 32);
        assert!(secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap().is_some());
    }

    #[test]
    fn identity_is_stable_across_launches() {
        let secrets = MemorySecrets::default();
        let (first, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        let (second, created) = DeviceIdentity::load_or_create(&secrets).unwrap();
        assert!(!created);
        assert_eq!(first.device_id, second.device_id);
    }

    #[test]
    fn deleting_the_secret_makes_a_new_device() {
        let secrets = MemorySecrets::default();
        let (first, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        secrets.delete(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap();
        let (second, created) = DeviceIdentity::load_or_create(&secrets).unwrap();
        assert!(created);
        assert_ne!(first.device_id, second.device_id);
    }

    #[test]
    fn device_id_is_the_public_key_the_mac_would_compute() {
        // Same derivation as core/ffi's whimbrel_sync_device_public_key: STANDARD base64
        // of DeviceKeypair::from_bytes(secret).public_key_bytes().
        let secret = [7u8; 32];
        let secrets = MemorySecrets::default();
        secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, &STANDARD.encode(secret)).unwrap();
        let (id, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        let expected = STANDARD.encode(sync::DeviceKeypair::from_bytes(secret).public_key_bytes());
        assert_eq!(id.device_id, expected);
        assert_eq!(id.keypair().public_key_bytes(), sync::DeviceKeypair::from_bytes(secret).public_key_bytes());
    }

    #[test]
    fn a_malformed_stored_secret_is_refused_not_replaced() {
        let secrets = MemorySecrets::default();
        secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, "not base64!").unwrap();
        assert_eq!(DeviceIdentity::load_or_create(&secrets).unwrap_err(), IdentityError::Malformed);
        assert_eq!(
            secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap().as_deref(),
            Some("not base64!"),
            "the stored value must be left for the user to decide about"
        );
    }

    #[test]
    fn debug_output_never_contains_the_secret() {
        let secrets = MemorySecrets::default();
        let (id, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        let stored = secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap().unwrap();
        assert!(!format!("{id:?}").contains(&stored));
    }

    #[test]
    fn rotating_gives_a_new_identity_and_keeps_the_old_secret_in_its_own_slot() {
        let secrets = MemorySecrets::default();
        let (old, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        let new = rotate(&secrets).unwrap();
        assert_ne!(old.device_id, new.device_id);
        assert_eq!(DeviceIdentity::load_or_create(&secrets).unwrap().0.device_id, new.device_id, "the next launch is the new identity");
        assert_eq!(previous_device_id(&secrets).unwrap().as_deref(), Some(old.device_id.as_str()));
    }

    #[test]
    fn rotating_again_never_overwrites_the_oldest_copy() {
        let secrets = MemorySecrets::default();
        let (old, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        rotate(&secrets).unwrap();
        let third = rotate(&secrets).unwrap();
        assert_eq!(previous_device_id(&secrets).unwrap().as_deref(), Some(old.device_id.as_str()), "the first identity's secret is still the only copy");
        assert_eq!(DeviceIdentity::load_or_create(&secrets).unwrap().0.device_id, third.device_id);
    }

    #[test]
    fn rolling_back_makes_the_old_identity_this_pcs_again_and_empties_the_slot() {
        let secrets = MemorySecrets::default();
        let (old, _) = DeviceIdentity::load_or_create(&secrets).unwrap();
        rotate(&secrets).unwrap();
        let back = rollback(&secrets).unwrap().expect("something to roll back");
        assert_eq!(back.device_id, old.device_id);
        assert_eq!(DeviceIdentity::load_or_create(&secrets).unwrap().0.device_id, old.device_id);
        assert_eq!(previous_device_id(&secrets).unwrap(), None);
        assert!(rollback(&secrets).unwrap().is_none(), "nothing left to roll back");
    }

    #[test]
    fn forgetting_drops_the_old_secret_and_keeps_the_new_identity() {
        let secrets = MemorySecrets::default();
        DeviceIdentity::load_or_create(&secrets).unwrap();
        let new = rotate(&secrets).unwrap();
        forget_previous(&secrets).unwrap();
        assert_eq!(previous_device_id(&secrets).unwrap(), None);
        assert_eq!(DeviceIdentity::load_or_create(&secrets).unwrap().0.device_id, new.device_id);
        forget_previous(&secrets).unwrap();
    }

    #[test]
    fn a_malformed_current_secret_is_not_rotated_over() {
        let secrets = MemorySecrets::default();
        secrets.set_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY, "not a key").unwrap();
        assert_eq!(rotate(&secrets).unwrap_err(), IdentityError::Malformed);
        assert_eq!(secrets.get_string(SYNC_SERVICE, accounts::DEVICE_SECRET_KEY).unwrap().as_deref(), Some("not a key"), "refused, not replaced");
        assert_eq!(previous_device_id(&secrets).unwrap(), None);
    }
}
