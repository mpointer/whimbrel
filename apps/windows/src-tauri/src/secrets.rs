//! Secrets in Windows Credential Manager (plan Decision 5). The only module that touches
//! it; core never does.
//!
//! Service and account names are the Mac's Keychain strings, so every secret has the
//! same name on both platforms. Values are stored as raw bytes (`keyring`'s
//! `set_secret`), not through its password API, so the full 2,560-byte credential blob
//! is usable — a Google token set with an ID token is about 1.5–2 KB.

use std::collections::HashMap;
use std::sync::Mutex;

/// API keys (Mac: the app bundle id).
pub const APP_SERVICE: &str = "com.mpointer.kestrel";
/// The sync device keypair and group key (Mac: `<bundle id>.sync`).
pub const SYNC_SERVICE: &str = "com.mpointer.kestrel.sync";
/// Google OAuth tokens for sync sign-in (Mac: `<bundle id>.google-oauth`).
pub const GOOGLE_OAUTH_SERVICE: &str = "com.mpointer.kestrel.google-oauth";

pub mod accounts {
    pub const ANTHROPIC_API_KEY: &str = "anthropic-api-key";
    pub const OPENAI_API_KEY: &str = "openai-api-key";
    pub const GOOGLE_API_KEY: &str = "google-api-key";
    pub const OPENROUTER_API_KEY: &str = "openrouter-api-key";
    /// The key of the user's own OpenAI-compatible server, if it wants one. Stays on this PC, like
    /// the server's address.
    pub const CUSTOM_SERVER_API_KEY: &str = "custom-server-api-key";
    /// The Brave Search key the skin maker searches for images with (Mac: `KeychainService.imageSearch`).
    pub const IMAGE_SEARCH_API_KEY: &str = "image-search-api-key";
    /// The TypeSafe key topic sorting uses (Mac: `KeychainService.typesafe`). Stays on this PC.
    pub const TYPESAFE_API_KEY: &str = "typesafe-api-key";
    pub const DEVICE_SECRET_KEY: &str = "device-secret-key";
    /// The identity a library begun again replaced (#1510), until the sync server has removed its entry. Not the
    /// slot a restore uses: that one's id becomes a former id of the library, and this one's must not.
    pub const DEVICE_SECRET_KEY_REPLACED: &str = "device-secret-key-replaced";
    /// The library last opened under the device key (core `library_identity`).
    pub const LIBRARY_RECORD: &str = "library-record";
    /// The identity this PC had before a restore over its library (backups phase 3, c4c; Mac: `device-secret-key-previous`).
    /// Kept until the restored library is kept or its 30 days are over, so rows written under the old id still go out.
    pub const DEVICE_SECRET_KEY_PREVIOUS: &str = "device-secret-key-previous";
    pub const GROUP_KEY: &str = "group-key";
    pub const GOOGLE_SYNC: &str = "google-sync";
    /// The SQLCipher database key, 32 raw bytes (X4; `crate::db_key`). Mac: the same account.
    pub const DB_KEY: &str = "db-key";
    /// The key an encryption migration will use, until it has swapped the file.
    pub const DB_KEY_PENDING: &str = "db-key-pending";
    /// The key of a restored library built beside the live one (backups phase 3, d3/c4). It opens that library while the
    /// restore is on trial and becomes `db-key` only after the restore is kept; `db-key` is never overwritten before.
    pub const DB_KEY_RESTORE: &str = "db-key-restore";
    /// Where a key replaced after a recovery is kept: `db-key-previous`, then `-2` up to `-16`.
    pub const DB_KEY_PREVIOUS: &str = "db-key-previous";
    /// Set (under `SYNC_SERVICE`) just before a sync account delete is sent and cleared once its
    /// outcome is known. While set nothing authenticates: a lost reply may mean the account is
    /// gone, and authenticating would make a new account on the old key (Mac: `deletePending`).
    pub const SYNC_DELETE_PENDING: &str = "account-delete-pending";
    /// Set just before a recovery enrolment (restore on a new computer) is sent and kept until the sync key it returned
    /// is saved. After the enrolment the Worker answers "approved" with no wrapped key and no other approved computer,
    /// which sign-in reads as "first computer, make a key": a crash between the two would make a SECOND key. While this
    /// is set nothing authenticates, so no key is ever made; the person restores again (Mac: `recoveryEnrolPending`).
    pub const SYNC_RECOVERY_ENROL_PENDING: &str = "recovery-enrol-pending";
    /// Set when the enrolment's sync key is saved and kept until the person has chosen (no backups and Continue, a
    /// restored library kept, or Cancel at the picker). Sync does not start on the placeholder library meanwhile: the old
    /// computer's unpushed rows must go up from the restored library first (Mac: `recoveryRestoreHold`).
    pub const SYNC_RECOVERY_HOLD: &str = "recovery-restore-hold";
    /// The sync database URL this library was last ready for (not a secret; kept per computer, outside the library a
    /// restore replaces). A sign-in that gets another URL means another computer did "Start fresh with this library":
    /// this one then re-sends its rows and pulls every peer again (Mac: `lastSyncDatabaseUrl`).
    pub const SYNC_DATABASE_URL: &str = "sync-database-url";
    /// The request id of a "Start fresh" not yet finished, so a retry after a lost reply gets the same database back.
    pub const SYNC_START_FRESH_REQUEST: &str = "sync-start-fresh-request";
    /// The sync server said this PC was removed from sync (#1341); kept so a relaunch knows.
    pub const SYNC_REMOVED: &str = "sync-removed";
}

/// `CRED_MAX_CREDENTIAL_BLOB_SIZE` for a generic credential.
pub const MAX_SECRET_BYTES: usize = 5 * 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretError {
    /// Refused before calling Credential Manager, which would fail opaquely.
    TooLarge { len: usize, max: usize },
    /// Credential Manager (or the platform layer) failed.
    Backend(String),
}

impl std::fmt::Display for SecretError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SecretError::TooLarge { len, max } => write!(f, "secret is {len} bytes; Credential Manager holds at most {max}"),
            SecretError::Backend(msg) => write!(f, "Credential Manager: {msg}"),
        }
    }
}

impl std::error::Error for SecretError {}

/// Where secrets live. The app uses [`CredentialManager`]; tests use [`MemorySecrets`].
pub trait SecretStore: Send + Sync {
    /// `Ok(None)` when nothing is stored under the name.
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError>;
    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), SecretError>;
    /// Deleting a missing secret is not an error.
    fn delete(&self, service: &str, account: &str) -> Result<(), SecretError>;

    /// A UTF-8 secret (API keys, base64 keys). An empty value reads as absent.
    fn get_string(&self, service: &str, account: &str) -> Result<Option<String>, SecretError> {
        match self.get(service, account)? {
            Some(bytes) => {
                let s = String::from_utf8(bytes).map_err(|_| SecretError::Backend(format!("{service}/{account} is not UTF-8")))?;
                Ok(Some(s).filter(|s| !s.is_empty()))
            }
            None => Ok(None),
        }
    }

    fn set_string(&self, service: &str, account: &str, value: &str) -> Result<(), SecretError> {
        self.set(service, account, value.as_bytes())
    }
}

fn check_size(value: &[u8]) -> Result<(), SecretError> {
    if value.len() > MAX_SECRET_BYTES {
        return Err(SecretError::TooLarge { len: value.len(), max: MAX_SECRET_BYTES });
    }
    Ok(())
}

/// Windows Credential Manager (generic credentials, per user, DPAPI-protected).
pub struct CredentialManager;

impl CredentialManager {
    fn entry(service: &str, account: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(service, account).map_err(|e| SecretError::Backend(e.to_string()))
    }
}

/// A Credential Manager read: only `NoEntry` is "nothing stored". Every other keyring error
/// (platform failure, no storage access, ambiguous, bad encoding, invalid, too long) is a
/// failure, never absent; the database key's recovery-versus-fresh-install decision rests on it.
pub fn credential_read(result: Result<Vec<u8>, keyring::Error>) -> Result<Option<Vec<u8>>, SecretError> {
    match result {
        Ok(bytes) => Ok(Some(bytes)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(e) => Err(SecretError::Backend(e.to_string())),
    }
}

impl SecretStore for CredentialManager {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        credential_read(Self::entry(service, account)?.get_secret())
    }

    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), SecretError> {
        check_size(value)?;
        Self::entry(service, account)?.set_secret(value).map_err(|e| SecretError::Backend(e.to_string()))
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
        match Self::entry(service, account)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(SecretError::Backend(e.to_string())),
        }
    }
}

/// In-memory secrets for tests. Unlike `keyring`'s mock backend, values persist across
/// lookups, which the identity and settings tests depend on.
#[derive(Default)]
pub struct MemorySecrets(Mutex<HashMap<(String, String), Vec<u8>>>);

impl SecretStore for MemorySecrets {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        Ok(self.0.lock().unwrap().get(&(service.to_string(), account.to_string())).cloned())
    }

    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), SecretError> {
        check_size(value)?;
        self.0.lock().unwrap().insert((service.to_string(), account.to_string()), value.to_vec());
        Ok(())
    }

    fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
        self.0.lock().unwrap().remove(&(service.to_string(), account.to_string()));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_no_entry_reads_as_absent() {
        assert_eq!(credential_read(Err(keyring::Error::NoEntry)).unwrap(), None);
        assert_eq!(credential_read(Ok(vec![1, 2])).unwrap(), Some(vec![1, 2]));
        let failures: Vec<keyring::Error> = vec![
            keyring::Error::PlatformFailure("denied".into()),
            keyring::Error::NoStorageAccess("locked".into()),
            keyring::Error::Ambiguous(Vec::new()),
            keyring::Error::BadEncoding(vec![0xff]),
            keyring::Error::Invalid("service".into(), "bad".into()),
            keyring::Error::TooLong("secret".into(), 2560),
        ];
        for e in failures {
            let shown = format!("{e:?}");
            assert!(credential_read(Err(e)).is_err(), "{shown} must not read as absent");
        }
    }

    use super::*;

    #[test]
    fn memory_secrets_round_trip_and_delete() {
        let s = MemorySecrets::default();
        assert_eq!(s.get_string(APP_SERVICE, accounts::ANTHROPIC_API_KEY).unwrap(), None);
        s.set_string(APP_SERVICE, accounts::ANTHROPIC_API_KEY, "sk-test").unwrap();
        assert_eq!(s.get_string(APP_SERVICE, accounts::ANTHROPIC_API_KEY).unwrap().as_deref(), Some("sk-test"));
        s.delete(APP_SERVICE, accounts::ANTHROPIC_API_KEY).unwrap();
        s.delete(APP_SERVICE, accounts::ANTHROPIC_API_KEY).unwrap();
        assert_eq!(s.get(APP_SERVICE, accounts::ANTHROPIC_API_KEY).unwrap(), None);
    }

    #[test]
    fn empty_string_reads_as_absent() {
        let s = MemorySecrets::default();
        s.set_string(APP_SERVICE, accounts::OPENAI_API_KEY, "").unwrap();
        assert_eq!(s.get_string(APP_SERVICE, accounts::OPENAI_API_KEY).unwrap(), None);
    }

    #[test]
    fn oversized_secrets_are_refused_before_the_backend() {
        let s = MemorySecrets::default();
        assert!(s.set(SYNC_SERVICE, "x", &vec![0u8; MAX_SECRET_BYTES]).is_ok());
        assert_eq!(
            s.set(SYNC_SERVICE, "x", &vec![0u8; MAX_SECRET_BYTES + 1]),
            Err(SecretError::TooLarge { len: MAX_SECRET_BYTES + 1, max: MAX_SECRET_BYTES })
        );
    }

    /// Real Credential Manager, under a throwaway service name it deletes afterwards.
    /// `cargo test --release --lib -- --ignored credential_manager` (plan Task 2's
    /// blob-size check). Asserts the full 2,560 bytes round-trip, i.e. raw bytes and not
    /// UTF-16, and that a realistic Google token set fits.
    #[test]
    #[ignore = "writes to the real Windows Credential Manager"]
    fn credential_manager_holds_a_full_blob_and_a_google_token_set() {
        let service = "com.mpointer.kestrel.test";
        let cm = CredentialManager;
        let full: Vec<u8> = (0..MAX_SECRET_BYTES).map(|i| (i % 251) as u8).collect();
        cm.set(service, "full-blob", &full).unwrap();
        assert_eq!(cm.get(service, "full-blob").unwrap(), Some(full));
        cm.delete(service, "full-blob").unwrap();
        assert_eq!(cm.get(service, "full-blob").unwrap(), None);

        // Shaped like api::oauth::StoredTokens for Google sign-in: a ~1,150-char RS256 ID
        // token JWT, a ~220-char access token, a ~100-char refresh token.
        let tokens = serde_json::json!({
            "access_token": "a".repeat(220),
            "refresh_token": "1//".to_string() + &"r".repeat(100),
            "id_token": "e".repeat(1150),
            "expires_at_unix_ms": 1_757_520_000_000i64,
            "granted_scope": "openid https://www.googleapis.com/auth/userinfo.email",
        })
        .to_string();
        println!("google token set: {} bytes of {MAX_SECRET_BYTES}", tokens.len());
        cm.set_string(service, "google-sync", &tokens).unwrap();
        assert_eq!(cm.get_string(service, "google-sync").unwrap().as_deref(), Some(tokens.as_str()));
        cm.delete(service, "google-sync").unwrap();
    }
}
