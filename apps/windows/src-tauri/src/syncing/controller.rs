//! The sync controller (plan Task 5): Google sign-in, the enrollment poll, silent
//! resume at launch, re-authentication before the Worker's one-day Turso token expires,
//! the device list (which also names peers in the Library), and the Devices-pane
//! actions.
//!
//! Every network call runs on a controller thread or a blocking Tauri command, never
//! on the store actor (ADR 0001). The status machine is `api`'s `next_status`; the
//! enrollment step is `enrollment::authenticate`. This file holds the timing and the
//! secret-store plumbing around them.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[path = "controller_handover.rs"]
mod handover;

use api::oauth::{self, OAuthError, StoredTokens};
use api::sync_ops::enrollment::{self as en, DeviceRecord, EnrollmentEvent, SyncStatus, WorkerError};
use schemars::JsonSchema;
use serde::Serialize;

use crate::device_labels::DeviceLabeler;
use crate::identity::DeviceIdentity;
use crate::secrets::{accounts, SecretStore, GOOGLE_OAUTH_SERVICE};
use crate::syncing::config::SyncConfig;
use crate::syncing::enrollment::{self, Ask, WorkerApi, POLL_BASE};
use crate::syncing::keys;
use crate::l10n::tr;

pub const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// The Worker's Turso token lasts one day (`DEVICE_TOKEN_EXPIRATION`); renew at half.
pub const REAUTH_EVERY: Duration = Duration::from_secs(12 * 60 * 60);
pub const DEVICE_REFRESH_EVERY: Duration = Duration::from_secs(10 * 60);
/// While sync is stopped by a sign-in problem (an error, the device limit, too many attempts), it tries
/// again this often, and at once after the PC wakes, instead of waiting for a relaunch (Mac #590).
pub const RETRY_STOPPED_EVERY: Duration = Duration::from_secs(30 * 60);
/// A gap between upkeep ticks this long means the PC slept.
const WOKE_AFTER: Duration = Duration::from_secs(3 * 60);
const TICK: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum SyncState {
    NotConfigured,
    NotSignedIn,
    SigningIn,
    WaitingForApproval,
    WaitingForGroupKey,
    Ready,
    Error,
}

/// What Settings → Sync shows. Never carries the Turso token or database URL.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SyncView {
    pub state: SyncState,
    pub message: Option<String>,
    /// This PC was removed from sync on another device: Settings offers "Ask to Join Again".
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
    /// Why the last "Ask to Join Again" did not go through.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_error: Option<String>,
    pub device_id: String,
    /// When content last synced successfully (Task 6), if it has this session.
    pub content_last_synced_ms: Option<i64>,
    /// The last content-sync failure, cleared by the next success.
    pub content_error: Option<String>,
    /// How far the one-time history indexing (the `kind_tag` backfill) has got, 0 to 99, for "Indexing history: N%". `None` when it is not running: not started, finished, or nothing to count.
    pub kind_backfill_percent: Option<u8>,
    /// When settings (the Profile) last synced successfully, if they have this session.
    pub settings_last_synced_ms: Option<i64>,
    /// The last settings-sync failure, cleared by the next success.
    pub settings_error: Option<String>,
    /// Stopped at the free plan's device limit: Settings offers Cloud here.
    pub device_limit: bool,
    /// The account's plan, as last read (Cloud v1); `None` until a read succeeds.
    pub plan: Option<crate::syncing::billing::PlanView>,
    /// The last plan read failed and no plan is known: "Couldn't check your plan."
    pub plan_unknown: bool,
}

/// The content-sync coordinator's last result (Task 6), shown in the Sync card.
#[derive(Debug, Clone, Default)]
pub struct ContentStatus {
    pub last_synced_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DeviceView {
    /// The Worker's device id (what approve / revoke take).
    pub id: String,
    /// The device's public key, which is its `device_id` on timeline rows.
    pub public_key: String,
    pub name: Option<String>,
    pub platform: Option<String>,
    /// `pending`, `approved` or `revoked`.
    pub status: String,
    pub this_device: bool,
    pub enrolled_at_unix_ms: i64,
    /// When the device last synced (`None` when the relay does not say).
    pub last_seen_unix_ms: Option<i64>,
    /// Short code both devices show while approving (`None` for an unparseable key).
    pub comparison_code: Option<String>,
}

/// The name Whimbrel Cloud is registered under; the UI shows its own words for a `cloud` device.
pub const RUNNER_NAME: &str = "Whimbrel Cloud";

/// What "Add Whimbrel Cloud" came to. Its JSON goes to the UI as is (`status` plus the fields, snake_case);
/// the UI holds the words for each outcome. It is not in the schema bundle: the TS type is written by hand
/// (`ui/src/automations/cloudRoutineModel.ts`).
#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum RunnerRegistration {
    /// Registered. The values the runner's host needs, shown once: `provision_bundle` carries the group key
    /// wrapped to the runner, so it is never logged or stored here.
    Added { provision_bundle: String, approver_public_key: String, worker_url: String },
    /// What was pasted is not a runner public key (nothing was sent), or the Worker refused it (400).
    NotAKey,
    /// The route's own 403: cloud routines are not open for this account. This PC stays signed in.
    NotAvailable,
    /// 409: this runner is already on the account.
    AlreadyAdded,
    /// Sync is not on here, so there is no account to add it to.
    SyncOff,
    /// Anything else, in words.
    Failed { message: String },
}

/// Never prints the provision bundle: it carries the group key wrapped to the runner.
impl std::fmt::Debug for RunnerRegistration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RunnerRegistration::Added { approver_public_key, worker_url, .. } => f
                .debug_struct("Added")
                .field("provision_bundle", &"<redacted>")
                .field("approver_public_key", approver_public_key)
                .field("worker_url", worker_url)
                .finish(),
            RunnerRegistration::NotAKey => f.write_str("NotAKey"),
            RunnerRegistration::NotAvailable => f.write_str("NotAvailable"),
            RunnerRegistration::AlreadyAdded => f.write_str("AlreadyAdded"),
            RunnerRegistration::SyncOff => f.write_str("SyncOff"),
            RunnerRegistration::Failed { message } => f.debug_struct("Failed").field("message", message).finish(),
        }
    }
}

/// The outcome of a Worker error from registering the runner.
pub fn registration_error(error: &WorkerError) -> RunnerRegistration {
    match error {
        WorkerError::MalformedResponse | WorkerError::Http { status: 400, .. } => RunnerRegistration::NotAKey,
        WorkerError::Http { status: 403, body } if body.contains("not available") => RunnerRegistration::NotAvailable,
        WorkerError::Http { status: 409, .. } => RunnerRegistration::AlreadyAdded,
        other => RunnerRegistration::Failed { message: en::user_message_in(other, &crate::l10n::ui_language()) },
    }
}

pub fn view_of(config_error: Option<&str>, status: &SyncStatus) -> (SyncState, Option<String>) {
    if let Some(e) = config_error {
        return (SyncState::NotConfigured, Some(e.to_string()));
    }
    match status {
        SyncStatus::NotSignedIn => (SyncState::NotSignedIn, None),
        SyncStatus::SigningIn => (SyncState::SigningIn, Some(tr("Finish signing in to Google in your browser.", &[]))),
        SyncStatus::WaitingForApproval => (
            SyncState::WaitingForApproval,
            Some(tr("Waiting for approval. On a device that already syncs, such as your Mac, open Settings → Devices and approve this PC.", &[])),
        ),
        SyncStatus::WaitingForGroupKey => (
            SyncState::WaitingForGroupKey,
            Some(tr("Approved, but the key handoff expired. On your Mac, open Settings → Devices, choose Re-send Key for this PC, then Check Again here.", &[])),
        ),
        SyncStatus::Ready { .. } => (SyncState::Ready, None),
        SyncStatus::Error { message } => (SyncState::Error, Some(message.clone())),
        // Open sign-in (docs/open-sign-in-rollout.md): until the Windows swap, waitlist and fresh-start
        // screens land, both show as a sync error with the Mac's wording.
        SyncStatus::DeviceLimit { .. } => (
            SyncState::Error,
            Some(tr("Whimbrel's free sync includes one computer and one phone. Use your Mac's Devices settings to manage devices.", &[])),
        ),
        SyncStatus::RateLimited => (SyncState::Error, Some(tr("Too many attempts. Try again later.", &[]))),
    }
}

pub fn oauth_message(e: &OAuthError) -> String {
    match e {
        OAuthError::TimedOut => tr("Google sign-in timed out. Try again.", &[]),
        OAuthError::AuthorizationDenied { reason } => tr("Google sign-in was declined ({reason}).", &[("reason", reason)]),
        // Google said the grant is gone (`invalid_grant`): only signing in again fixes it.
        OAuthError::RefreshTokenRevoked => tr("Your Google sign-in expired. Sign in again.", &[]),
        // Anything else (no network, Google down) clears up on its own; the next round retries.
        OAuthError::TokenRefreshFailed => tr("Couldn't reach Google to renew the sign-in. Whimbrel will try again.", &[]),
        OAuthError::ListenerFailed => tr("Couldn't start the local sign-in listener.", &[]),
        OAuthError::NoRefreshTokenReturned => {
            tr("Google didn't return a refresh token. Remove Whimbrel at myaccount.google.com/permissions, then sign in again.", &[])
        }
        other => tr("Google sign-in failed ({error}).", &[("error", &other.to_string())]),
    }
}

/// This device first, then the rest by enrollment time.
pub fn device_views(records: &[DeviceRecord], my_public_key: &str) -> Vec<DeviceView> {
    let mut views: Vec<DeviceView> = records
        .iter()
        .map(|r| DeviceView {
            id: r.id.clone(),
            public_key: r.public_key.clone(),
            name: r.name.clone(),
            platform: r.platform.clone(),
            status: r.status.clone(),
            this_device: r.public_key == my_public_key,
            enrolled_at_unix_ms: r.enrolled_at_unix_ms,
            last_seen_unix_ms: r.last_seen_unix_ms,
            comparison_code: sync::device_comparison_code(&r.public_key),
        })
        .collect();
    views.sort_by_key(|v| (!v.this_device, v.enrolled_at_unix_ms));
    views
}

pub fn is_due(last: Option<Instant>, every: Duration, now: Instant) -> bool {
    last.is_none_or(|t| now.saturating_duration_since(t) >= every)
}

/// A round's result: a success clears the last error.
fn record(status: &mut ContentStatus, result: Result<i64, String>) {
    match result {
        Ok(at) => {
            status.last_synced_ms = Some(at);
            status.last_error = None;
        }
        Err(message) => status.last_error = Some(message),
    }
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Moves `status` on by `event` (the caller holds its lock) and logs the new state.
fn transition(status: &mut SyncStatus, event: &EnrollmentEvent) -> SyncStatus {
    *status = en::next_status(status, event);
    tracing::info!(status = %*status, "sync status");
    status.clone()
}

/// Opens an https URL in the default browser (`ShellExecuteW`). Anything else is
/// refused: the only URL this opens is Google's consent page.
pub fn open_in_browser(url: &str) -> Result<(), String> {
    if !url.starts_with("https://") {
        return Err(tr("Refusing to open a non-https URL.", &[]));
    }
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let result = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(url), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL) };
    if result.0 as isize > 32 {
        Ok(())
    } else {
        Err(tr("Couldn't open the browser (ShellExecute returned {code}).", &[("code", &(result.0 as isize).to_string())]))
    }
}

/// This PC's DNS host name, the default device name (plan Task 5).
pub fn computer_name() -> String {
    use windows::core::PWSTR;
    use windows::Win32::System::SystemInformation::{ComputerNamePhysicalDnsHostname, GetComputerNameExW};
    let mut len = 0u32;
    unsafe {
        let _ = GetComputerNameExW(ComputerNamePhysicalDnsHostname, None, &mut len);
        let mut buf = vec![0u16; len.max(1) as usize];
        if GetComputerNameExW(ComputerNamePhysicalDnsHostname, Some(PWSTR(buf.as_mut_ptr())), &mut len).is_ok() && len > 0 {
            return String::from_utf16_lossy(&buf[..len as usize]);
        }
    }
    "Windows PC".into()
}

/// The credentials content sync (Task 6) needs once enrolled.
#[derive(Clone)]
pub struct ReadyCredentials {
    pub turso_database_url: String,
    pub turso_token: String,
}

/// One hosted backup request's sign-in: an ID token and this device's public key. Debug prints no token.
#[derive(Clone)]
pub struct BackupCredentials {
    pub id_token: String,
    pub device_public_key: String,
}

impl std::fmt::Debug for BackupCredentials {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BackupCredentials").field("device_public_key", &self.device_public_key).finish_non_exhaustive()
    }
}

enum StepError {
    Token(String),
    /// Google couldn't be reached to renew the sign-in (no network, Google down): retried with
    /// backoff like a Worker hiccup, never a stop. The credentials in use stay until it works.
    TokenTransient(String),
    Worker(WorkerError),
}

/// How a failed Google refresh counts: only a revoked grant (`invalid_grant`) or a missing ID token
/// stops sync; a refresh that couldn't get through is retried.
fn refresh_step_error(e: &OAuthError) -> StepError {
    match e {
        OAuthError::TokenRefreshFailed => StepError::TokenTransient(oauth_message(e)),
        _ => StepError::Token(oauth_message(e)),
    }
}

/// Whether the upkeep tick should try a stopped sync again: it is stopped by a sign-in problem, and
/// either the PC just woke or [`RETRY_STOPPED_EVERY`] has passed since the last try.
pub fn should_retry_stopped(stopped: bool, woke: bool, last_retry: Option<Instant>, now: Instant) -> bool {
    stopped && (woke || is_due(last_retry, RETRY_STOPPED_EVERY, now))
}

type Opener = Box<dyn Fn(&str) -> Result<(), String> + Send + Sync>;

pub struct SyncController {
    config: Result<SyncConfig, String>,
    secrets: Arc<dyn SecretStore>,
    /// Swapped only by `rotate_identity_for_restore` and its rollback, so a restore over a library can speak as the new
    /// identity before the restart.
    identity: RwLock<Arc<DeviceIdentity>>,
    worker: Option<Box<dyn WorkerApi>>,
    status: Mutex<SyncStatus>,
    session: Mutex<Option<String>>,
    /// Bumped by cancel: a running loop from an older generation stops.
    generation: AtomicU64,
    polling: AtomicBool,
    poll_base: Duration,
    device_names: Arc<RwLock<HashMap<String, String>>>,
    devices: Mutex<Vec<DeviceRecord>>,
    last_auth: Mutex<Option<Instant>>,
    last_devices: Mutex<Option<Instant>>,
    /// When the upkeep tick last tried a stopped sync again.
    last_retry: Mutex<Option<Instant>>,
    /// Why the last "Ask to Join Again" did not go through.
    join_error: Mutex<Option<String>>,
    content: Mutex<ContentStatus>,
    settings: Mutex<ContentStatus>,
    kind_backfill_percent: Mutex<Option<u8>>,
    open_url: Opener,
    /// Cloud v1: the last plan read, and how many reads in a row have failed.
    plan: Mutex<Option<en::AccountPlan>>,
    plan_failures: std::sync::atomic::AtomicU32,
    /// Bumped by each checkout or portal opening: a newer poll replaces the running one.
    plan_poll: AtomicU64,
    /// Whimbrel AI: the sync ID token and device key routing reads (`whimbrel_ai::cached`).
    whimbrel: Arc<crate::whimbrel_ai::Cache>,
    /// Whimbrel AI: the last credit read, and the poll after a pack's Checkout opens.
    ai_balance: Mutex<Option<en::AiBalance>>,
    ai_poll: AtomicU64,
    /// Sets the database's sync push cursor back to 0 after the account is deleted, so a later
    /// account gets everything (the cursor lives in the database, which this doesn't hold).
    cursor_reset: Mutex<Option<CursorReset>>,
    /// See [`SyncController::set_rejoin`].
    rejoin: Mutex<Option<CursorReset>>,
    /// See [`SyncController::set_record_replaced`].
    record_replaced: Mutex<Option<RecordReplaced>>,
    /// The open library's epoch (see [`SyncController::set_library`]). It does not change while the app runs.
    library: Mutex<Option<String>>,
    /// The Mac's `deleteInFlight`: set by [`SyncController::delete_account`] for the length of
    /// its call and cleared only by it. While set, no auth path probes or authenticates: a probe
    /// that read "exists" before the delete landed would clear the pending flag, and an
    /// authentication after it could make a new account on the old key.
    delete_in_flight: AtomicBool,
    /// How long [`SyncController::delete_account`] waits for an auth pass already under way to
    /// end before it gives up: past one authenticate call (30 s Worker timeout) and a token refresh.
    delete_wait: Duration,
}

/// Clears `delete_in_flight` when the delete returns, on every path.
struct DeleteInFlight<'a>(&'a AtomicBool);

impl Drop for DeleteInFlight<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Kept in place of the sync database's address once its account is deleted. No address equals it, so the next account's
/// database is a new one for this library.
const ACCOUNT_DELETED: &str = "account-deleted";

/// See [`SyncController::set_cursor_reset`].
pub type CursorReset = Box<dyn Fn() -> bool + Send + Sync>;

/// Puts a replaced device id on record in the library; false means try again later.
pub type RecordReplaced = Box<dyn Fn(&str) -> bool + Send + Sync>;

/// A version 4 UUID from 16 random bytes (the server takes no other shape for a request id).
fn uuid_v4(mut b: [u8; 16]) -> String {
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex: String = b.iter().map(|x| format!("{x:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..])
}

/// What a probe after a lost delete reply found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingDelete {
    /// The account is still there: nothing was deleted.
    Exists,
    /// The account is gone: the local cleanup ran.
    Gone,
    /// No answer (no network, the Google sign-in dead, another 403): the flag stays and nothing
    /// authenticates until a later probe settles it.
    Unknown(String),
}

/// A lost reply, a malformed one or a 5xx: the Worker may have deleted the account before the
/// answer got lost. A 503 `account_deleting` is a definite "not now" (Mac: `resetMayHaveSucceeded`).
pub fn delete_may_have_succeeded(e: &WorkerError) -> bool {
    match e {
        WorkerError::Network | WorkerError::MalformedResponse => true,
        WorkerError::Http { status, body } => (500..=599).contains(status) && !body.contains("account_deleting"),
    }
}

impl SyncController {
    pub fn new(
        config: Result<SyncConfig, String>,
        secrets: Arc<dyn SecretStore>,
        identity: DeviceIdentity,
        device_names: Arc<RwLock<HashMap<String, String>>>,
    ) -> Arc<Self> {
        let worker = config
            .as_ref()
            .ok()
            .map(|c| Box::new(en::WorkerClient::new(&c.worker_base_url)) as Box<dyn WorkerApi>);
        let controller = Self::build(config, secrets, identity, worker, device_names, POLL_BASE, Box::new(open_in_browser));
        crate::whimbrel_ai::install(controller.whimbrel.clone());
        Arc::new(controller)
    }

    fn build(
        config: Result<SyncConfig, String>,
        secrets: Arc<dyn SecretStore>,
        identity: DeviceIdentity,
        worker: Option<Box<dyn WorkerApi>>,
        device_names: Arc<RwLock<HashMap<String, String>>>,
        poll_base: Duration,
        open_url: Opener,
    ) -> Self {
        SyncController {
            config,
            secrets,
            identity: RwLock::new(Arc::new(identity)),
            worker,
            status: Mutex::new(SyncStatus::NotSignedIn),
            session: Mutex::new(None),
            generation: AtomicU64::new(0),
            polling: AtomicBool::new(false),
            poll_base,
            device_names,
            devices: Mutex::new(Vec::new()),
            last_auth: Mutex::new(None),
            last_devices: Mutex::new(None),
            last_retry: Mutex::new(None),
            join_error: Mutex::new(None),
            content: Mutex::new(ContentStatus::default()),
            settings: Mutex::new(ContentStatus::default()),
            kind_backfill_percent: Mutex::new(None),
            open_url,
            plan: Mutex::new(None),
            plan_failures: std::sync::atomic::AtomicU32::new(0),
            plan_poll: AtomicU64::new(0),
            whimbrel: Arc::new(crate::whimbrel_ai::Cache::default()),
            ai_balance: Mutex::new(None),
            ai_poll: AtomicU64::new(0),
            cursor_reset: Mutex::new(None),
            rejoin: Mutex::new(None),
            record_replaced: Mutex::new(None),
            library: Mutex::new(None),
            delete_in_flight: AtomicBool::new(false),
            delete_wait: Duration::from_secs(60),
        }
    }

    /// How to set the sync push cursor back to 0 once the account is deleted (the app sets it
    /// when the store is open).
    pub fn set_cursor_reset(&self, reset: CursorReset) {
        *self.cursor_reset.lock().unwrap() = Some(reset);
    }

    /// How a replaced identity's id is kept for the relay (the app sets it when the store is open).
    pub fn set_record_replaced(&self, record: RecordReplaced) {
        *self.record_replaced.lock().unwrap() = Some(record);
    }

    /// The open library's epoch, for the record kept beside the device key (#1510).
    pub fn set_library(&self, library: String) {
        *self.library.lock().unwrap() = Some(library);
    }

    /// A restore is over with the open library staying: it is the key's library from here.
    fn record_open_library(&self) {
        let Some(library) = self.library.lock().unwrap().clone() else { return };
        if let Err(e) = crate::syncing::new_library::write_record(&*self.secrets, &self.identity().device_id, &library) {
            tracing::warn!(error = %e, "could not record the open library");
        }
    }

    fn forget_library_record(&self) {
        if let Err(e) = self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::LIBRARY_RECORD) {
            tracing::warn!(error = %e, "could not forget the library record");
        }
    }

    fn delete_pending(&self) -> bool {
        matches!(self.secrets.get_string(crate::secrets::SYNC_SERVICE, accounts::SYNC_DELETE_PENDING), Ok(Some(_)))
    }

    /// Whether another computer on this account is approved, from the last device list this PC read. A PC that was
    /// never approved may not have read one, so false can mean "not known"; the screen then still offers the recovery key.
    pub fn other_approved_devices(&self) -> bool {
        let me = self.identity().device_id.clone();
        let me = &me;
        self.devices.lock().unwrap().iter().any(|d| crate::syncing::enrollment::is_other_approved(d, me))
    }

    /// Makes the library ready for a sync copy another computer's "Start fresh" made: it re-sends its own rows and
    /// pulls every peer again. Deletes nothing. `false` if the write failed (the sign-in then tries again).
    pub fn set_rejoin(&self, rejoin: CursorReset) {
        *self.rejoin.lock().unwrap() = Some(rejoin);
    }

    fn stored(&self, account: &str) -> Option<String> {
        self.secrets.get_string(crate::secrets::SYNC_SERVICE, account).ok().flatten()
    }

    /// Records `url` as the database this library is ready for.
    pub fn record_sync_database(&self, url: &str) -> Result<(), String> {
        self.secrets.set_string(crate::secrets::SYNC_SERVICE, accounts::SYNC_DATABASE_URL, url).map_err(|e| e.to_string())
    }

    /// A restore learned the account's database from the enrolment. Kept only when nothing is recorded, so a
    /// "Start fresh" elsewhere is still noticed even if this computer never signed in to the old copy with this code.
    pub fn note_sync_database_if_unknown(&self, url: &str) {
        if self.stored(accounts::SYNC_DATABASE_URL).is_none_or(|last| last == ACCOUNT_DELETED) {
            if let Err(e) = self.record_sync_database(url) {
                tracing::warn!(error = %e, "could not record the sync database");
            }
        }
    }

    /// Runs the rejoin step when `url` is not the database recorded, then records it. `false`: not ready yet.
    fn rejoin_if_new_database(&self, url: &str) -> bool {
        let last = self.stored(accounts::SYNC_DATABASE_URL);
        if last.as_deref() == Some(url) {
            return true;
        }
        if last.is_some() && self.rejoin.lock().unwrap().as_ref().map(|r| r()) == Some(false) {
            return false;
        }
        match self.record_sync_database(url) {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(error = %e, "could not record the sync database");
                false
            }
        }
    }

    /// After "Start fresh": the server made a new database and this computer keeps its key, so sync goes on against it
    /// with the credentials just given (Mac: `adoptFreshDatabase`). A sign-in still under way for the old copy is
    /// dropped. Sync rounds stay paused until the restored library is kept.
    pub fn adopt_fresh_database(&self, url: &str, token: &str) -> Result<(), String> {
        self.record_sync_database(url)?;
        let mut status = self.status.lock().unwrap();
        self.generation.fetch_add(1, Ordering::SeqCst);
        *status = SyncStatus::Ready { turso_token: token.to_string(), turso_database_url: url.to_string() };
        drop(status);
        *self.last_auth.lock().unwrap() = Some(Instant::now());
        Ok(())
    }

    /// The id of the "Start fresh" attempt in hand, made and kept on the first ask.
    pub fn start_fresh_request_id(&self) -> Option<String> {
        if let Some(id) = self.stored(accounts::SYNC_START_FRESH_REQUEST) {
            return Some(id);
        }
        let id = uuid_v4(rand::random());
        match self.secrets.set_string(crate::secrets::SYNC_SERVICE, accounts::SYNC_START_FRESH_REQUEST, &id) {
            Ok(()) => Some(id),
            Err(e) => {
                tracing::warn!(error = %e, "could not keep the start fresh request id");
                None
            }
        }
    }

    pub fn forget_start_fresh_request(&self) {
        if let Err(e) = self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::SYNC_START_FRESH_REQUEST) {
            tracing::warn!(error = %e, "could not drop the start fresh request id");
        }
    }

    fn flag(&self, account: &str) -> bool {
        matches!(self.secrets.get_string(crate::secrets::SYNC_SERVICE, account), Ok(Some(_)))
    }

    fn set_flag(&self, account: &str, on: bool) -> Result<(), String> {
        let r = if on {
            self.secrets.set_string(crate::secrets::SYNC_SERVICE, account, "1")
        } else {
            self.secrets.delete(crate::secrets::SYNC_SERVICE, account)
        };
        r.map_err(|e| e.to_string())
    }

    /// A recovery enrolment may have gone through without its key being saved: no key is ever made meanwhile.
    pub fn recovery_enrol_pending(&self) -> bool {
        self.flag(accounts::SYNC_RECOVERY_ENROL_PENDING)
    }

    /// A restore on a new computer is waiting for the person's choice: nothing starts yet.
    pub fn recovery_hold(&self) -> bool {
        self.flag(accounts::SYNC_RECOVERY_HOLD)
    }

    /// Call just before the enrolment is sent. Sets the unsaved-key marker, then stops any sign-in loop (a later
    /// one is refused while the marker is set). Fails, and the enrolment must not be sent, if the marker cannot be kept.
    pub fn begin_recovery_enrol(&self) -> Result<(), String> {
        self.forget_library_record();
        self.set_flag(accounts::SYNC_RECOVERY_ENROL_PENDING, true)?;
        self.generation.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    /// The enrolment did not go through (`may_have_enrolled` false: the Worker refused it, so nothing changed) or its
    /// answer is unknown (true: the marker stays, so no key is made until the person restores again).
    pub fn end_recovery_enrol_without_key(&self, may_have_enrolled: bool) {
        if !may_have_enrolled {
            if let Err(e) = self.set_flag(accounts::SYNC_RECOVERY_ENROL_PENDING, false) {
                tracing::warn!(error = %e, "could not clear the recovery enrolment marker");
            }
            // Nothing was restored: the open library is still the key's.
            if !self.recovery_hold() {
                self.record_open_library();
            }
        }
    }

    /// Saves the sync key the enrolment returned, before anything else can run, and holds sync until the person has
    /// chosen. The hold is set before the marker is cleared, so there is no moment with neither. On error the marker
    /// stays and the key may or may not be kept.
    pub fn save_recovered_key(&self, key: &sync::GroupKey) -> Result<(), String> {
        keys::save_group_key(&*self.secrets, key).map_err(|e| e.to_string())?;
        // The enrolment signed out every earlier identity, a replaced one included.
        self.forget_library_record();
        self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED).map_err(|e| e.to_string())?;
        self.set_flag(accounts::SYNC_RECOVERY_HOLD, true)?;
        self.set_flag(accounts::SYNC_RECOVERY_ENROL_PENDING, false)
    }

    /// The person has chosen: sync starts as for any signed-in computer. The Worker already knows this PC (the
    /// enrolment approved it) and the key is held, so the ordinary sign-in gets the credentials; nothing from the
    /// enrolment needs to be carried here.
    pub fn release_recovery_hold(self: &Arc<Self>) {
        if let Err(e) = self.set_flag(accounts::SYNC_RECOVERY_HOLD, false) {
            tracing::warn!(error = %e, "could not clear the restore hold");
            return;
        }
        self.record_open_library();
        let me = self.clone();
        std::thread::spawn(move || me.auth_loop(me.generation.load(Ordering::SeqCst)));
    }

    /// Drops both markers (a new library has a new key: a half-finished recovery restore no longer applies).
    pub fn clear_recovery_markers(&self) {
        for a in [accounts::SYNC_RECOVERY_ENROL_PENDING, accounts::SYNC_RECOVERY_HOLD] {
            if let Err(e) = self.set_flag(a, false) {
                tracing::warn!(error = %e, "could not clear a restore marker");
            }
        }
    }

    fn set_delete_pending(&self, pending: bool) -> Result<(), String> {
        let r = if pending {
            self.secrets.set_string(crate::secrets::SYNC_SERVICE, accounts::SYNC_DELETE_PENDING, "1")
        } else {
            self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::SYNC_DELETE_PENDING)
        };
        r.map_err(|e| e.to_string())
    }

    /// "Also delete my sync account" (Mac: `SyncState.deleteSyncAccount`): the Worker deletes the
    /// account's sync database and every device's access. On success the group key and the Google
    /// sign-in go here; the device keypair stays (it is this PC's identity on its own rows) and the
    /// push cursor goes back to 0. `Err` means the account was NOT deleted (or it can't be known
    /// yet): the caller must not go on as if it were. A lost reply is settled at once by asking
    /// the Worker whether the account still exists.
    pub fn delete_account(&self) -> Result<(), String> {
        let owed = crate::syncing::new_library::handover_owed(&*self.secrets);
        if !owed && self.ready_credentials().is_none() {
            return Err(tr("Sync isn't on, so there is no sync account to delete from this PC.", &[]));
        }
        if self.delete_in_flight.swap(true, Ordering::SeqCst) {
            return Err(tr("Your sync account is already being deleted. Try again in a few minutes.", &[]));
        }
        let _in_flight = DeleteInFlight(&self.delete_in_flight);
        // An auth pass that started before the guard (the upkeep re-auth, a retry) may be inside
        // its authenticate call, which could land after the delete and make a new account on the
        // old key: wait for it to end. New passes see the guard and return (`auth_loop_with`
        // re-checks it after claiming `polling`, so one of the two always sees the other).
        let deadline = Instant::now() + self.delete_wait;
        while self.polling.load(Ordering::SeqCst) {
            if Instant::now() >= deadline {
                tracing::warn!("the sync account delete gave up waiting for a sign-in check to end");
                return Err(tr("Sync is busy. Try again in a moment.", &[]));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let generation = self.generation.load(Ordering::SeqCst);
        let worker = self.worker()?;
        if owed {
            let handed = self.fresh_id_token_step().and_then(|token| self.hand_over(worker, &token, false));
            handed.map_err(|e| self.step_message(e))?;
        }
        let id_token = self.fresh_id_token()?;
        // Set before the call: if the app dies with it in flight, the next authentication probes
        // first instead of making a new account on the old key.
        self.set_delete_pending(true)?;
        match worker.delete_account(&id_token, &self.identity().device_id) {
            Ok(()) => {
                self.clear_after_deletion(false);
                Ok(())
            }
            Err(e) if delete_may_have_succeeded(&e) => {
                tracing::warn!(error = ?e, "the sync account delete's reply was lost; asking whether the account is gone");
                match self.settle_pending_delete(false, generation) {
                    PendingDelete::Gone => Ok(()),
                    PendingDelete::Exists => Err(tr("Your sync account wasn't deleted. Try again.", &[])),
                    PendingDelete::Unknown(message) => Err(message),
                }
            }
            Err(e) => {
                let _ = self.set_delete_pending(false);
                Err(match &e {
                    WorkerError::Http { status: 503, body } if body.contains("account_deleting") => {
                        tr("Your sync account is already being deleted. Try again in a few minutes.", &[])
                    }
                    _ => en::user_message_in(&e, &crate::l10n::ui_language()),
                })
            }
        }
    }

    /// Asks the Worker whether a deleted-maybe account still exists (an approved device can list
    /// devices; a deleted account answers 403 "device not approved"). An unknown outcome sets an
    /// error status that says so (the Mac's), so content sync stops and Settings doesn't show sync
    /// as on. `keep_sign_in` (Enable Sync's fresh sign-in, the Mac's `keepSignIn: true`) keeps that
    /// sign-in and the status when the account is gone, so enrolment carries on. The error lands
    /// only while `generation` is current, so a cancel during the probe wins.
    pub fn settle_pending_delete(&self, keep_sign_in: bool, generation: u64) -> PendingDelete {
        let unknown = |message: String| {
            self.apply_current(generation, &EnrollmentEvent::Failed { message: message.clone() });
            PendingDelete::Unknown(message)
        };
        let unsure = || tr("Whimbrel couldn't confirm that your sync account was deleted. It will check again the next time it opens.", &[]);
        let Ok(worker) = self.worker() else { return unknown(unsure()) };
        let id_token = match self.fresh_id_token_step() {
            Ok(t) => t,
            Err(StepError::Token(_)) => return unknown(tr("Sign in to sync again so Whimbrel can check whether your sync account was deleted.", &[])),
            Err(_) => return unknown(unsure()),
        };
        // With a handover owed, the account knows the replaced key, not this one (#1510).
        let replaced = match crate::identity::replaced_device_id(&*self.secrets) {
            Ok(replaced) => replaced,
            Err(_) => return unknown(unsure()),
        };
        let key = replaced.unwrap_or_else(|| self.identity().device_id.clone());
        match worker.list_devices(&id_token, &key) {
            Ok(_) => {
                let _ = self.set_delete_pending(false);
                PendingDelete::Exists
            }
            Err(WorkerError::Http { status: 403, body }) if body.contains("device not approved") => {
                self.clear_after_deletion(keep_sign_in);
                PendingDelete::Gone
            }
            Err(e) => {
                tracing::warn!(error = ?e, "could not settle a pending sync account delete");
                unknown(unsure())
            }
        }
    }

    /// After the account is gone: the group key and the Google sign-in go, the device keypair
    /// stays, the push cursor goes to 0 and the status to signed out. `keep_sign_in` (Enable
    /// Sync's fresh sign-in) keeps that sign-in and the status, so enrolment carries on.
    fn clear_after_deletion(&self, keep_sign_in: bool) {
        self.clear_recovery_markers();
        self.forget_start_fresh_request();
        // Not just forgotten: the first sign-in to a later account must send the whole library (`rejoin_if_new_database`).
        if let Err(e) = self.record_sync_database(ACCOUNT_DELETED) {
            tracing::warn!(error = %e, "could not record that the sync account was deleted");
        }
        self.clear_removed();
        // No account, so no old entry to remove.
        if let Err(e) = self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::DEVICE_SECRET_KEY_REPLACED) {
            tracing::warn!(error = %e, "could not forget the replaced device identity after the account delete");
        }
        // The account is gone, so is any earlier identity a restore over a library kept.
        if let Err(e) = crate::identity::forget_previous(&*self.secrets) {
            tracing::warn!(error = %e, "could not forget the earlier device identity after the account delete");
        }
        if let Err(e) = self.secrets.delete(crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY) {
            tracing::warn!(error = %e, "could not delete the sync group key after the account delete");
        }
        if !keep_sign_in {
            if let Err(e) = self.secrets.delete(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC) {
                tracing::warn!(error = %e, "could not delete the sync sign-in after the account delete");
            }
        }
        let reset = self.cursor_reset.lock().unwrap().as_ref().map(|r| r());
        if reset == Some(false) {
            tracing::error!("resetting the sync push cursor failed; a later account starts from the old cursor");
        }
        let _ = self.set_delete_pending(false);
        if !keep_sign_in {
            let mut status = self.status.lock().unwrap();
            self.generation.fetch_add(1, Ordering::SeqCst);
            *status = SyncStatus::NotSignedIn;
        }
        *self.last_auth.lock().unwrap() = None;
        self.devices.lock().unwrap().clear();
        *self.plan.lock().unwrap() = None;
        crate::syncing::billing::plus_flag::set(false);
        *self.kind_backfill_percent.lock().unwrap() = None;
        tracing::info!("the sync account was deleted");
    }

    pub fn view(&self) -> SyncView {
        let (state, mut message) = view_of(self.config.as_ref().err().map(String::as_str), &self.status.lock().unwrap());
        // A sign-in under way, a wait or the device limit speaks for itself.
        let removed = self.flag(accounts::SYNC_REMOVED)
            && matches!(*self.status.lock().unwrap(), SyncStatus::NotSignedIn | SyncStatus::Error { .. });
        if removed {
            message = Some(tr("This PC was removed from sync on another device. Ask to join again, then approve this PC on one of your other devices.", &[]));
        }
        let content = self.content.lock().unwrap().clone();
        let settings = self.settings.lock().unwrap().clone();
        let device_limit = matches!(*self.status.lock().unwrap(), SyncStatus::DeviceLimit { .. });
        let plan = self.plan.lock().unwrap().as_ref().map(crate::syncing::billing::PlanView::from);
        let plan_unknown = plan.is_none() && self.plan_failures.load(Ordering::SeqCst) > 0;
        SyncView {
            device_limit,
            plan,
            plan_unknown,
            state,
            message,
            removed,
            join_error: self.join_error.lock().unwrap().clone(),
            device_id: self.identity().device_id.clone(),
            content_last_synced_ms: content.last_synced_ms,
            content_error: content.last_error,
            kind_backfill_percent: *self.kind_backfill_percent.lock().unwrap(),
            settings_last_synced_ms: settings.last_synced_ms,
            settings_error: settings.last_error,
        }
    }

    /// Records a content-sync round: `Ok(synced_at_ms)` or the failure message.
    pub fn record_content_result(&self, result: Result<i64, String>) {
        record(&mut self.content.lock().unwrap(), result);
    }

    /// Records how far the history indexing has got after a round (`None`: not running).
    pub fn record_kind_backfill_percent(&self, percent: Option<u8>) {
        *self.kind_backfill_percent.lock().unwrap() = percent;
    }

    /// Records a settings-sync round, the same way.
    pub fn record_settings_result(&self, result: Result<i64, String>) {
        record(&mut self.settings.lock().unwrap(), result);
    }

    /// Whether a row from `device_id` gets a real label: this PC, or a named peer.
    pub fn can_label(&self, device_id: &str) -> bool {
        device_id == self.identity().device_id || self.device_names.read().unwrap().contains_key(device_id)
    }

    pub fn ready_credentials(&self) -> Option<ReadyCredentials> {
        match &*self.status.lock().unwrap() {
            SyncStatus::Ready { turso_token, turso_database_url } => {
                Some(ReadyCredentials { turso_database_url: turso_database_url.clone(), turso_token: turso_token.clone() })
            }
            _ => None,
        }
    }

    pub fn identity(&self) -> Arc<DeviceIdentity> {
        self.identity.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// A restore over a library this PC already has: the restored library gets a new device identity, made and stored
    /// here, before the recovery enrolment is sent (the enrolment signs out every earlier identity, this PC's old one
    /// included). The old secret is kept in its own slot first and is never overwritten while it is the only copy.
    pub fn rotate_identity_for_restore(&self) -> Result<(), String> {
        let new = crate::identity::rotate(&*self.secrets).map_err(|e| e.to_string())?;
        *self.identity.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(new);
        Ok(())
    }

    /// The enrolment certainly did not go through: the old identity is this PC's identity again.
    pub fn rollback_identity_for_restore(&self) -> Result<(), String> {
        if let Some(old) = crate::identity::rollback(&*self.secrets).map_err(|e| e.to_string())? {
            *self.identity.write().unwrap_or_else(|e| e.into_inner()) = Arc::new(old);
            self.record_open_library();
        }
        Ok(())
    }

    /// The Worker's base URL, for the hosted backup client (backups phase 3).
    pub fn backup_base_url(&self) -> Result<String, String> {
        self.config.as_ref().map(|c| c.worker_base_url.clone()).map_err(Clone::clone)
    }

    /// What one hosted backup request needs: an ID token good for at least `min_validity`, refreshed from the
    /// stored sign-in when it is not, and this device's public key. Asked for on every request, because a long
    /// first upload can outlive the token it began with.
    pub fn backup_credentials(&self, min_validity: Duration) -> Result<BackupCredentials, String> {
        let id_token = self.id_token_good_for(min_validity)?;
        Ok(BackupCredentials { id_token, device_public_key: self.identity().device_id.clone() })
    }

    /// The server took this PC back (approved, or waiting for approval), or the account is gone.
    fn clear_removed(&self) {
        if self.flag(accounts::SYNC_REMOVED) {
            if let Err(e) = self.set_flag(accounts::SYNC_REMOVED, false) {
                tracing::warn!(error = %e, "could not clear the removed-from-sync marker");
            }
        }
        *self.join_error.lock().unwrap() = None;
    }

    fn apply(&self, event: &EnrollmentEvent) -> SyncStatus {
        let mut status = self.status.lock().unwrap();
        transition(&mut status, event)
    }

    /// `apply`, unless a cancel has bumped the generation since `generation`. Checked
    /// under the status lock, which cancel holds while it bumps, so a background loop's
    /// result can never land after a cancel.
    fn apply_current(&self, generation: u64, event: &EnrollmentEvent) -> Option<SyncStatus> {
        let mut status = self.status.lock().unwrap();
        if self.generation.load(Ordering::SeqCst) != generation {
            return None;
        }
        Some(transition(&mut status, event))
    }

    fn worker(&self) -> Result<&dyn WorkerApi, String> {
        match (&self.config, &self.worker) {
            (Err(e), _) => Err(e.clone()),
            (Ok(_), Some(w)) => Ok(w.as_ref()),
            (Ok(_), None) => Err("sync is not configured".into()),
        }
    }

    fn load_tokens(&self) -> Result<Option<StoredTokens>, String> {
        let raw = self.secrets.get_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC).map_err(|e| e.to_string())?;
        Ok(raw.and_then(|json| serde_json::from_str(&json).ok()))
    }

    fn save_tokens(&self, tokens: &StoredTokens) -> Result<(), String> {
        let json = serde_json::to_string(tokens).map_err(|e| e.to_string())?;
        self.secrets.set_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC, &json).map_err(|e| e.to_string())
    }

    /// An unexpired Google ID token, refreshing the stored tokens if needed.
    fn fresh_id_token(&self) -> Result<String, String> {
        // Until a replaced identity is handed over, this PC's new key is sent nowhere (#1510).
        if crate::syncing::new_library::handover_owed(&*self.secrets) {
            return Err(tr("Sync is busy. Try again in a moment.", &[]));
        }
        self.fresh_id_token_step().map_err(|e| self.step_message(e))
    }

    fn step_message(&self, e: StepError) -> String {
        match e {
            StepError::Token(m) | StepError::TokenTransient(m) => m,
            StepError::Worker(e) => en::user_message_in(&e, &crate::l10n::ui_language()),
        }
    }

    /// [`Self::fresh_id_token`], keeping whether a failed refresh is worth retrying.
    fn fresh_id_token_step(&self) -> Result<String, StepError> {
        let config = self.config.as_ref().map_err(|e| StepError::Token(e.clone()))?;
        let stored = self.load_tokens().map_err(StepError::Token)?.ok_or_else(|| StepError::Token(tr("Not signed in to Google.", &[])))?;
        let now = now_ms();
        let tokens = if stored.is_fresh(now) && stored.id_token.is_some() {
            stored
        } else {
            let refreshed = oauth::refresh_stored(&config.google_provider(), &stored, now).map_err(|e| refresh_step_error(&e))?;
            self.save_tokens(&refreshed).map_err(StepError::Token)?;
            refreshed
        };
        tokens.id_token.ok_or_else(|| StepError::Token(tr("Google didn't return an ID token.", &[])))
    }

    fn auth_once(&self, ask: Ask) -> Result<EnrollmentEvent, StepError> {
        let id_token = self.fresh_id_token_step()?;
        let worker = self.worker().map_err(StepError::Token)?;
        // A library begun again: its old identity is handed over before the new one signs in (#1510).
        self.hand_over(worker, &id_token, ask == Ask::JoinAgain)?;
        enrollment::authenticate(worker, &id_token, &self.identity(), &*self.secrets, ask).map_err(StepError::Worker)
    }

    /// Sleeps up to `d`, returning early (false) if a cancel bumped the generation or the sync
    /// account delete started (it waits for this loop to end).
    fn sleep_unless_cancelled(&self, d: Duration, generation: u64) -> bool {
        let deadline = Instant::now() + d;
        while Instant::now() < deadline {
            if self.generation.load(Ordering::SeqCst) != generation || self.delete_in_flight.load(Ordering::SeqCst) {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50).min(deadline.saturating_duration_since(Instant::now())));
        }
        self.generation.load(Ordering::SeqCst) == generation
    }

    /// Authenticates until approved (polling while pending), a permanent failure, or a
    /// cancel. One loop at a time.
    fn auth_loop(&self, generation: u64) {
        self.auth_loop_with(generation, false)
    }

    /// [`Self::auth_loop`]; `fresh_sign_in` (Enable Sync) keeps the sign-in just made when a
    /// pending delete turns out to have gone through, and carries on enrolling (the Mac's
    /// `keepSignIn: true`). Returns at once while a delete is in flight, and never clears that.
    fn auth_loop_with(&self, generation: u64, fresh_sign_in: bool) {
        self.run_auth(generation, fresh_sign_in, false)
    }

    /// The loop after "Ask to Join Again": a fresh sign-in whose first request asks to join.
    fn auth_loop_join(&self, generation: u64) {
        self.run_auth(generation, true, true)
    }

    fn run_auth(&self, generation: u64, fresh_sign_in: bool, join: bool) {
        if self.delete_in_flight.load(Ordering::SeqCst) {
            return;
        }
        // A restore on a new computer is under way or waiting for the person's choice, or an enrolment's key was
        // never saved: authenticating now could make a second sync key. Nothing here talks to the Worker.
        if self.recovery_enrol_pending() || self.recovery_hold() {
            return;
        }
        if self.polling.swap(true, Ordering::SeqCst) {
            return;
        }
        // Re-checked after claiming `polling`: a delete that set its guard between the check above
        // and the claim may already have read `polling` as false and gone on to the Worker.
        if self.delete_in_flight.load(Ordering::SeqCst) {
            self.polling.store(false, Ordering::SeqCst);
            return;
        }
        // A delete whose outcome isn't known yet: authenticating would make a new account on the
        // old key, so the account's fate is settled first.
        if self.delete_pending() {
            match self.settle_pending_delete(fresh_sign_in, generation) {
                PendingDelete::Exists => {}
                PendingDelete::Gone if fresh_sign_in => {}
                PendingDelete::Gone | PendingDelete::Unknown(_) => {
                    self.polling.store(false, Ordering::SeqCst);
                    return;
                }
            }
        }
        let mut delay = self.poll_base;
        // Only a sign-in's first request may start a new account or ask to join; polling never does.
        let mut ask = if join {
            Ask::JoinAgain
        } else if fresh_sign_in {
            Ask::StartFresh
        } else {
            Ask::Renew
        };
        // A PC waiting for approval names itself once, so approving it can remove
        // the entry an earlier install of it left behind (#1279).
        let mut named_while_pending = false;
        loop {
            if self.generation.load(Ordering::SeqCst) != generation || self.delete_in_flight.load(Ordering::SeqCst) {
                break;
            }
            // A cancel can land while the Worker call is in flight, so every result is
            // applied only if this loop's generation is still current.
            match self.auth_once(std::mem::replace(&mut ask, Ask::Renew)) {
                Ok(EnrollmentEvent::AuthPending) => {
                    if self.apply_current(generation, &EnrollmentEvent::AuthPending).is_none() {
                        break;
                    }
                    self.clear_removed();
                    if !std::mem::replace(&mut named_while_pending, true) {
                        self.name_while_pending();
                    }
                    delay = self.poll_base;
                }
                // Another computer replaced the sync copy, and this library could not be made ready for the new one:
                // not Ready yet, so nothing syncs, and the next pass tries again.
                Ok(EnrollmentEvent::AuthApproved { ref turso_database_url, group_key_held: true, .. }) if !self.rejoin_if_new_database(turso_database_url) => {
                    tracing::warn!("could not ready this library for the new sync copy; retrying");
                    delay = (delay * 2).clamp(self.poll_base, self.poll_base * 10);
                }
                Ok(event) => {
                    let Some(status) = self.apply_current(generation, &event) else { break };
                    *self.last_auth.lock().unwrap() = Some(Instant::now());
                    if matches!(status, SyncStatus::Ready { .. }) {
                        self.clear_removed();
                        self.after_ready();
                    }
                    // At the limit, the plan decides what Settings offers (Upgrade, or nothing).
                    if matches!(status, SyncStatus::DeviceLimit { .. }) {
                        let _ = self.refresh_plan();
                    }
                    break;
                }
                Err(StepError::Worker(e)) if en::is_account_deleted(&e) => {
                    // Deleted from another device: sign out of sync and drop the key; local data stays.
                    if self.generation.load(Ordering::SeqCst) == generation {
                        self.clear_after_deletion(false);
                        self.apply(&EnrollmentEvent::Failed { message: en::user_message_in(&e, &crate::l10n::ui_language()) });
                    }
                    break;
                }
                Err(StepError::Worker(e)) if en::is_permanent_failure(&e) => {
                    let message = en::user_message_in(&e, &crate::l10n::ui_language());
                    if self.apply_current(generation, &EnrollmentEvent::Failed { message: message.clone() }).is_some() {
                        let revoked = e.user_code().0 == "device_revoked";
                        if revoked {
                            if let Err(e) = self.set_flag(accounts::SYNC_REMOVED, true) {
                                tracing::warn!(error = %e, "could not keep the removed-from-sync marker");
                            }
                        }
                        if join {
                            // Not the core "sign in again" text: that is what was just tried.
                            let why = if revoked { tr("The sync server didn't take the request yet. Try again later.", &[]) } else { message };
                            *self.join_error.lock().unwrap() = Some(why);
                        }
                    }
                    break;
                }
                Err(StepError::Worker(e)) => {
                    tracing::warn!(error = ?e, "sync worker request failed; retrying");
                    delay = (delay * 2).clamp(self.poll_base, self.poll_base * 10);
                }
                // Google out of reach: the status (and a Ready's credentials) stay as they are.
                Err(StepError::TokenTransient(message)) => {
                    tracing::warn!(error = %message, "renewing the Google sign-in failed; retrying");
                    delay = (delay * 2).clamp(self.poll_base, self.poll_base * 10);
                }
                Err(StepError::Token(message)) => {
                    if self.apply_current(generation, &EnrollmentEvent::Failed { message: message.clone() }).is_some() && join {
                        *self.join_error.lock().unwrap() = Some(message);
                    }
                    break;
                }
            }
            if !self.sleep_unless_cancelled(delay, generation) {
                break;
            }
        }
        self.polling.store(false, Ordering::SeqCst);
    }

    /// "Enable Sync": opens Google's consent page, then enrolls in the background.
    pub fn sign_in(self: &Arc<Self>) -> Result<(), String> {
        self.sign_in_as(false)
    }

    /// "Ask to Join Again": the same Google sign-in, then one request to join (#1341).
    pub fn request_join_again(self: &Arc<Self>) -> Result<(), String> {
        self.sign_in_as(true)
    }

    fn sign_in_as(self: &Arc<Self>, join: bool) -> Result<(), String> {
        *self.join_error.lock().unwrap() = None;
        let config = self.config.as_ref().map_err(Clone::clone)?;
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        self.apply(&EnrollmentEvent::SignInStarted);
        let begun = match oauth::begin(&config.google_provider()) {
            Ok(b) => b,
            Err(e) => {
                let message = oauth_message(&e);
                self.apply(&EnrollmentEvent::Failed { message: message.clone() });
                *self.join_error.lock().unwrap() = join.then(|| message.clone());
                return Err(message);
            }
        };
        *self.session.lock().unwrap() = Some(begun.session_id.clone());
        if let Err(e) = (self.open_url)(&begun.auth_url) {
            oauth::cancel(&begun.session_id);
            self.apply(&EnrollmentEvent::Failed { message: e.clone() });
            *self.join_error.lock().unwrap() = join.then(|| e.clone());
            return Err(e);
        }
        let me = self.clone();
        std::thread::spawn(move || {
            let result = oauth::wait(&begun.session_id, SIGN_IN_TIMEOUT.as_millis() as u64, now_ms());
            me.session.lock().unwrap().take();
            if me.generation.load(Ordering::SeqCst) != generation {
                return;
            }
            match result {
                Ok(tokens) => match me.save_tokens(&tokens) {
                    Ok(()) if join => me.auth_loop_join(generation),
                    Ok(()) => me.auth_loop_with(generation, true),
                    Err(message) => {
                        me.apply_current(generation, &EnrollmentEvent::Failed { message });
                    }
                },
                Err(OAuthError::Cancelled) => {
                    me.apply_current(generation, &EnrollmentEvent::SignInCancelled);
                }
                Err(e) => {
                    let message = oauth_message(&e);
                    if me.apply_current(generation, &EnrollmentEvent::Failed { message: message.clone() }).is_some() && join {
                        *me.join_error.lock().unwrap() = Some(message);
                    }
                }
            }
        });
        Ok(())
    }

    pub fn cancel_sign_in(&self) {
        // Bump and apply under the status lock: see `apply_current`.
        {
            let mut status = self.status.lock().unwrap();
            self.generation.fetch_add(1, Ordering::SeqCst);
            transition(&mut status, &EnrollmentEvent::SignInCancelled);
        }
        if let Some(session) = self.session.lock().unwrap().take() {
            oauth::cancel(&session);
        }
    }

    /// "Check Again" (and re-auth): one more authentication loop in the background.
    pub fn check_again(self: &Arc<Self>) {
        if self.delete_in_flight.load(Ordering::SeqCst) {
            return;
        }
        let me = self.clone();
        let generation = self.generation.load(Ordering::SeqCst);
        std::thread::spawn(move || me.auth_loop(generation));
    }

    /// The launch-time silent resume and the periodic upkeep, on one background thread.
    pub fn start(self: &Arc<Self>) {
        if self.config.is_err() {
            return;
        }
        let me = self.clone();
        std::thread::Builder::new()
            .name("whimbrel-sync".into())
            .spawn(move || {
                crate::meetings::perf::background_thread();
                if matches!(me.load_tokens(), Ok(Some(_))) {
                    me.auth_loop(me.generation.load(Ordering::SeqCst));
                }
                // Whimbrel AI's credentials at launch, not a tick later: background calls read them.
                me.whimbrel_upkeep(me.ready_credentials().is_some());
                let mut last_tick = Instant::now();
                loop {
                    std::thread::sleep(TICK);
                    // The account is being deleted: no re-auth, retry or device read until it returns.
                    if me.delete_in_flight.load(Ordering::SeqCst) {
                        continue;
                    }
                    let ready = me.ready_credentials().is_some();
                    me.whimbrel_upkeep(ready);
                    let now = Instant::now();
                    let woke = now.duration_since(last_tick) >= WOKE_AFTER;
                    last_tick = now;
                    if woke {
                        tracing::info!(ready, "the PC woke; checking sync");
                    }
                    if ready && is_due(*me.last_auth.lock().unwrap(), REAUTH_EVERY, now) {
                        me.auth_loop(me.generation.load(Ordering::SeqCst));
                    }
                    // A stopped sync used to wait for a relaunch (Mac #590): try again on wake and every 30 minutes.
                    if should_retry_stopped(me.stopped_retryably(), woke, *me.last_retry.lock().unwrap(), now) {
                        *me.last_retry.lock().unwrap() = Some(now);
                        tracing::warn!(status = %*me.status.lock().unwrap(), "sync is stopped; trying again");
                        me.auth_loop(me.generation.load(Ordering::SeqCst));
                    }
                    if ready && is_due(*me.last_devices.lock().unwrap(), DEVICE_REFRESH_EVERY, now) {
                        if let Err(e) = me.refresh_devices() {
                            tracing::warn!(error = %e, "device list refresh failed");
                        }
                        let _ = me.refresh_plan();
                    } else if me.wants_plan_retry() {
                        let _ = me.refresh_plan();
                    }
                }
            })
            .ok();
    }

    /// Stopped by a sign-in problem that trying again can fix: an error, the device limit or too many
    /// attempts, with Google tokens still stored. Signed out or never set up is not "stopped".
    fn stopped_retryably(&self) -> bool {
        let stopped = matches!(*self.status.lock().unwrap(), SyncStatus::Error { .. } | SyncStatus::DeviceLimit { .. } | SyncStatus::RateLimited);
        stopped && matches!(self.load_tokens(), Ok(Some(_)))
    }

    /// Re-authenticate now, e.g. after content sync fails in an auth-shaped way (Task 6).
    pub fn reauth_now(self: &Arc<Self>) {
        self.check_again();
    }

    /// Best effort: a failure only means the approving device shows this PC unnamed and its old
    /// entry stays. `set_device_name` can't be used here: its device-list refresh needs approval.
    fn name_while_pending(&self) {
        let named = self
            .fresh_id_token()
            .and_then(|id_token| self.worker()?.set_device_name(&id_token, &self.identity().device_id, &computer_name()).map_err(|e| format!("{e:?}")));
        if let Err(e) = named {
            tracing::warn!(error = %e, "could not name this PC while it waits for approval");
        }
    }

    fn after_ready(&self) {
        let _ = self.refresh_plan();
        match self.refresh_devices() {
            Ok(views) => {
                let unnamed = views.iter().any(|v| v.this_device && v.name.as_deref().is_none_or(|n| n.trim().is_empty()));
                if unnamed {
                    if let Err(e) = self.set_device_name(&computer_name()) {
                        tracing::warn!(error = %e, "could not set the default device name");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %e, "device list after enrollment failed"),
        }
    }

    /// Reads the account's plan (Cloud v1). A failed read keeps the last plan and counts toward
    /// `PLAN_RETRIES`.
    pub fn refresh_plan(&self) -> Result<crate::syncing::billing::PlanView, String> {
        let read = self.fresh_id_token().and_then(|id_token| {
            self.worker()?.account_plan(&id_token, &self.identity().device_id).map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))
        });
        match read {
            Ok(plan) => {
                self.plan_failures.store(0, Ordering::SeqCst);
                crate::syncing::billing::plus_flag::set(crate::syncing::billing::is_plus(&plan));
                let view = crate::syncing::billing::PlanView::from(&plan);
                *self.plan.lock().unwrap() = Some(plan);
                Ok(view)
            }
            Err(e) => {
                self.plan_failures.fetch_add(1, Ordering::SeqCst);
                tracing::warn!(error = %e, "could not read the sync plan");
                Err(e)
            }
        }
    }

    /// Whether the upkeep tick should try the plan again: none known yet, signed in (ready or at the
    /// limit), and fewer than `PLAN_RETRIES` failures in a row.
    fn wants_plan_retry(&self) -> bool {
        let signed_in = matches!(*self.status.lock().unwrap(), SyncStatus::Ready { .. } | SyncStatus::DeviceLimit { .. });
        signed_in
            && self.plan.lock().unwrap().is_none()
            && (1..crate::syncing::billing::PLAN_RETRIES).contains(&self.plan_failures.load(Ordering::SeqCst))
    }

    /// Upgrade: opens Stripe Checkout for `interval` in the browser, then watches the plan. Plus when
    /// the server sells it and the account isn't paid yet (the Plus buttons are the ones showing);
    /// Cloud otherwise.
    pub fn upgrade(self: &Arc<Self>, interval: &str) -> Result<(), String> {
        let interval = crate::syncing::billing::interval(interval).ok_or_else(|| format!("unknown billing interval {interval:?}"))?;
        let plan = crate::syncing::billing::checkout_plan(self.plan.lock().unwrap().as_ref());
        let id_token = self.fresh_id_token()?;
        let opened = self.worker()?.billing_checkout(&id_token, &self.identity().device_id, interval, plan);
        self.open_billing(opened, plan.is_some())
    }

    /// Manage subscription: opens Stripe's customer portal, then watches the plan.
    pub fn manage_subscription(self: &Arc<Self>) -> Result<(), String> {
        let id_token = self.fresh_id_token()?;
        let opened = self.worker()?.billing_portal(&id_token, &self.identity().device_id);
        self.open_billing(opened, false)
    }

    /// `plus`: the request was a Plus checkout.
    fn open_billing(self: &Arc<Self>, url: Result<String, en::WorkerError>, plus: bool) -> Result<(), String> {
        use crate::syncing::billing::{billing_failure, BillingFailure, ALREADY_PAID, PLUS_UNAVAILABLE};
        match url {
            Ok(url) => {
                (self.open_url)(&url)?;
                self.start_plan_poll();
                Ok(())
            }
            Err(e) => match billing_failure(&e) {
                BillingFailure::AlreadyPaid => {
                    let _ = self.refresh_plan();
                    // At the device limit a paid plan lets this PC in: sign in again, as the plan poll
                    // does when the plan turns paid there.
                    let at_limit = matches!(*self.status.lock().unwrap(), SyncStatus::DeviceLimit { .. });
                    if at_limit && self.plan.lock().unwrap().as_ref().is_some_and(crate::syncing::billing::is_cloud) {
                        self.check_again();
                    }
                    Err(ALREADY_PAID.to_string())
                }
                BillingFailure::RefreshPlan => self.refresh_plan().map(|_| ()),
                // A stale `plus_available`: the read hides the Plus buttons.
                BillingFailure::Unavailable if plus => {
                    let _ = self.refresh_plan();
                    Err(PLUS_UNAVAILABLE.to_string())
                }
                BillingFailure::Unavailable => {
                    // Hides Upgrade and Manage until a read says billing is open again.
                    if let Some(plan) = self.plan.lock().unwrap().as_mut() {
                        plan.billing = false;
                    }
                    Ok(())
                }
                BillingFailure::Message(message) => Err(message),
            },
        }
    }

    /// After Stripe opens: reads the plan every `PLAN_POLL_EVERY` for up to `PLAN_POLL_FOR`, stopping when
    /// it changes. Turning Cloud at the device limit runs the silent sign-in again, so this PC joins.
    fn start_plan_poll(self: &Arc<Self>) {
        use crate::syncing::billing::{is_cloud, PLAN_POLL_EVERY, PLAN_POLL_FOR};
        let generation = self.plan_poll.fetch_add(1, Ordering::SeqCst) + 1;
        let start = self.plan.lock().unwrap().clone();
        let me = self.clone();
        let every = if self.poll_base < Duration::from_secs(1) { self.poll_base } else { PLAN_POLL_EVERY };
        std::thread::spawn(move || {
            let deadline = Instant::now() + PLAN_POLL_FOR;
            while Instant::now() < deadline {
                std::thread::sleep(every);
                if me.plan_poll.load(Ordering::SeqCst) != generation {
                    return;
                }
                if me.refresh_plan().is_err() {
                    continue;
                }
                let now = me.plan.lock().unwrap().clone();
                if now != start {
                    let at_limit = matches!(*me.status.lock().unwrap(), SyncStatus::DeviceLimit { .. });
                    if at_limit && now.as_ref().is_some_and(is_cloud) {
                        me.check_again();
                    }
                    return;
                }
            }
        });
    }

    // ---- Whimbrel AI: credentials and credit ----

    /// The upkeep tick's part: while ready, keeps the credentials fresh (every 30 minutes, and
    /// sooner once less than 10 minutes are left on the token); otherwise forgets them and the
    /// balance.
    fn whimbrel_upkeep(&self, ready: bool) {
        if !ready {
            self.whimbrel.clear();
            *self.ai_balance.lock().unwrap() = None;
            return;
        }
        if self.whimbrel.needs_background_refresh(Instant::now(), now_ms()) {
            if let Err(e) = self.refresh_whimbrel_credentials(crate::whimbrel_ai::BACKGROUND_MIN_VALIDITY) {
                tracing::warn!(error = %e, "could not refresh the Whimbrel AI credentials");
            }
        }
        // The model list once per stretch of being ready; a failed read tries again next tick.
        if self.whimbrel.models().is_none() {
            if let Err(e) = self.refresh_ai_models() {
                tracing::info!(error = %e, "Whimbrel AI's model list wasn't read; the built-in list stands");
            }
        }
    }

    /// Reads Whimbrel AI's model list (`/v1/ai/models`). A server that predates the route (404)
    /// counts as read, leaving the built-in list; any other failure keeps the last list.
    pub fn refresh_ai_models(&self) -> Result<(), String> {
        if self.ready_credentials().is_none() {
            return Ok(());
        }
        let id_token = self.fresh_id_token()?;
        let models = match self.worker()?.ai_models(&id_token, &self.identity().device_id) {
            Ok(models) => models,
            Err(en::WorkerError::Http { status: 404, .. }) => Vec::new(),
            Err(e) => return Err(en::user_message_in(&e, &crate::l10n::ui_language())),
        };
        if self.ready_credentials().is_some() {
            self.whimbrel.store_models(models);
        }
        Ok(())
    }

    /// What the Whimbrel AI picker offers: the server's list once read, else the built-in one.
    pub fn whimbrel_models(&self) -> Vec<String> {
        crate::whimbrel_ai::offered_in(Some(&self.whimbrel))
    }

    /// Before an Ask that Whimbrel AI may answer: refreshes the credentials when none are cached
    /// or 5 minutes or less are left. A failure keeps what is cached; core then leaves Whimbrel AI
    /// out, or the server's 401 falls through.
    pub fn whimbrel_before_ask(&self) {
        if self.ready_credentials().is_some() && self.whimbrel.needs_ask_refresh(now_ms()) {
            if let Err(e) = self.refresh_whimbrel_credentials(crate::whimbrel_ai::ASK_MIN_VALIDITY) {
                tracing::warn!(error = %e, "could not refresh the Whimbrel AI credentials before a question");
            }
        }
    }

    /// Reads an ID token with more than `min_validity` left (refreshing the stored tokens when not)
    /// and caches it with this PC's device key. Only while ready.
    pub fn refresh_whimbrel_credentials(&self, min_validity: Duration) -> Result<(), String> {
        if self.ready_credentials().is_none() {
            return Ok(());
        }
        let id_token = self.id_token_good_for(min_validity)?;
        // Signed out while the token was being read.
        if self.ready_credentials().is_none() {
            return Ok(());
        }
        let credentials = crate::whimbrel_ai::Credentials { id_token, device_key: self.identity().device_id.clone() };
        self.whimbrel.store(credentials, Instant::now());
        Ok(())
    }

    /// `fresh_id_token`, but judged by the ID token's own `exp` with `min_validity` to spare: the
    /// stored tokens' expiry is the access token's, and Whimbrel AI holds the ID token a while.
    fn id_token_good_for(&self, min_validity: Duration) -> Result<String, String> {
        let config = self.config.as_ref().map_err(Clone::clone)?;
        let stored = self.load_tokens()?.ok_or_else(|| tr("Not signed in to Google.", &[]))?;
        let now = now_ms();
        if let Some(id_token) = stored.id_token.as_deref().filter(|t| crate::whimbrel_ai::token_good_for(t, min_validity, now)) {
            return Ok(id_token.to_string());
        }
        let refreshed = oauth::refresh_stored(&config.google_provider(), &stored, now).map_err(|e| oauth_message(&e))?;
        self.save_tokens(&refreshed)?;
        refreshed.id_token.ok_or_else(|| tr("Google didn't return an ID token.", &[]))
    }

    /// Whether this session's plan read says Plus; None before a read.
    pub fn plan_is_plus(&self) -> Option<bool> {
        self.plan.lock().unwrap().as_ref().map(crate::syncing::billing::is_plus)
    }

    /// The Whimbrel AI card.
    pub fn whimbrel_ai_view(&self) -> crate::syncing::billing::WhimbrelAiView {
        let renews = self.plan.lock().unwrap().as_ref().and_then(|p| p.renews);
        crate::syncing::billing::WhimbrelAiView::new(self.ready_credentials().is_some(), self.ai_balance.lock().unwrap().as_ref(), renews)
    }

    /// Reads the credit balance. A failed read keeps the last one.
    pub fn refresh_ai_balance(&self) -> Result<(), String> {
        if self.ready_credentials().is_none() {
            return Ok(());
        }
        let id_token = self.fresh_id_token()?;
        let balance = self
            .worker()?
            .ai_balance(&id_token, &self.identity().device_id)
            .map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))?;
        if self.ready_credentials().is_some() {
            if let Some(tier) = balance.plan_tier.as_deref() {
                crate::syncing::billing::plus_flag::set(tier == "plus");
            }
            *self.ai_balance.lock().unwrap() = Some(balance);
        }
        Ok(())
    }

    /// Add $10 or Add $25: opens Stripe Checkout for the pack in the browser, then watches the
    /// balance as Upgrade watches the plan. The error is the line under the buttons.
    pub fn buy_ai_credit(self: &Arc<Self>, pack: &str) -> Result<(), String> {
        let pack = crate::syncing::billing::ai_pack(pack).ok_or_else(|| format!("unknown credit pack {pack:?}"))?;
        let id_token = self.fresh_id_token()?;
        let url = self
            .worker()?
            .ai_checkout(&id_token, &self.identity().device_id, pack)
            .map_err(|e| crate::syncing::billing::ai_checkout_failure(&e))?;
        (self.open_url)(&url)?;
        self.start_ai_balance_poll();
        Ok(())
    }

    /// After Checkout opens: reads the balance every `PLAN_POLL_EVERY` for up to `PLAN_POLL_FOR`,
    /// stopping once the purchase shows (`purchase_landed`).
    fn start_ai_balance_poll(self: &Arc<Self>) {
        use crate::syncing::billing::{purchase_landed, PLAN_POLL_EVERY, PLAN_POLL_FOR};
        let generation = self.ai_poll.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        let every = if self.poll_base < Duration::from_secs(1) { self.poll_base } else { PLAN_POLL_EVERY };
        std::thread::spawn(move || {
            if me.ai_balance.lock().unwrap().is_none() {
                let _ = me.refresh_ai_balance();
            }
            let start = me.ai_balance.lock().unwrap().clone();
            let deadline = Instant::now() + PLAN_POLL_FOR;
            while Instant::now() < deadline {
                std::thread::sleep(every);
                if me.ai_poll.load(Ordering::SeqCst) != generation || me.ready_credentials().is_none() {
                    return;
                }
                if me.refresh_ai_balance().is_err() {
                    continue;
                }
                if me.ai_balance.lock().unwrap().as_ref().is_some_and(|now| purchase_landed(start.as_ref(), now)) {
                    return;
                }
            }
        });
    }

    /// Fetches the account's devices, refreshing the Library's peer names.
    pub fn refresh_devices(&self) -> Result<Vec<DeviceView>, String> {
        let id_token = self.fresh_id_token()?;
        let records = self.worker()?.list_devices(&id_token, &self.identity().device_id).map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))?;
        *self.device_names.write().unwrap() = DeviceLabeler::names_from_records(&records);
        *self.last_devices.lock().unwrap() = Some(Instant::now());
        let views = device_views(&records, &self.identity().device_id);
        *self.devices.lock().unwrap() = records;
        Ok(views)
    }

    /// The devices as of the last fetch (launch, every 10 minutes, and any approve, revoke or rename).
    /// Empty until the first fetch, which callers must read as "not known yet", never as "none approved".
    pub fn cached_devices(&self) -> Vec<DeviceView> {
        device_views(&self.devices.lock().unwrap(), &self.identity().device_id)
    }

    pub fn set_device_name(&self, name: &str) -> Result<Vec<DeviceView>, String> {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 64 {
            return Err("A device name is 1 to 64 characters.".into());
        }
        let id_token = self.fresh_id_token()?;
        self.worker()?.set_device_name(&id_token, &self.identity().device_id, name).map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))?;
        self.refresh_devices()
    }

    /// Approve (or Re-send Key to) another device: wraps the group key for it.
    pub fn approve(&self, target_id: &str) -> Result<Vec<DeviceView>, String> {
        let target = self.find_device(target_id)?;
        let key = keys::load_group_key(&*self.secrets)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| tr("This PC doesn't hold the account key yet, so it can't approve other devices.", &[]))?;
        let wrapped = keys::wrap_for(&self.identity().keypair(), &target.public_key, &key)
            .ok_or_else(|| tr("That device's public key is malformed.", &[]))?;
        let id_token = self.fresh_id_token()?;
        self.worker()?.approve_device(&id_token, &self.identity().device_id, &target.id, &wrapped).map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))?;
        self.refresh_devices()
    }

    /// Settings → Sync & Devices → "Add Whimbrel Cloud": registers the cloud runner whose public key
    /// `whimbrel-cloud-runner init` printed, approved by this PC with its own key and the group key (the
    /// sources `approve` uses). On success, the values the runner's host needs; the bundle is never logged
    /// or kept here. A 403 or 409 here never changes the sync status.
    pub fn register_runner(&self, runner_public_key: &str) -> RunnerRegistration {
        use base64::{engine::general_purpose::STANDARD, Engine as _};
        if self.ready_credentials().is_none() {
            return RunnerRegistration::SyncOff;
        }
        let Some(runner_key) = STANDARD.decode(runner_public_key.trim()).ok().filter(|k| k.len() == 32) else {
            return RunnerRegistration::NotAKey;
        };
        let group_key = match keys::load_group_key(&*self.secrets) {
            Ok(Some(key)) => key,
            Ok(None) => {
                return RunnerRegistration::Failed { message: tr("This PC doesn't hold the account key yet, so it can't approve other devices.", &[]) }
            }
            Err(e) => return RunnerRegistration::Failed { message: e.to_string() },
        };
        let worker_url = match &self.config {
            Ok(c) => c.worker_base_url.clone(),
            Err(e) => return RunnerRegistration::Failed { message: e.clone() },
        };
        let id_token = match self.fresh_id_token() {
            Ok(token) => token,
            Err(message) => return RunnerRegistration::Failed { message },
        };
        let worker = match self.worker() {
            Ok(w) => w,
            Err(message) => return RunnerRegistration::Failed { message },
        };
        let me = self.identity().keypair();
        match worker.register_runner(&id_token, &runner_key, RUNNER_NAME, &me, &group_key) {
            Ok(bundle) => {
                if let Err(e) = self.refresh_devices() {
                    tracing::warn!(error = %e, "the device list after adding Whimbrel Cloud didn't load");
                }
                RunnerRegistration::Added {
                    provision_bundle: STANDARD.encode(&bundle),
                    approver_public_key: STANDARD.encode(me.public_key_bytes()),
                    worker_url,
                }
            }
            Err(e) => registration_error(&e),
        }
    }

    /// Revoke a device. The Worker then rotates every device's token, so all devices
    /// re-authenticate (the UI says so before confirming).
    pub fn revoke(&self, target_id: &str) -> Result<Vec<DeviceView>, String> {
        let target = self.find_device(target_id)?;
        let id_token = self.fresh_id_token()?;
        self.worker()?.revoke_device(&id_token, &self.identity().device_id, &target.id).map_err(|e| en::user_message_in(&e, &crate::l10n::ui_language()))?;
        self.refresh_devices()
    }

    fn find_device(&self, id: &str) -> Result<DeviceRecord, String> {
        if let Some(d) = self.devices.lock().unwrap().iter().find(|d| d.id == id).cloned() {
            return Ok(d);
        }
        self.refresh_devices()?;
        self.devices.lock().unwrap().iter().find(|d| d.id == id).cloned().ok_or_else(|| tr("That device is no longer on this account.", &[]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;
    use crate::syncing::config;
    use crate::syncing::enrollment::tests::{device, FakeWorker};
    use api::sync_ops::enrollment::GoogleAuthResult;
    use base64::engine::general_purpose::STANDARD;
    use base64::Engine as _;

    fn test_config() -> Result<SyncConfig, String> {
        config::parse("sync_worker_base_url = \"https://w.test\"\ngoogle_oauth_client_id = \"i\"\ngoogle_oauth_client_secret = \"s\"")
    }

    /// A controller over the fake Worker, already holding fresh Google tokens.
    fn controller(worker: FakeWorker, secrets: Arc<MemorySecrets>) -> SyncController {
        let identity = DeviceIdentity::load_or_create(&*secrets).unwrap().0;
        let tokens = StoredTokens {
            access_token: "a".into(),
            refresh_token: "r".into(),
            id_token: Some("id".into()),
            expires_at_unix_ms: i64::MAX / 2,
            granted_scope: None,
        };
        secrets.set_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC, &serde_json::to_string(&tokens).unwrap()).unwrap();
        SyncController::build(
            test_config(),
            secrets,
            identity,
            Some(Box::new(worker)),
            Arc::new(RwLock::new(HashMap::new())),
            Duration::from_millis(10),
            Box::new(|_| Ok(())),
        )
    }

    fn approved() -> Result<GoogleAuthResult, WorkerError> {
        Ok(GoogleAuthResult::Approved { turso_token: "tok".into(), turso_database_url: "libsql://db".into(), wrapped_group_key: None })
    }

    #[test]
    fn views_never_show_credentials_and_explain_each_wait() {
        let (state, message) = view_of(None, &SyncStatus::Ready { turso_token: "SECRET".into(), turso_database_url: "libsql://x".into() });
        assert_eq!((state, message), (SyncState::Ready, None));
        assert!(view_of(None, &SyncStatus::WaitingForApproval).1.unwrap().contains("approve this PC"));
        assert!(view_of(None, &SyncStatus::WaitingForGroupKey).1.unwrap().contains("Re-send Key"));
        // Open sign-in's free-plan limit and the Worker's rate limit show as errors until the Windows screens land.
        let (state, message) = view_of(None, &SyncStatus::DeviceLimit { kind: "computer".into(), holders: vec![] });
        assert_eq!(state, SyncState::Error);
        assert!(message.unwrap().contains("one computer and one phone"));
        assert_eq!(view_of(None, &SyncStatus::RateLimited), (SyncState::Error, Some(tr("Too many attempts. Try again later.", &[]))));
        assert_eq!(view_of(Some("not configured"), &SyncStatus::NotSignedIn).0, SyncState::NotConfigured);
    }

    fn view_when(c: &SyncController, what: impl Fn(&SyncView) -> bool) -> SyncView {
        for _ in 0..300 {
            let v = c.view();
            if what(&v) {
                return v;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        c.view()
    }

    /// A Ready controller holding a group key, with a push-cursor reset that records its calls.
    fn ready_to_delete(worker: FakeWorker) -> (SyncController, Arc<MemorySecrets>, Arc<Mutex<u32>>) {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(worker, secrets.clone());
        *c.status.lock().unwrap() = SyncStatus::Ready { turso_token: "tok".into(), turso_database_url: "libsql://db".into() };
        secrets.set_string(crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY, "group").unwrap();
        let resets = Arc::new(Mutex::new(0));
        let r = resets.clone();
        c.set_cursor_reset(Box::new(move || {
            *r.lock().unwrap() += 1;
            true
        }));
        (c, secrets, resets)
    }

    /// A rejoin step that records its calls and answers `ok`.
    fn counting_rejoin(c: &SyncController, ok: bool) -> Arc<Mutex<u32>> {
        let calls = Arc::new(Mutex::new(0));
        let n = calls.clone();
        c.set_rejoin(Box::new(move || {
            *n.lock().unwrap() += 1;
            ok
        }));
        calls
    }

    #[test]
    fn the_first_database_seen_is_recorded_without_a_rejoin_and_a_different_one_rejoins_once() {
        let c = controller(FakeWorker::new(approved(), vec![]), Arc::new(MemorySecrets::default()));
        let calls = counting_rejoin(&c, true);
        assert!(c.rejoin_if_new_database("libsql://old"));
        assert!(c.rejoin_if_new_database("libsql://old"));
        assert_eq!(*calls.lock().unwrap(), 0);
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn a_rejoin_that_fails_is_not_recorded_so_it_runs_again() {
        let c = controller(FakeWorker::new(approved(), vec![]), Arc::new(MemorySecrets::default()));
        c.note_sync_database_if_unknown("libsql://old");
        let calls = counting_rejoin(&c, false);
        assert!(!c.rejoin_if_new_database("libsql://new"));
        assert!(!c.rejoin_if_new_database("libsql://new"));
        assert_eq!(*calls.lock().unwrap(), 2);
    }

    #[test]
    fn a_restore_does_not_overwrite_a_recorded_database() {
        let c = controller(FakeWorker::new(approved(), vec![]), Arc::new(MemorySecrets::default()));
        c.note_sync_database_if_unknown("libsql://old");
        c.note_sync_database_if_unknown("libsql://new");
        let calls = counting_rejoin(&c, true);
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert_eq!(*calls.lock().unwrap(), 1);
    }

    #[test]
    fn adopting_the_fresh_database_replaces_the_old_credentials_without_a_rejoin() {
        let c = controller(FakeWorker::new(approved(), vec![]), Arc::new(MemorySecrets::default()));
        c.note_sync_database_if_unknown("libsql://old");
        *c.status.lock().unwrap() = SyncStatus::Ready { turso_token: "old".into(), turso_database_url: "libsql://old".into() };
        let calls = counting_rejoin(&c, true);
        c.adopt_fresh_database("libsql://new", "new").unwrap();
        let ready = c.ready_credentials().unwrap();
        assert_eq!((ready.turso_database_url.as_str(), ready.turso_token.as_str()), ("libsql://new", "new"));
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[test]
    fn a_computer_that_asks_to_join_again_after_a_start_fresh_elsewhere_rejoins_before_it_is_ready() {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(FakeWorker::new(approved(), vec![]), secrets.clone());
        keys::save_group_key(&*secrets, &sync::GroupKey::generate()).unwrap();
        c.note_sync_database_if_unknown("libsql://old");
        let calls = counting_rejoin(&c, true);
        c.run_auth(c.generation.load(Ordering::SeqCst), true, true);
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(c.ready_credentials().unwrap().turso_database_url, "libsql://db");
    }

    #[test]
    fn a_start_fresh_request_id_is_a_uuid_kept_until_forgotten() {
        let c = controller(FakeWorker::new(approved(), vec![]), Arc::new(MemorySecrets::default()));
        let id = c.start_fresh_request_id().unwrap();
        assert_eq!(id.len(), 36);
        assert_eq!(id.as_bytes()[14], b'4');
        assert_eq!(c.start_fresh_request_id().unwrap(), id);
        c.forget_start_fresh_request();
        assert_ne!(c.start_fresh_request_id().unwrap(), id);
    }

    #[test]
    fn a_restore_over_a_library_rotates_the_identity_the_controller_speaks_as_and_a_refused_enrolment_rolls_it_back() {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(FakeWorker::new(approved(), vec![]), secrets.clone());
        let old = c.identity().device_id.clone();
        c.rotate_identity_for_restore().unwrap();
        let new = c.identity().device_id.clone();
        assert_ne!(old, new);
        assert_eq!(c.identity().keypair().public_key_bytes().len(), 32);
        c.rollback_identity_for_restore().unwrap();
        assert_eq!(c.identity().device_id, old);
        assert_eq!(crate::identity::previous_device_id(&*secrets).unwrap(), None);
    }

    fn held(secrets: &MemorySecrets, service: &str, account: &str) -> bool {
        secrets.get_string(service, account).unwrap().is_some()
    }

    fn gone_cleanly(c: &SyncController, secrets: &MemorySecrets, resets: &Mutex<u32>) {
        assert!(!held(secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY), "the group key goes");
        assert!(!held(secrets, GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC), "the sync sign-in goes");
        assert!(held(secrets, crate::secrets::SYNC_SERVICE, accounts::DEVICE_SECRET_KEY), "this PC's keypair stays");
        assert!(!c.delete_pending(), "settled");
        assert_eq!(*resets.lock().unwrap(), 1, "the push cursor goes back to 0");
        assert!(c.ready_credentials().is_none());
    }

    fn untouched(c: &SyncController, secrets: &MemorySecrets, resets: &Mutex<u32>) {
        assert!(held(secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY) && held(secrets, GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC));
        assert!(!c.delete_pending());
        assert_eq!(*resets.lock().unwrap(), 0);
        assert!(c.ready_credentials().is_some(), "still syncing");
    }

    #[test]
    fn a_deleted_sync_account_drops_the_group_key_and_sign_in_but_keeps_the_keypair() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        c.delete_account().unwrap();
        assert_eq!(*worker.delete_calls.lock().unwrap(), 1);
        gone_cleanly(&c, &secrets, &resets);
    }

    #[test]
    fn the_first_sign_in_to_an_account_made_after_a_delete_sends_the_library_again() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (c, secrets, _resets) = ready_to_delete(worker);
        c.record_sync_database("libsql://old").unwrap();
        let calls = counting_rejoin(&c, true);
        c.delete_account().unwrap();
        assert_eq!(*calls.lock().unwrap(), 0, "there is no account to send to yet");
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert!(c.rejoin_if_new_database("libsql://new"));
        assert_eq!(*calls.lock().unwrap(), 1);
        assert_eq!(secrets.get_string(crate::secrets::SYNC_SERVICE, accounts::SYNC_DATABASE_URL).unwrap().as_deref(), Some("libsql://new"));
    }

    #[test]
    fn a_restore_after_a_deleted_account_records_its_own_database_and_does_not_rejoin() {
        let (c, _secrets, _resets) = ready_to_delete(FakeWorker::new(approved(), vec![]));
        let calls = counting_rejoin(&c, true);
        c.delete_account().unwrap();
        c.note_sync_database_if_unknown("libsql://restored");
        assert!(c.rejoin_if_new_database("libsql://restored"));
        assert_eq!(*calls.lock().unwrap(), 0);
    }

    #[test]
    fn a_refused_sync_account_delete_changes_nothing() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Http { status: 403, body: r#"{"error":"email not allowed"}"#.into() });
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        assert!(c.delete_account().is_err());
        assert_eq!(*worker.list_calls.lock().unwrap(), 0, "a definite refusal is not probed");
        untouched(&c, &secrets, &resets);
    }

    #[test]
    fn a_lost_reply_with_the_account_still_there_says_it_was_not_deleted() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Network);
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        let e = c.delete_account().unwrap_err();
        assert!(e.contains("wasn't deleted"), "{e}");
        assert_eq!(*worker.list_calls.lock().unwrap(), 1, "settled by listing the devices");
        untouched(&c, &secrets, &resets);
    }

    #[test]
    fn a_lost_reply_answered_by_a_403_means_the_account_is_gone() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Http { status: 502, body: "bad gateway".into() });
        *worker.devices_error.lock().unwrap() = Some(WorkerError::Http { status: 403, body: r#"{"error":"device not approved"}"#.into() });
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        c.delete_account().unwrap();
        gone_cleanly(&c, &secrets, &resets);
    }

    #[test]
    fn a_503_account_deleting_means_try_again_later() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Http { status: 503, body: r#"{"error":"account_deleting"}"#.into() });
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        let e = c.delete_account().unwrap_err();
        assert!(e.contains("already being deleted"), "{e}");
        assert_eq!(*worker.list_calls.lock().unwrap(), 0);
        untouched(&c, &secrets, &resets);
        assert!(!delete_may_have_succeeded(&WorkerError::Http { status: 503, body: "account_deleting".into() }));
        assert!(delete_may_have_succeeded(&WorkerError::Http { status: 503, body: "overloaded".into() }));
        assert!(delete_may_have_succeeded(&WorkerError::MalformedResponse) && !delete_may_have_succeeded(&WorkerError::Http { status: 400, body: String::new() }));
    }

    #[test]
    fn an_unsettled_delete_keeps_sync_from_signing_in_on_the_old_key() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Network);
        *worker.devices_error.lock().unwrap() = Some(WorkerError::Network);
        let (c, secrets, _resets) = ready_to_delete(worker.clone());
        assert!(c.delete_account().unwrap_err().contains("couldn't confirm"));
        assert!(c.delete_pending(), "the outcome isn't known: the flag stays");
        assert!(held(&secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY), "nothing is cleared on a guess");
        // A later sign-in probes first and stops while it still can't tell.
        *c.status.lock().unwrap() = SyncStatus::NotSignedIn;
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        assert!(matches!(*c.status.lock().unwrap(), SyncStatus::Error { .. }), "{}", *c.status.lock().unwrap());
        // Once the Worker answers that the account is gone, the cleanup runs and nothing authenticates.
        *worker.devices_error.lock().unwrap() = Some(WorkerError::Http { status: 403, body: "device not approved".into() });
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        assert!(!c.delete_pending() && !held(&secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY));
        assert!(c.ready_credentials().is_none(), "no new account was made on the old key");
    }

    /// The Mac's `deleteInFlight`: while the delete call is out, nothing else may probe (which
    /// would clear the pending flag on an "exists" read before the delete lands) or authenticate
    /// (which could make a new account on the old key once it has).
    #[test]
    fn a_delete_in_flight_keeps_every_auth_path_from_probing_or_signing_in() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (c, secrets, _resets) = ready_to_delete(worker.clone());
        let c = Arc::new(c);
        // Holding the fake's answer blocks `delete_account` inside the Worker call.
        let gate = worker.delete.lock().unwrap();
        let deleting = {
            let c = c.clone();
            std::thread::spawn(move || c.delete_account())
        };
        let started = Instant::now();
        while *worker.delete_calls.lock().unwrap() == 0 {
            assert!(started.elapsed() < Duration::from_secs(5), "the delete never reached the Worker");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The upkeep tick's re-auth, the launch resume and a content-sync failure's reauth_now.
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        c.reauth_now();
        std::thread::sleep(Duration::from_millis(200));
        let (probes, auths, pending) = (*worker.list_calls.lock().unwrap(), *worker.auth_calls.lock().unwrap(), c.delete_pending());
        drop(gate);
        deleting.join().unwrap().unwrap();
        assert_eq!(probes, 0, "nothing probed while the delete was out");
        assert_eq!(auths, 0, "nothing authenticated while the delete was out");
        assert!(pending, "only the delete itself settles its flag");
        assert!(!held(&secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY));
        assert!(!c.delete_in_flight.load(Ordering::SeqCst), "the delete clears its own guard");
        assert_eq!(*worker.auth_calls.lock().unwrap(), 0, "no new account on the old key");
        // A refused delete clears it too, and a second delete while one is out is turned away.
        *worker.delete.lock().unwrap() = Err(WorkerError::Http { status: 400, body: String::new() });
        secrets.set_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC, &secrets_tokens()).unwrap();
        *c.status.lock().unwrap() = SyncStatus::Ready { turso_token: "tok".into(), turso_database_url: "libsql://db".into() };
        assert!(c.delete_account().is_err());
        assert!(!c.delete_in_flight.load(Ordering::SeqCst));
        c.delete_in_flight.store(true, Ordering::SeqCst);
        assert!(c.delete_account().unwrap_err().contains("already being deleted"));
        assert!(c.delete_in_flight.load(Ordering::SeqCst), "a turned-away second call leaves the first one's guard alone");
    }

    fn wait_until(what: &str, done: impl Fn() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(5), "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// A loop already inside `auth_once` when the delete starts (the upkeep re-auth while Ready):
    /// its authenticate call could land after the delete and make a new account on the old key,
    /// so the delete waits for that pass to end before it calls the Worker.
    #[test]
    fn a_delete_waits_for_an_auth_pass_already_under_way() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        let c = Arc::new(c);
        // Holding the fake's answer blocks the loop inside its authenticate call.
        let gate = worker.auth.lock().unwrap();
        let looping = {
            let c = c.clone();
            std::thread::spawn(move || c.auth_loop(c.generation.load(Ordering::SeqCst)))
        };
        wait_until("the loop never reached authenticate", || *worker.auth_calls.lock().unwrap() == 1);
        let deleting = {
            let c = c.clone();
            std::thread::spawn(move || c.delete_account())
        };
        std::thread::sleep(Duration::from_millis(300));
        let early = *worker.delete_calls.lock().unwrap();
        drop(gate);
        looping.join().unwrap();
        deleting.join().unwrap().unwrap();
        assert_eq!(early, 0, "the delete waited for the auth pass already under way");
        assert_eq!(*worker.delete_calls.lock().unwrap(), 1);
        assert_eq!(*worker.auth_calls.lock().unwrap(), 1, "nothing authenticated after the delete");
        gone_cleanly(&c, &secrets, &resets);
    }

    /// A pass that doesn't end within the bound: the delete gives up before the Worker call, says
    /// so truthfully, and leaves its guard and the pending flag clear.
    #[test]
    fn a_delete_gives_up_when_an_auth_pass_does_not_end_in_time() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (mut c, secrets, resets) = ready_to_delete(worker.clone());
        c.delete_wait = Duration::from_millis(100);
        c.polling.store(true, Ordering::SeqCst); // a pass stuck in its Worker call
        let e = c.delete_account().unwrap_err();
        assert!(e.contains("Sync is busy"), "{e}");
        assert_eq!(*worker.delete_calls.lock().unwrap(), 0, "the Worker was never asked");
        assert!(!c.delete_in_flight.load(Ordering::SeqCst), "the guard clears");
        c.polling.store(false, Ordering::SeqCst);
        untouched(&c, &secrets, &resets);
    }

    /// A cancel while a pending delete is being settled wins: the settle's "couldn't confirm"
    /// error doesn't overwrite it (`apply_current`, as every other loop result).
    #[test]
    fn a_cancel_during_a_pending_delete_settle_is_not_overwritten() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.devices_error.lock().unwrap() = Some(WorkerError::Network);
        let (c, _secrets, _resets) = ready_to_delete(worker.clone());
        c.set_delete_pending(true).unwrap();
        *c.status.lock().unwrap() = SyncStatus::SigningIn;
        let c = Arc::new(c);
        // Holding the canned error blocks the settle's device read.
        let gate = worker.devices_error.lock().unwrap();
        let looping = {
            let c = c.clone();
            std::thread::spawn(move || c.auth_loop(c.generation.load(Ordering::SeqCst)))
        };
        wait_until("the settle never asked the Worker", || *worker.list_calls.lock().unwrap() == 1);
        c.cancel_sign_in();
        let cancelled = c.status.lock().unwrap().clone();
        drop(gate);
        looping.join().unwrap();
        assert!(!matches!(*c.status.lock().unwrap(), SyncStatus::Error { .. }), "{}", *c.status.lock().unwrap());
        assert_eq!(*c.status.lock().unwrap(), cancelled);
        assert!(c.delete_pending(), "still unknown: the flag stays");
    }

    /// Stored sync tokens that need no refresh.
    fn secrets_tokens() -> String {
        serde_json::to_string(&StoredTokens { access_token: "a".into(), refresh_token: "r".into(), id_token: Some("id".into()), expires_at_unix_ms: i64::MAX / 2, granted_scope: None }).unwrap()
    }

    /// Enable Sync after a delete whose reply was lost (the Mac's `keepSignIn: true`): the probe
    /// finds the account gone, the old group key goes, and the sign-in just made stays and enrols.
    #[test]
    fn a_deleted_account_signs_out_and_drops_the_key_but_nothing_else() {
        let worker = FakeWorker::new(Err(WorkerError::Http { status: 403, body: r#"{"error":"account_deleted"}"#.into() }), vec![]);
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        c.auth_loop_with(c.generation.load(Ordering::SeqCst), false);
        assert!(!held(&secrets, GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC));
        assert!(!held(&secrets, crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY));
        assert_eq!(*resets.lock().unwrap(), 1);
        assert_eq!(*worker.fresh_calls.lock().unwrap(), 0, "a renewal never starts fresh");
        assert!(c.view().message.is_some_and(|m| m == "Your sync account was deleted from another device."), "{}", *c.status.lock().unwrap());
    }

    #[test]
    fn only_enable_sync_asks_to_start_fresh() {
        let worker = FakeWorker::new(approved(), vec![]);
        let (c, _secrets, _resets) = ready_to_delete(worker.clone());
        c.auth_loop_with(c.generation.load(Ordering::SeqCst), true);
        assert_eq!(*worker.fresh_calls.lock().unwrap(), 1);
        c.auth_loop_with(c.generation.load(Ordering::SeqCst), false);
        assert_eq!(*worker.fresh_calls.lock().unwrap(), 1);
    }

    #[test]
    fn enable_sync_after_a_gone_delete_keeps_its_new_sign_in_and_enrols() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.devices_error_once.lock().unwrap() = Some(WorkerError::Http { status: 403, body: "device not approved".into() });
        let (c, secrets, resets) = ready_to_delete(worker.clone());
        c.set_delete_pending(true).unwrap();
        *c.status.lock().unwrap() = SyncStatus::SigningIn;
        c.auth_loop_with(c.generation.load(Ordering::SeqCst), true);
        assert!(!c.delete_pending());
        assert_eq!(*resets.lock().unwrap(), 1, "the push cursor goes back to 0");
        assert!(held(&secrets, GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC), "the fresh sign-in stays");
        assert_eq!(*worker.auth_calls.lock().unwrap(), 1, "and enrolment carries on");
        assert!(c.ready_credentials().is_some(), "{}", *c.status.lock().unwrap());
        let key = secrets.get_string(crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY).unwrap();
        assert!(key.is_some_and(|k| k != "group"), "a new group key, never the old one");
    }

    /// The Mac sets an error status when a delete's outcome can't be known: content sync stops
    /// and Settings doesn't show sync as on.
    #[test]
    fn an_unknown_delete_outcome_stops_sync_with_an_error() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.delete.lock().unwrap() = Err(WorkerError::Network);
        *worker.devices_error.lock().unwrap() = Some(WorkerError::Network);
        let (c, _secrets, _resets) = ready_to_delete(worker.clone());
        assert!(c.delete_account().is_err());
        assert!(matches!(*c.status.lock().unwrap(), SyncStatus::Error { .. }), "{}", *c.status.lock().unwrap());
        assert!(c.ready_credentials().is_none(), "content sync stops");
        assert_eq!(c.view().state, SyncState::Error);
    }

    fn revoked() -> Result<GoogleAuthResult, WorkerError> {
        Err(WorkerError::Http { status: 403, body: r#"{"error":"device revoked"}"#.into() })
    }

    const REMOVED: &str = "This PC was removed from sync on another device. Ask to join again, then approve this PC on one of your other devices.";
    const REFUSED: &str = "The sync server didn't take the request yet. Try again later.";

    #[test]
    fn a_removed_pc_says_so_and_still_does_after_a_restart() {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(FakeWorker::new(revoked(), vec![]), secrets.clone());
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        let view = c.view();
        assert!(view.removed);
        assert_eq!(view.message.as_deref(), Some(REMOVED));
        assert_eq!(view.join_error, None, "nothing was asked yet");
        assert!(controller(FakeWorker::new(revoked(), vec![]), secrets).view().removed);
    }

    #[test]
    fn a_refused_request_to_join_says_the_server_did_not_take_it() {
        let worker = FakeWorker::new(revoked(), vec![]);
        let c = controller(worker.clone(), Arc::new(MemorySecrets::default()));
        c.auth_loop_join(c.generation.load(Ordering::SeqCst));
        assert_eq!(*worker.join_calls.lock().unwrap(), 1);
        assert_eq!(c.view().join_error.as_deref(), Some(REFUSED));
        assert!(c.view().removed);
        // A retry, a renewal and Enable Sync never ask, and the refusal stays on screen.
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        c.auth_loop_with(c.generation.load(Ordering::SeqCst), true);
        assert_eq!(*worker.join_calls.lock().unwrap(), 1);
        assert_eq!(c.view().join_error.as_deref(), Some(REFUSED));
    }

    #[test]
    fn asking_to_join_is_sent_once_and_then_waits_for_approval() {
        let worker = FakeWorker::new(revoked(), vec![]);
        let c = Arc::new(controller(worker.clone(), Arc::new(MemorySecrets::default())));
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        *worker.auth.lock().unwrap() = Ok(GoogleAuthResult::Pending);
        let generation = c.generation.load(Ordering::SeqCst);
        let looping = c.clone();
        let poll = std::thread::spawn(move || looping.auth_loop_join(generation));
        let deadline = Instant::now() + Duration::from_secs(5);
        while *worker.auth_calls.lock().unwrap() < 4 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let view = c.view();
        c.cancel_sign_in();
        poll.join().unwrap();
        assert_eq!(view.state, SyncState::WaitingForApproval);
        assert!(!view.removed, "the request is in, so it is no longer only removed");
        assert_eq!(*worker.join_calls.lock().unwrap(), 1, "polls do not ask again");
    }

    #[test]
    fn an_approved_request_clears_the_removed_state() {
        let worker = FakeWorker::new(revoked(), vec![]);
        let c = controller(worker.clone(), Arc::new(MemorySecrets::default()));
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        *worker.auth.lock().unwrap() = approved();
        c.auth_loop_join(c.generation.load(Ordering::SeqCst));
        let view = c.view();
        assert_eq!(view.state, SyncState::Ready);
        assert!(!view.removed);
        assert_eq!(view.join_error, None);
    }

    fn plan(name: &str, billing: bool) -> api::sync_ops::enrollment::AccountPlan {
        api::sync_ops::enrollment::AccountPlan { plan: name.into(), until: None, interval: None, billing, renews: None, plan_tier: None, plus_available: false }
    }

    #[test]
    fn upgrading_at_the_device_limit_joins_once_the_plan_turns_cloud() {
        let worker = FakeWorker::new(Ok(GoogleAuthResult::DeviceLimit { kind: "computer".into(), devices: vec![] }), vec![]);
        let c = Arc::new(controller(worker.clone(), Arc::new(MemorySecrets::default())));
        c.check_again();
        let v = view_when(&c, |v| v.device_limit && v.plan.is_some());
        assert!(v.device_limit, "stopped at the limit");
        assert_eq!(v.plan.as_ref().map(|p| (p.plan.as_str(), p.billing)), Some(("free", true)), "the plan is read at the limit");

        c.upgrade("year").unwrap();
        assert_eq!(*worker.checkouts.lock().unwrap(), vec!["year".to_string()]);
        // Stripe finishes: the plan turns Cloud and the Worker now lets this PC in.
        *worker.plan.lock().unwrap() = Ok(plan("cloud", true));
        *worker.auth.lock().unwrap() = approved();
        let v = view_when(&c, |v| !v.device_limit);
        assert!(!v.device_limit, "the silent sign-in ran again once the plan turned Cloud");
        assert!(c.upgrade("week").is_err(), "only month and year");
    }

    #[test]
    fn billing_errors_refresh_the_plan_hide_billing_or_explain() {
        let worker = FakeWorker::new(approved(), vec![]);
        let c = Arc::new(controller(worker.clone(), Arc::new(MemorySecrets::default())));
        assert!(c.view().plan.is_none() && !c.view().plan_unknown);
        c.refresh_plan().unwrap();

        *worker.checkout.lock().unwrap() = Err(WorkerError::Http { status: 503, body: r#"{"error":"billing_unavailable"}"#.into() });
        c.upgrade("month").unwrap();
        assert!(!c.view().plan.unwrap().billing, "503 hides Upgrade and Manage");

        *worker.plan.lock().unwrap() = Ok(plan("cloud", true));
        *worker.checkout.lock().unwrap() = Err(WorkerError::Http { status: 409, body: r#"{"error":"already_cloud"}"#.into() });
        assert_eq!(c.upgrade("month"), Err("You already have a paid plan.".to_string()));
        assert_eq!(c.view().plan.unwrap().plan, "cloud", "409 re-reads the plan");

        *worker.checkout.lock().unwrap() = Err(WorkerError::Http { status: 502, body: "{}".into() });
        assert_eq!(c.manage_subscription(), Err("Couldn't reach Stripe. Try again in a minute.".to_string()));

        *worker.plan.lock().unwrap() = Err(WorkerError::Network);
        assert!(c.refresh_plan().is_err());
        assert_eq!(c.view().plan.unwrap().plan, "cloud", "a failed read keeps the last plan");
    }

    #[test]
    fn a_free_plan_with_plus_on_sale_checks_out_plus_and_cloud_otherwise() {
        let worker = FakeWorker::new(approved(), vec![]);
        let c = Arc::new(controller(worker.clone(), Arc::new(MemorySecrets::default())));
        let plus_on_sale = || api::sync_ops::enrollment::AccountPlan { plus_available: true, ..plan("free", true) };

        // First the stale `plus_available` (a failed checkout starts no plan poll): Plus says so and
        // reads the plan again, which hides the Plus buttons.
        *worker.plan.lock().unwrap() = Ok(plus_on_sale());
        c.refresh_plan().unwrap();
        assert!(c.view().plan.unwrap().plus_available);
        *worker.plan.lock().unwrap() = Ok(plan("free", true));
        *worker.checkout.lock().unwrap() = Err(WorkerError::Http { status: 503, body: r#"{"error":"billing_unavailable"}"#.into() });
        assert_eq!(c.upgrade("year"), Err("Plus isn't available yet. Try again later.".to_string()));
        assert!(!c.view().plan.unwrap().plus_available);

        // On sale again: Plus. The plan poll this starts reads the same plan, so it changes nothing.
        *worker.plan.lock().unwrap() = Ok(plus_on_sale());
        c.refresh_plan().unwrap();
        *worker.checkout.lock().unwrap() = Ok("https://checkout.stripe.test/s".into());
        c.upgrade("month").unwrap();

        // An older Worker (no `plus_available`): Cloud, with no `plan` key.
        *worker.plan.lock().unwrap() = Ok(plan("free", true));
        c.refresh_plan().unwrap();
        c.upgrade("month").unwrap();
        assert_eq!(*worker.checkouts.lock().unwrap(), vec!["year plus".to_string(), "month plus".to_string(), "month".to_string()]);
    }

    #[test]
    fn device_views_put_this_device_first() {
        let views = device_views(&[device("MAC", "approved"), device("ME", "pending")], "ME");
        assert_eq!(views.iter().map(|v| (v.public_key.as_str(), v.this_device)).collect::<Vec<_>>(), vec![("ME", true), ("MAC", false)]);
    }

    #[test]
    fn a_stopped_sync_is_tried_again_on_wake_and_every_half_hour() {
        let t = Instant::now();
        assert!(should_retry_stopped(true, false, None, t), "the first tick after it stops");
        assert!(!should_retry_stopped(true, false, Some(t), t + Duration::from_secs(29 * 60)));
        assert!(should_retry_stopped(true, false, Some(t), t + RETRY_STOPPED_EVERY));
        assert!(should_retry_stopped(true, true, Some(t), t + Duration::from_secs(60)), "waking tries at once");
        assert!(!should_retry_stopped(false, true, None, t), "a running or signed-out sync is left alone");
    }

    #[test]
    fn only_a_revoked_google_grant_stops_sync() {
        assert!(matches!(refresh_step_error(&OAuthError::TokenRefreshFailed), StepError::TokenTransient(_)), "Google out of reach retries");
        assert!(matches!(refresh_step_error(&OAuthError::RefreshTokenRevoked), StepError::Token(_)));
    }

    #[test]
    fn upkeep_is_due_on_schedule() {
        let t = Instant::now();
        assert!(is_due(None, REAUTH_EVERY, t));
        assert!(!is_due(Some(t), REAUTH_EVERY, t + Duration::from_secs(60)));
        assert!(is_due(Some(t), DEVICE_REFRESH_EVERY, t + DEVICE_REFRESH_EVERY));
    }

    #[test]
    fn only_https_urls_are_opened() {
        assert!(open_in_browser("file:///C:/Windows/System32/calc.exe").is_err());
        assert!(open_in_browser("http://accounts.google.com").is_err());
    }

    #[test]
    fn the_macs_handoff_reaches_ready_fills_peer_names_and_names_this_pc() {
        let secrets = Arc::new(MemorySecrets::default());
        let pc_key = DeviceIdentity::load_or_create(&*secrets).unwrap().0.device_id;
        // The Mac approves this PC and hands it the account key, wrapped for this PC.
        let mac = sync::DeviceKeypair::generate();
        let mac_pk = STANDARD.encode(mac.public_key_bytes());
        let account_key = sync::GroupKey::generate();
        let wrapped = keys::wrap_for(&mac, &pc_key, &account_key).unwrap();
        let mut mac_record = device(&mac_pk, "approved");
        mac_record.name = Some("MacBook Pro".into());
        let fake = FakeWorker::new(
            Ok(GoogleAuthResult::Approved { turso_token: "tok".into(), turso_database_url: "libsql://db".into(), wrapped_group_key: Some(wrapped) }),
            vec![device(&pc_key, "approved"), mac_record],
        );
        let c = controller(fake.clone(), secrets.clone());
        c.auth_loop(c.generation.load(Ordering::SeqCst));

        assert_eq!(c.view().state, SyncState::Ready);
        assert!(c.ready_credentials().is_some());
        assert_eq!(keys::load_group_key(&*secrets).unwrap().unwrap().to_bytes(), account_key.to_bytes(), "the Mac's key, not a new one");
        assert_eq!(c.device_names.read().unwrap().get(&mac_pk).map(String::as_str), Some("MacBook Pro"), "the Library can label Mac rows");
        assert_eq!(*fake.names.lock().unwrap(), vec![computer_name()], "an unnamed PC names itself once");
    }

    #[test]
    fn approved_without_a_handoff_waits_for_the_key_instead_of_inventing_one() {
        let secrets = Arc::new(MemorySecrets::default());
        let pc_key = DeviceIdentity::load_or_create(&*secrets).unwrap().0.device_id;
        let fake = FakeWorker::new(approved(), vec![device(&pc_key, "approved"), device("MacPublicKey", "approved")]);
        let c = controller(fake, secrets.clone());
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        assert_eq!(c.view().state, SyncState::WaitingForGroupKey);
        assert!(c.view().message.unwrap().contains("Re-send Key"));
        assert!(keys::load_group_key(&*secrets).unwrap().is_none());
    }

    #[test]
    fn the_first_device_generates_a_key_and_pushes_its_computer_name() {
        let secrets = Arc::new(MemorySecrets::default());
        let pc_key = DeviceIdentity::load_or_create(&*secrets).unwrap().0.device_id;
        let c = controller(FakeWorker::new(approved(), vec![device(&pc_key, "approved")]), secrets.clone());
        c.auth_loop(c.generation.load(Ordering::SeqCst));
        assert_eq!(c.view().state, SyncState::Ready);
        assert!(keys::load_group_key(&*secrets).unwrap().is_some());
    }

    /// Waits up to 2 s for the controller to reach `state`.
    fn wait_for(c: &SyncController, state: SyncState) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if c.view().state == state {
                return true;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        false
    }

    #[test]
    fn a_pending_device_keeps_polling_until_the_mac_approves_it() {
        let secrets = Arc::new(MemorySecrets::default());
        let pc_key = DeviceIdentity::load_or_create(&*secrets).unwrap().0.device_id;
        let fake = FakeWorker::new(Ok(GoogleAuthResult::Pending), vec![device(&pc_key, "approved")]);
        let c = Arc::new(controller(fake.clone(), secrets));
        c.check_again();
        assert!(wait_for(&c, SyncState::WaitingForApproval));

        // The Mac approves this PC; the next poll picks it up.
        *fake.auth.lock().unwrap() = approved();
        assert!(wait_for(&c, SyncState::Ready), "still {:?}", c.view());
    }

    #[test]
    fn a_pending_pc_names_itself_once_while_it_waits() {
        let secrets = Arc::new(MemorySecrets::default());
        let fake = FakeWorker::new(Ok(GoogleAuthResult::Pending), vec![]);
        let c = Arc::new(controller(fake.clone(), secrets));
        c.check_again();
        assert!(wait_for(&c, SyncState::WaitingForApproval));
        let deadline = Instant::now() + Duration::from_secs(2);
        while fake.names.lock().unwrap().is_empty() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Let a few more polls happen: the name is still sent only once.
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*fake.names.lock().unwrap(), vec![computer_name()]);
    }

    #[test]
    fn cancel_stops_a_polling_loop() {
        let secrets = Arc::new(MemorySecrets::default());
        let fake = FakeWorker::new(Ok(GoogleAuthResult::Pending), vec![]);
        let c = Arc::new(controller(fake.clone(), secrets));
        c.check_again();
        assert!(wait_for(&c, SyncState::WaitingForApproval));
        c.cancel_sign_in();
        assert_eq!(c.view().state, SyncState::NotSignedIn);
        // Even once the Worker would approve, the cancelled loop no longer polls.
        *fake.auth.lock().unwrap() = approved();
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(c.view().state, SyncState::NotSignedIn);
    }

    /// The race behind the flaky test above: a cancel landing while a Worker call is in
    /// flight. Holding the fake's lock parks the loop inside that call, so the old code's
    /// late "still pending" overwrote the cancel every time, not one run in four.
    #[test]
    fn a_reply_in_flight_at_cancel_does_not_undo_it() {
        let secrets = Arc::new(MemorySecrets::default());
        let fake = FakeWorker::new(Ok(GoogleAuthResult::Pending), vec![]);
        let c = Arc::new(controller(fake.clone(), secrets));
        c.check_again();
        assert!(wait_for(&c, SyncState::WaitingForApproval));

        let reply = fake.auth.lock().unwrap();
        std::thread::sleep(Duration::from_millis(60)); // the 10 ms poll is now parked in the call
        c.cancel_sign_in();
        assert_eq!(c.view().state, SyncState::NotSignedIn);
        drop(reply); // the in-flight call returns "pending"

        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(c.view().state, SyncState::NotSignedIn);
    }

    // Restore on a new computer (backups phase 3, d3): the markers that keep sync from making a second key.

    fn auth_calls(fake: &FakeWorker) -> u32 {
        *fake.auth_calls.lock().unwrap()
    }

    #[test]
    fn an_unsaved_recovery_enrolment_stops_every_sign_in_until_the_person_restores_again() {
        let secrets = Arc::new(MemorySecrets::default());
        let fake = FakeWorker::new(approved(), vec![]);
        let c = Arc::new(controller(fake.clone(), secrets.clone()));
        c.begin_recovery_enrol().unwrap();
        assert!(c.recovery_enrol_pending());
        c.check_again();
        c.reauth_now();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(auth_calls(&fake), 0, "no call reaches the Worker, so no key can be made");
        assert!(secrets.get_string(crate::secrets::SYNC_SERVICE, accounts::GROUP_KEY).unwrap().is_none());
        // An answer the Worker may not have given keeps the marker; a refusal clears it.
        c.end_recovery_enrol_without_key(true);
        assert!(c.recovery_enrol_pending());
        c.end_recovery_enrol_without_key(false);
        assert!(!c.recovery_enrol_pending());
    }

    #[test]
    fn a_saved_recovery_key_holds_sync_until_released_and_release_signs_in_normally() {
        let secrets = Arc::new(MemorySecrets::default());
        let fake = FakeWorker::new(approved(), vec![]);
        let c = Arc::new(controller(fake.clone(), secrets.clone()));
        c.begin_recovery_enrol().unwrap();
        let key = sync::GroupKey::generate();
        c.save_recovered_key(&key).unwrap();
        assert!(!c.recovery_enrol_pending() && c.recovery_hold(), "hold is set as the marker goes");
        assert_eq!(keys::load_group_key(&*secrets).unwrap().unwrap().to_bytes(), key.to_bytes());
        c.check_again();
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(auth_calls(&fake), 0, "sync does not start on the placeholder library");
        c.release_recovery_hold();
        assert!(wait_for(&c, SyncState::Ready), "released: the ordinary sign-in takes over");
        assert!(!c.recovery_hold());
        assert_eq!(keys::load_group_key(&*secrets).unwrap().unwrap().to_bytes(), key.to_bytes(), "the restored key was kept, never replaced");
    }

    #[test]
    fn deleting_the_account_drops_both_restore_markers() {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(FakeWorker::new(approved(), vec![]), secrets);
        c.begin_recovery_enrol().unwrap();
        c.save_recovered_key(&sync::GroupKey::generate()).unwrap();
        c.set_flag(accounts::SYNC_RECOVERY_ENROL_PENDING, true).unwrap();
        c.clear_after_deletion(false);
        assert!(!c.recovery_enrol_pending() && !c.recovery_hold());
    }

    #[test]
    fn approving_a_peer_wraps_the_account_key_for_it() {
        let secrets = Arc::new(MemorySecrets::default());
        let account_key = sync::GroupKey::generate();
        keys::save_group_key(&*secrets, &account_key).unwrap();
        let new_mac = sync::DeviceKeypair::generate();
        let new_mac_pk = STANDARD.encode(new_mac.public_key_bytes());
        let fake = FakeWorker::new(approved(), vec![device(&new_mac_pk, "pending")]);
        let c = controller(fake.clone(), secrets);
        c.approve(&format!("id-{new_mac_pk}")).unwrap();

        let (target, wrapped) = fake.approvals.lock().unwrap().last().cloned().expect("approve reached the Worker");
        assert_eq!(target, format!("id-{new_mac_pk}"));
        // The new device unwraps it with this PC as the sender.
        let got = keys::unwrap_from_candidates(&new_mac, &wrapped, &[c.identity().device_id.clone()]).expect("unwraps");
        assert_eq!(got.to_bytes(), account_key.to_bytes());
    }

    #[test]
    fn a_pc_without_the_account_key_cannot_approve() {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(FakeWorker::new(approved(), vec![device("PEER", "pending")]), secrets);
        assert!(c.approve("id-PEER").unwrap_err().contains("doesn't hold the account key"));
    }

    /// A ready controller whose stored ID token is a JWT expiring `exp_in` from now.
    fn ready_with_id_token(worker: FakeWorker, exp_in: Duration) -> Arc<SyncController> {
        let secrets = Arc::new(MemorySecrets::default());
        let c = controller(worker, secrets.clone());
        let exp = (now_ms() / 1000) + exp_in.as_secs() as i64;
        let tokens = StoredTokens {
            access_token: "a".into(),
            refresh_token: "r".into(),
            id_token: Some(crate::whimbrel_ai::tests::jwt(exp)),
            expires_at_unix_ms: i64::MAX / 2,
            granted_scope: None,
        };
        secrets.set_string(GOOGLE_OAUTH_SERVICE, accounts::GOOGLE_SYNC, &serde_json::to_string(&tokens).unwrap()).unwrap();
        *c.status.lock().unwrap() = SyncStatus::Ready { turso_token: "tok".into(), turso_database_url: "libsql://db".into() };
        Arc::new(c)
    }

    #[test]
    fn whimbrel_credentials_are_cached_only_while_ready() {
        let c = ready_with_id_token(FakeWorker::new(approved(), vec![]), Duration::from_secs(60 * 60));
        assert!(c.whimbrel.get().is_none());
        c.refresh_whimbrel_credentials(crate::whimbrel_ai::BACKGROUND_MIN_VALIDITY).unwrap();
        let cached = c.whimbrel.get().expect("cached while ready");
        assert_eq!(cached.device_key, c.identity().device_id, "the device key the billing routes send");
        assert!(crate::whimbrel_ai::expiry_ms(&cached.id_token).is_some());
        assert!(!c.whimbrel.needs_background_refresh(Instant::now(), now_ms()), "an hour left is fresh enough");

        // Sync leaves ready: the upkeep tick forgets the credentials and the balance.
        *c.ai_balance.lock().unwrap() = Some(en::AiBalance { balance_micros: 1, ..Default::default() });
        *c.status.lock().unwrap() = SyncStatus::NotSignedIn;
        c.whimbrel_upkeep(false);
        assert!(c.whimbrel.get().is_none() && c.ai_balance.lock().unwrap().is_none());
        c.refresh_whimbrel_credentials(crate::whimbrel_ai::ASK_MIN_VALIDITY).unwrap();
        assert!(c.whimbrel.get().is_none(), "nothing is read while signed out");
    }

    #[test]
    fn the_whimbrel_ai_card_reads_the_balance_and_buys_a_pack() {
        let worker = FakeWorker::new(approved(), vec![]);
        *worker.ai_balance.lock().unwrap() = Ok(en::AiBalance { balance_micros: 500_000, last_purchase_micros: Some(10_000_000), ..Default::default() });
        let c = ready_with_id_token(worker.clone(), Duration::from_secs(60 * 60));
        assert_eq!(c.whimbrel_ai_view().balance_micros, None, "nothing read yet");
        c.refresh_ai_balance().unwrap();
        let v = c.whimbrel_ai_view();
        assert_eq!((v.signed_in, v.balance_micros, v.low), (true, Some(500_000), true));

        c.buy_ai_credit("25").unwrap();
        assert_eq!(*worker.ai_packs.lock().unwrap(), vec!["25".to_string()]);
        assert!(c.buy_ai_credit("5").is_err(), "only the packs the server sells");
        // Stripe finishes: the poll picks up the new balance.
        *worker.ai_balance.lock().unwrap() = Ok(en::AiBalance { balance_micros: 25_500_000, last_purchase_micros: Some(25_000_000), ..Default::default() });
        for _ in 0..300 {
            if c.whimbrel_ai_view().balance_micros == Some(25_500_000) {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(c.whimbrel_ai_view(), crate::syncing::billing::WhimbrelAiView {
                signed_in: true,
                balance_micros: Some(25_500_000),
                low: false,
                plus: false,
                allowance_micros: 0,
                allowance_resets_unix_ms: None,
                renews: None
            });

        *worker.checkout.lock().unwrap() = Err(WorkerError::Http { status: 502, body: "{}".into() });
        assert_eq!(c.buy_ai_credit("10"), Err("Couldn't reach Stripe. Try again in a minute.".to_string()));
        *worker.ai_balance.lock().unwrap() = Err(WorkerError::Network);
        assert!(c.refresh_ai_balance().is_err());
        assert_eq!(c.whimbrel_ai_view().balance_micros, Some(25_500_000), "a failed read keeps the last balance");
    }

    #[test]
    fn whimbrel_ai_models_come_from_the_server_with_the_built_in_list_behind() {
        let worker = FakeWorker::new(approved(), vec![]);
        let c = ready_with_id_token(worker.clone(), Duration::from_secs(60 * 60));
        let built_in: Vec<String> = crate::whimbrel_ai::MODELS.iter().map(|m| m.to_string()).collect();
        // An old server answers 404: the built-in list, and the read counts as done.
        c.refresh_ai_models().unwrap();
        assert_eq!((c.whimbrel_models(), c.whimbrel.models()), (built_in.clone(), Some(Vec::new())));

        *worker.ai_models.lock().unwrap() = Ok(vec!["claude-opus-5-5".into(), "claude-sonnet-5-5".into()]);
        c.refresh_ai_models().unwrap();
        assert_eq!(c.whimbrel_models(), vec!["claude-opus-5-5", "claude-sonnet-5-5"]);
        // Offline: the error is shown and the last list stays.
        *worker.ai_models.lock().unwrap() = Err(WorkerError::Network);
        assert!(c.refresh_ai_models().is_err());
        assert_eq!(c.whimbrel_models(), vec!["claude-opus-5-5", "claude-sonnet-5-5"]);

        // Sync leaves ready: the list goes with the credentials, and nothing is read while signed out.
        *c.status.lock().unwrap() = SyncStatus::NotSignedIn;
        c.whimbrel_upkeep(false);
        assert_eq!((c.whimbrel_models(), c.whimbrel.models()), (built_in, None));
        *worker.ai_models.lock().unwrap() = Ok(vec!["claude-opus-5-5".into()]);
        c.refresh_ai_models().unwrap();
        assert_eq!(c.whimbrel.models(), None);
    }

    // --- Whimbrel Cloud ---------------------------------------------------------------------------------

    fn ready(worker: FakeWorker, with_group_key: bool) -> SyncController {
        let secrets = Arc::new(MemorySecrets::default());
        if with_group_key {
            keys::save_group_key(&*secrets, &sync::GroupKey::generate()).unwrap();
        }
        let c = controller(worker, secrets);
        *c.status.lock().unwrap() = SyncStatus::Ready { turso_token: "tok".into(), turso_database_url: "libsql://db".into() };
        c
    }

    #[test]
    fn adding_whimbrel_cloud_returns_the_values_for_its_host_and_this_pcs_public_key() {
        let worker = FakeWorker::new(approved(), vec![]);
        let c = ready(worker.clone(), true);
        let runner = sync::DeviceKeypair::generate();
        let pasted = format!("  {}\n", STANDARD.encode(runner.public_key_bytes()));
        match c.register_runner(&pasted) {
            RunnerRegistration::Added { provision_bundle, approver_public_key, worker_url } => {
                assert_eq!(provision_bundle, STANDARD.encode([1u8, 2, 3]));
                assert_eq!(approver_public_key, STANDARD.encode(c.identity().keypair().public_key_bytes()));
                assert_eq!(approver_public_key, c.identity().device_id, "the approver is this PC");
                assert_eq!(worker_url, "https://w.test");
            }
            other => panic!("expected Added, got {other:?}"),
        }
        assert_eq!(*worker.runner_keys.lock().unwrap(), vec![runner.public_key_bytes().to_vec()], "the pasted key, trimmed");
    }

    #[test]
    fn adding_whimbrel_cloud_needs_sync_on_a_real_key_and_the_account_key() {
        let worker = FakeWorker::new(approved(), vec![]);
        let off = controller(worker.clone(), Arc::new(MemorySecrets::default()));
        assert_eq!(off.register_runner(&STANDARD.encode([7u8; 32])), RunnerRegistration::SyncOff);
        let c = ready(worker.clone(), true);
        let short = STANDARD.encode([7u8; 31]);
        for bad in ["", "   ", "not base64!", short.as_str()] {
            assert_eq!(c.register_runner(bad), RunnerRegistration::NotAKey, "{bad:?}");
        }
        assert!(worker.runner_keys.lock().unwrap().is_empty(), "nothing was sent");
        let no_key = ready(worker.clone(), false);
        assert!(matches!(no_key.register_runner(&STANDARD.encode([7u8; 32])), RunnerRegistration::Failed { message } if message.contains("doesn't hold the account key")));
    }

    #[test]
    fn the_workers_refusals_become_their_own_outcomes_and_never_sign_this_pc_out() {
        let worker = FakeWorker::new(approved(), vec![]);
        let c = ready(worker.clone(), true);
        let key = STANDARD.encode([7u8; 32]);
        for (error, want) in [
            (WorkerError::Http { status: 403, body: r#"{"error":"cloud routines are not available for this account"}"#.into() }, RunnerRegistration::NotAvailable),
            (WorkerError::Http { status: 409, body: "{}".into() }, RunnerRegistration::AlreadyAdded),
            (WorkerError::Http { status: 400, body: "{}".into() }, RunnerRegistration::NotAKey),
            (WorkerError::MalformedResponse, RunnerRegistration::NotAKey),
        ] {
            *worker.runner.lock().unwrap() = Err(error);
            assert_eq!(c.register_runner(&key), want);
            assert!(c.ready_credentials().is_some(), "still signed in");
        }
        *worker.runner.lock().unwrap() = Err(WorkerError::Http { status: 403, body: "device revoked".into() });
        assert!(matches!(c.register_runner(&key), RunnerRegistration::Failed { .. }), "any other 403 is the usual message");
        assert!(matches!(registration_error(&WorkerError::Network), RunnerRegistration::Failed { .. }));
    }

    #[test]
    fn the_registration_json_is_what_the_ui_reads() {
        let added = RunnerRegistration::Added { provision_bundle: "b".into(), approver_public_key: "a".into(), worker_url: "u".into() };
        assert_eq!(
            serde_json::to_value(&added).unwrap(),
            serde_json::json!({ "status": "added", "provision_bundle": "b", "approver_public_key": "a", "worker_url": "u" })
        );
        assert_eq!(serde_json::to_value(RunnerRegistration::NotAKey).unwrap(), serde_json::json!({ "status": "not_a_key" }));
        assert_eq!(serde_json::to_value(RunnerRegistration::NotAvailable).unwrap(), serde_json::json!({ "status": "not_available" }));
        assert_eq!(serde_json::to_value(RunnerRegistration::AlreadyAdded).unwrap(), serde_json::json!({ "status": "already_added" }));
        assert_eq!(serde_json::to_value(RunnerRegistration::SyncOff).unwrap(), serde_json::json!({ "status": "sync_off" }));
        assert_eq!(serde_json::to_value(RunnerRegistration::Failed { message: "m".into() }).unwrap(), serde_json::json!({ "status": "failed", "message": "m" }));
    }

    #[test]
    fn the_registrations_debug_never_shows_the_bundle() {
        let added = RunnerRegistration::Added { provision_bundle: "SECRET-BUNDLE".into(), approver_public_key: "APPROVER".into(), worker_url: "https://w.test".into() };
        let shown = format!("{added:?}");
        assert!(!shown.contains("SECRET-BUNDLE"), "{shown}");
        assert!(shown.contains("<redacted>") && shown.contains("APPROVER") && shown.contains("https://w.test"), "{shown}");
        assert_eq!(format!("{:?}", RunnerRegistration::NotAKey), "NotAKey");
    }
}
