//! The real [`Env`] for the backup scheduler: this PC's clock, power, disk and Credential Manager, the sync
//! sign-in for tokens, and the library's `kv` through a store lane. The rules and the bookkeeping are in
//! `scheduler.rs`; the backup itself is `backup::hosted::run_backup`, which opens its own connection to the
//! library on the scheduler's run thread, never on a store lane.
//!
//! A token is asked for on every request ([`SyncAuth`]), with ten minutes to spare, because a long first upload
//! can outlive the ID token it began with. Nothing here logs a token, a key or a session.

use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backup::hosted::{run_backup, HostedRequest, RunOutcome};
use backup::http::{Auth, AuthSource, BackupClient, Kind, ServerError, Status};
use backup::keys::BackupKeys;
use backup::{BackupError, Hooks, Progress};

use super::scheduler::{Env, Failure, RunRequest};
use crate::paths::Paths;
use crate::secrets::SecretStore;
use crate::store_actor::StoreHandle;
use crate::syncing::controller::SyncController;
use crate::syncing::keys;

/// Only `backup:` keys are read or written here, so the scheduler cannot touch the library's other settings.
const KV_PREFIX: &str = "backup:";
/// How long an ID token must still be good for when a request starts.
const TOKEN_MIN_VALIDITY: Duration = Duration::from_secs(10 * 60);

/// The sync sign-in as the backup client's source of tokens: a fresh one for every request.
pub(super) struct SyncAuth(pub(super) Arc<SyncController>);

impl AuthSource for SyncAuth {
    fn auth(&self) -> Result<Auth, ServerError> {
        let c = self.0.backup_credentials(TOKEN_MIN_VALIDITY).map_err(|_| ServerError::Unauthorized)?;
        Ok(Auth { id_token: c.id_token, device_public_key: c.device_public_key })
    }
}

/// The stable code a failure carries to the card, and the text that went with it. The mapping is the one the
/// Mac's C ABI uses (`core/ffi` `backup_ffi::error_json`), so both apps show the same words for the same code.
pub fn failure_of(e: &BackupError) -> Failure {
    let code = match e {
        BackupError::WrongPassphrase => "wrong_passphrase",
        BackupError::NewerThanThisApp { .. } => "newer_than_this_app",
        BackupError::Tampered(_) | BackupError::RestoredLibraryInvalid(_) => "damaged",
        BackupError::Format(_) | BackupError::MissingChunk(_) => "incomplete",
        BackupError::SourceCorrupt(_) => "source_corrupt",
        BackupError::Incompatible(_) | BackupError::TooLarge(_) => "incompatible",
        BackupError::Io(_) | BackupError::Db(_) => "io",
        BackupError::Cancelled => "cancelled",
        BackupError::Invalid(_) => "invalid",
        BackupError::Server(e) => e.user_code(),
    };
    let mut failure = Failure::new(code, &e.to_string());
    if let BackupError::Server(ServerError::RecoveryPaused { retry_after_s }) = e {
        failure.retry_after_s = *retry_after_s;
    }
    failure
}

fn server_failure(e: ServerError) -> Failure {
    failure_of(&BackupError::Server(e))
}

pub struct LiveEnv {
    sync: Arc<SyncController>,
    secrets: Arc<dyn SecretStore>,
    /// A store lane for the `kv` reads and writes (the I/O lane), never the lane a screen reads through.
    store: StoreHandle,
    paths: Paths,
}

impl LiveEnv {
    pub fn new(sync: Arc<SyncController>, secrets: Arc<dyn SecretStore>, store: StoreHandle, paths: Paths) -> Self {
        LiveEnv { sync, secrets, store, paths }
    }

    fn client(&self) -> Result<BackupClient, Failure> {
        let base_url = self.sync.backup_base_url().map_err(|_| server_failure(ServerError::Unauthorized))?;
        Ok(BackupClient::new(&base_url, Box::new(SyncAuth(self.sync.clone()))))
    }

    /// Where a snapshot is staged while it is built: under this PC's data folder, next to the library.
    fn scratch_dir(&self) -> std::path::PathBuf {
        self.paths.root.join("backup-scratch")
    }
}

impl Env for LiveEnv {
    fn now_ms(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }

    fn day_key(&self, ms: i64) -> String {
        use chrono::TimeZone;
        chrono::Local
            .timestamp_millis_opt(ms)
            .single()
            .map(|d| d.format("%Y-%m-%d").to_string())
            .unwrap_or_else(|| ms.div_euclid(86_400_000).to_string())
    }

    fn kv_get(&self, k: &str) -> Option<String> {
        if !k.starts_with(KV_PREFIX) {
            return None;
        }
        let k = k.to_string();
        self.store.call_blocking(move |s| s.get_meta(&k)).ok()?.ok().flatten()
    }

    fn kv_set(&self, k: &str, v: Option<&str>) {
        if !k.starts_with(KV_PREFIX) {
            return;
        }
        let (key, value) = (k.to_string(), v.map(str::to_string));
        let wrote = self.store.call_blocking(move |s| match value {
            Some(v) => s.set_meta(&key, &v),
            None => s.delete_meta(&key),
        });
        if !matches!(wrote, Ok(Ok(()))) {
            tracing::warn!(key = k, "could not keep a backup setting");
        }
    }

    fn signed_in(&self) -> bool {
        // A restore waiting for the person's choice holds sync (no credentials are ready), but the account is signed in:
        // the backup before a restore over a library runs in exactly that state.
        self.sync.ready_credentials().is_some() || self.sync.recovery_hold()
    }

    fn group_key_present(&self) -> bool {
        matches!(keys::load_group_key(&*self.secrets), Ok(Some(_)))
    }

    fn on_ac(&self) -> bool {
        crate::jobs::on_ac_power()
    }

    /// Suspended only: a locked screen or a screen saver on power is not asleep.
    fn asleep(&self) -> bool {
        crate::away::is_suspended()
    }

    /// Windows' own answer about the connection (metered, roaming or over its limit). Only the monthly test restore
    /// asks: core's backup rules do not.
    fn metered(&self) -> bool {
        is_metered()
    }

    /// Zero when Windows cannot say, so a PC that cannot tell its free space does not start a large staging copy.
    fn free_disk_bytes(&self) -> u64 {
        crate::storage::volume_free_bytes(&self.paths.root).map(|b| b.max(0) as u64).unwrap_or(0)
    }

    fn scratch_needed_bytes(&self) -> u64 {
        backup::snapshot::scratch_bytes_needed(&self.paths.db)
    }

    fn status(&self) -> Result<Status, Failure> {
        self.client()?.status().map_err(server_failure)
    }

    fn put_first_recovery_key(&self, key: &backup::recovery::RecoveryKey, account_id: &str) -> Result<(), Failure> {
        let group_key = keys::load_group_key(&*self.secrets)
            .ok()
            .flatten()
            .ok_or_else(|| Failure::new("no_group_key", "the sync key is not on this computer"))?;
        let client = self.client()?;
        backup::hosted::recovery_set_first(&client, key, &group_key, account_id, i64::from(backup::recovery::WRAP_VERSION))
            .map_err(|e| failure_of(&e))
    }

    fn replace_recovery_key(&self, current: &backup::recovery::RecoveryKey, new: &backup::recovery::RecoveryKey, account_id: &str) -> Result<(), Failure> {
        let group_key = keys::load_group_key(&*self.secrets)
            .ok()
            .flatten()
            .ok_or_else(|| Failure::new("no_group_key", "the sync key is not on this computer"))?;
        let client = self.client()?;
        let device = self.sync.identity().device_id.clone();
        backup::hosted::recovery_replace(&client, current, new, &group_key, account_id, &device, i64::from(backup::recovery::WRAP_VERSION)).map_err(|e| failure_of(&e))
    }

    fn test_restore(&self, cancel: &AtomicBool) -> Result<(), Failure> {
        let group_key = keys::load_group_key(&*self.secrets)
            .ok()
            .flatten()
            .ok_or_else(|| Failure::new("no_group_key", "the sync key is not on this computer"))?;
        let backup_keys = BackupKeys::from_group_key(&group_key);
        let client = self.client()?;
        super::test_restore::run(&client, &backup_keys, &self.paths.root, &self.paths.minilm, env!("CARGO_PKG_VERSION"), cancel)
    }

    fn remove_all(&self) -> Result<bool, Failure> {
        let client = self.client()?;
        client.remove_all().map(|r| r.done).map_err(server_failure)
    }

    fn run(&self, req: &RunRequest, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<RunOutcome, Failure> {
        let group_key = keys::load_group_key(&*self.secrets)
            .ok()
            .flatten()
            .ok_or_else(|| Failure::new("no_group_key", "the sync key is not on this computer"))?;
        let backup_keys = BackupKeys::from_group_key(&group_key);
        // The library is opened with the key the app opened it with (None for a plain library).
        let library_key = self.store.db_key().map(|k| k.db_key());
        let scratch = self.scratch_dir();
        std::fs::create_dir_all(&scratch).map_err(|e| failure_of(&BackupError::Io(e)))?;
        let client = self.client()?;
        let device_name = crate::syncing::controller::computer_name();
        // After a restore over a library the controller speaks as the new identity; read once for this backup.
        let device_id = self.sync.identity().device_id.clone();
        let hosted = HostedRequest {
            library: &self.paths.db,
            library_key: library_key.as_ref(),
            scratch_dir: &scratch,
            device_id: &device_id,
            device_name: &device_name,
            app_version: env!("CARGO_PKG_VERSION"),
            created_at_unix_ms: req.created_at_ms,
            kind: Kind::Daily,
            manual: req.manual,
        };
        let mut hooks = Hooks { cancel: Some(cancel), progress: Some(progress) };
        run_backup(&client, &hosted, &backup_keys, &mut hooks).map_err(|e| failure_of(&e))
    }
}

/// Whether Windows says the current connection is metered or over its data limit. No connection profile, or any
/// failure to ask, is "not metered": the monthly test restore would otherwise never run on a machine that cannot tell.
/// Asked from the scheduler's own thread, once per look.
fn is_metered() -> bool {
    use windows::Networking::Connectivity::{NetworkCostType, NetworkInformation};
    let Ok(profile) = NetworkInformation::GetInternetConnectionProfile() else { return false };
    let Ok(cost) = profile.GetConnectionCost() else { return false };
    let by_cost = matches!(cost.NetworkCostType(), Ok(NetworkCostType::Fixed) | Ok(NetworkCostType::Variable));
    by_cost || cost.OverDataLimit().unwrap_or(false) || cost.Roaming().unwrap_or(false)
}

#[cfg(test)]
mod metered_tests {
    #[test]
    fn asking_windows_about_the_connection_never_panics_whatever_it_answers() {
        // The answer depends on the machine (and a thread with no WinRT apartment answers "not metered"); only that
        // it comes back matters.
        let _ = super::is_metered();
    }
}
