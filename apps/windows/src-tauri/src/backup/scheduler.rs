//! Runs hosted backups on this PC's schedule (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md,
//! task d1a: the Windows twin of the Mac's `BackupScheduler.swift`).
//!
//! The rules are core's (`backup::schedule::decide`, `health`): a verified backup within 20 hours means nothing
//! is due, on power, awake, room on the disk, at most 6 attempts a day, a backoff after a failure. This file only
//! reads this PC's facts through [`Env`], asks core, and runs the backup on a thread of its own, off the store's
//! lanes (the run opens its own connection to the library).
//!
//! What it keeps lives in the library's `kv` under the same `backup:` keys, in the same formats, as the Mac, so a
//! restored library carries its backup history: see [`key`].
//!
//! Dormant until the person turns backups on: a scheduler whose `backup:enabled` and `backup:key_confirmed` are
//! not both "1" makes no call to the server on its own (the timer, "Back up now", "Resume"). Nothing sets them
//! until the Recovery screen (d2) has stored the key; [`Scheduler::recovery_key_saved`] is that one place. Only the
//! person opening the Backups card asks the server for its status ([`Scheduler::open_card`]), as on the Mac: the
//! server decides who sees what.
//!
//! Nothing here logs a token, a key or a session: failures are logged by code only.

use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use backup::hosted::RunOutcome;
use backup::http::Status;
use backup::schedule::{self, Conditions, Decision, Health, SchedulerState, Wait};
use backup::Progress;

/// The library `kv` keys, the same strings the Mac keeps.
pub mod key {
    pub const ENABLED: &str = "backup:enabled";
    pub const KEY_CONFIRMED: &str = "backup:key_confirmed";
    pub const LAST_VERIFIED: &str = "backup:last_verified_at";
    pub const LAST_ATTEMPT: &str = "backup:last_attempt";
    pub const ATTEMPTS_TODAY: &str = "backup:attempts_today";
    pub const ATTEMPTS_DAY: &str = "backup:attempts_day";
    pub const FAILURES: &str = "backup:failures_in_row";
    pub const FAILURE_CODE: &str = "backup:last_failure_code";
    pub const FAILURE_MESSAGE: &str = "backup:last_failure_message";
    pub const PAUSED: &str = "backup:paused";
    pub const PAUSED_PROGRESS: &str = "backup:paused_progress";
    pub const LAST_TEST_RESTORE: &str = "backup:last_test_restore";
    /// "passed" or "failed", beside the time. Only a verdict is written: a test that could not run leaves both alone.
    pub const LAST_TEST_RESULT: &str = "backup:last_test_restore_result";
    /// "1" while "Remove from backups too" is owed: a client was deleted with the box ticked and the server has not yet
    /// removed the backups. Kept in the library so a restart, or an offline computer, still ends in the removal.
    pub const OWED_REMOVAL: &str = "backup:owed_removal";
}

/// First look this long after launch (the Mac's value).
pub const INITIAL_DELAY: Duration = Duration::from_secs(60);
/// Then one look this often. A look finds a backup due and runs one, not one per missed day.
pub const POLL_EVERY: Duration = Duration::from_secs(15 * 60);
/// The server's status is read again after this long without a reason to (a run, the card opening).
pub const STATUS_MAX_AGE_MS: i64 = 60 * 60 * 1000;

/// Why a backup or a status read did not work: core's stable code (`io`, `cancelled`, `not_rolled_out`...)
/// and the text that went with it. The text can carry a path or a server word, never a token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub code: String,
    pub message: String,
    /// The Worker's wait for a locked account (`recovery_paused`), when it said one.
    pub retry_after_s: Option<u64>,
}

impl Failure {
    pub fn new(code: &str, message: &str) -> Self {
        Failure { code: code.to_string(), message: message.to_string(), retry_after_s: None }
    }

    pub fn cancelled() -> Self {
        Failure::new("cancelled", "the backup was paused")
    }

    pub fn is_cancelled(&self) -> bool {
        self.code == "cancelled"
    }
}

/// How saving the first recovery key ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveKey {
    /// The server has the key; backups may start.
    Saved,
    /// The account already has a key (see [`Scheduler::replace_recovery_key`]); nothing was written.
    AlreadySaved,
    /// The server could not be reached.
    Unreachable,
    /// The sync key is not on this PC, so the key cannot be locked under the words.
    NoSyncKey,
    Failed,
}

/// How proving the recovery key on file ended (confirming it, or replacing it with a new one).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProveKey {
    /// The server took it and records this PC as the one that saved it; backups may start.
    Done,
    /// The key given is not the one on file.
    WrongKey,
    /// Too many wrong keys: the server is not listening for a while.
    Paused { retry_after_s: Option<u64> },
    /// The account has no key on file.
    NoKeyOnFile,
    Unreachable,
    NoSyncKey,
    Failed,
}

/// What a run needs beyond what [`Env`] already knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunRequest {
    pub created_at_ms: i64,
    /// "Back up now".
    pub manual: bool,
}

/// Where a running backup is, as core reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProgressView {
    pub table: String,
    pub tables_done: usize,
    pub tables_total: usize,
    pub rows_done: u64,
}

impl From<&Progress> for ProgressView {
    fn from(p: &Progress) -> Self {
        ProgressView { table: p.table.clone(), tables_done: p.tables_done, tables_total: p.tables_total, rows_done: p.rows_done }
    }
}

/// What this scheduler needs from the app. Tests give a script; `live.rs` gives the real ones.
pub trait Env: Send + Sync + 'static {
    fn now_ms(&self) -> i64;
    /// The local calendar day of `ms` as `YYYY-MM-DD`: the attempt count belongs to one local day.
    fn day_key(&self, ms: i64) -> String;
    fn kv_get(&self, key: &str) -> Option<String>;
    /// `None` deletes the key.
    fn kv_set(&self, key: &str, value: Option<&str>);
    /// Sync is signed in and this device is approved: a token can be had.
    fn signed_in(&self) -> bool;
    /// The sync group key is on this PC (the backup keys come from it).
    fn group_key_present(&self) -> bool;
    fn on_ac(&self) -> bool;
    /// Suspended, not just locked or idle.
    fn asleep(&self) -> bool;
    fn metered(&self) -> bool;
    fn free_disk_bytes(&self) -> u64;
    fn scratch_needed_bytes(&self) -> u64;
    /// What the server says about this account (a network call).
    fn status(&self) -> Result<Status, Failure>;
    /// Stores the FIRST recovery key on the server: the sync key locked under the words (a network call). A key
    /// that already exists answers `proof_required`; replacing one needs the current key and is not this call.
    fn put_first_recovery_key(&self, key: &backup::recovery::RecoveryKey, account_id: &str) -> Result<(), Failure>;
    /// Stores `new` with a proof from `current`, the key on file. The same key twice confirms it.
    fn replace_recovery_key(&self, current: &backup::recovery::RecoveryKey, new: &backup::recovery::RecoveryKey, account_id: &str) -> Result<(), Failure>;
    /// One hosted backup (a long network call): checks `cancel` at each piece boundary.
    /// The test restore: downloads the newest snapshot, opens every piece, builds a temporary library from it and checks
    /// that library, then deletes it. `Ok` is a pass. `damaged` and `incomplete` are a failed test; any other failure
    /// (offline, a server error, cancelled, not enough space, a newer app) means the test did not run.
    fn test_restore(&self, cancel: &AtomicBool) -> Result<(), Failure>;
    /// "Remove from backups too": one call of the server's removal. `Ok(true)` when nothing is left, `Ok(false)` when
    /// more is (ask again). A 409 (an upload holds the slot), offline and the rest are `Err`.
    fn remove_all(&self) -> Result<bool, Failure>;

    fn run(&self, req: &RunRequest, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<RunOutcome, Failure>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Phase {
    Idle,
    /// A backup is running. `manual` is "Back up now".
    Running { manual: bool },
    /// A test restore is running. No backup starts meanwhile.
    TestingRestore,
    /// "Remove from backups too" is running. No backup or test starts meanwhile.
    RemovingBackups,
}

/// Everything the Backups card shows, read in one place (the card itself is d1b).
#[derive(Debug, Clone)]
pub struct CardInputs {
    pub now_ms: i64,
    pub status: Option<Status>,
    pub status_failure: Option<Failure>,
    pub enabled: bool,
    pub key_confirmed: bool,
    pub group_key_present: bool,
    pub last_verified_ms: Option<i64>,
    pub failures_in_row: u32,
    pub last_failure: Option<Failure>,
    pub health: Health,
    pub phase: Phase,
    pub progress: Option<ProgressView>,
    pub run_started_ms: Option<i64>,
    /// The library's size while a run goes: the "of 400 MB" in the card.
    pub total_bytes: u64,
    pub wait: Option<Wait>,
    pub busy_elsewhere: bool,
    pub paused: bool,
    /// How far the first backup got when it was paused, and out of how much.
    pub paused_at: Option<(i64, i64)>,
    /// When the newest test restore reached a verdict, and whether it passed.
    pub last_test_ms: Option<i64>,
    pub last_test_passed: Option<bool>,
}

struct Inner {
    phase: Phase,
    progress: Option<ProgressView>,
    run_started_ms: Option<i64>,
    total_bytes: u64,
    state: SchedulerState,
    paused: bool,
    paused_at: Option<(i64, i64)>,
    last_wait: Option<Wait>,
    last_failure: Option<Failure>,
    busy_elsewhere: bool,
    last_test_passed: Option<bool>,
    /// A removal that did not finish waits until this time (unix ms) before it asks the server again: the server allows
    /// ten calls an hour, so a busy slot or an offline computer must not spend them. Lost on a restart, which is fine.
    removal_not_before_ms: i64,
    status: Option<Status>,
    status_failure: Option<Failure>,
    status_at_ms: Option<i64>,
    cancel: Option<Arc<AtomicBool>>,
    run_thread: Option<JoinHandle<()>>,
}

pub struct Scheduler {
    env: Arc<dyn Env>,
    inner: Mutex<Inner>,
    /// One look at a time: the timer and a button press never interleave.
    look_lock: Mutex<()>,
    stopped: Mutex<bool>,
    stop_signal: Condvar,
}

/// Whether the server lets this computer upload at all. The server decided; this only reads it.
fn may_upload(status: &Status) -> bool {
    status.available && status.eligible && status.access == "full"
}

impl Scheduler {
    pub fn new(env: Arc<dyn Env>) -> Arc<Self> {
        Arc::new(Scheduler {
            env,
            inner: Mutex::new(Inner {
                phase: Phase::Idle,
                progress: None,
                run_started_ms: None,
                total_bytes: 0,
                state: SchedulerState::default(),
                paused: false,
                paused_at: None,
                last_wait: None,
                last_failure: None,
                busy_elsewhere: false,
                last_test_passed: None,
                removal_not_before_ms: 0,
                status: None,
                status_failure: None,
                status_at_ms: None,
                cancel: None,
                run_thread: None,
            }),
            look_lock: Mutex::new(()),
            stopped: Mutex::new(false),
            stop_signal: Condvar::new(),
        })
    }

    // MARK: Timer

    /// Starts the loop: a first look shortly after launch, then one every 15 minutes, until [`Self::shutdown`].
    pub fn start(self: &Arc<Self>) {
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-backup-scheduler".into()).spawn(move || {
            if this.sleep_unless_stopped(INITIAL_DELAY) {
                return;
            }
            loop {
                this.tick();
                if this.sleep_unless_stopped(POLL_EVERY) {
                    return;
                }
            }
        });
        if let Err(e) = spawned {
            tracing::error!(error = %e, "could not start the backup scheduler");
        }
    }

    /// Sleeps up to `d`; true when the scheduler was shut down meanwhile.
    fn sleep_unless_stopped(&self, d: Duration) -> bool {
        let guard = self.stopped.lock().unwrap();
        let (guard, _) = self.stop_signal.wait_timeout_while(guard, d, |stopped| !*stopped).unwrap();
        *guard
    }

    /// Stops the loop and the run that is going (it ends as cancelled at the next piece) and waits for it, so
    /// nothing still holds the library when it is deleted, moved or replaced.
    pub fn shutdown(&self) {
        *self.stopped.lock().unwrap() = true;
        self.stop_signal.notify_all();
        self.pause();
        self.finished();
    }

    // MARK: Kv

    fn kv_i64(&self, k: &str) -> Option<i64> {
        self.env.kv_get(k).and_then(|v| v.trim().parse().ok())
    }

    fn kv_u32(&self, k: &str) -> Option<u32> {
        self.env.kv_get(k).and_then(|v| v.trim().parse().ok())
    }

    /// Reads what the scheduler keeps from the library.
    fn load_state(&self) {
        let now = self.env.now_ms();
        let mut s = SchedulerState {
            enabled: self.env.kv_get(key::ENABLED).as_deref() == Some("1"),
            key_confirmed: self.env.kv_get(key::KEY_CONFIRMED).as_deref() == Some("1"),
            last_verified_ms: self.kv_i64(key::LAST_VERIFIED),
            last_attempt_ms: self.kv_i64(key::LAST_ATTEMPT),
            failures_in_row: self.kv_u32(key::FAILURES).unwrap_or(0),
            last_test_restore_ms: self.kv_i64(key::LAST_TEST_RESTORE),
            ..SchedulerState::default()
        };
        // The attempt count belongs to one local day.
        if self.env.kv_get(key::ATTEMPTS_DAY).as_deref() == Some(self.env.day_key(now).as_str()) {
            s.attempts_today = self.kv_u32(key::ATTEMPTS_TODAY).unwrap_or(0);
        }
        let paused = self.env.kv_get(key::PAUSED).as_deref() == Some("1");
        let paused_at = self.env.kv_get(key::PAUSED_PROGRESS).and_then(|raw| {
            let parts: Vec<i64> = raw.split('/').filter_map(|p| p.parse().ok()).collect();
            (parts.len() == 2).then(|| (parts[0], parts[1]))
        });
        let failure = self.env.kv_get(key::FAILURE_CODE).map(|code| Failure { code, message: self.env.kv_get(key::FAILURE_MESSAGE).unwrap_or_default(), retry_after_s: None });
        // A time with no verdict beside it is one a Mac wrote before verdicts were kept: a test that ran and passed.
        let last_test_passed = s.last_test_restore_ms.map(|_| self.env.kv_get(key::LAST_TEST_RESULT).as_deref() != Some("failed"));
        let mut i = self.inner.lock().unwrap();
        i.last_test_passed = last_test_passed;
        i.state = s;
        i.paused = paused;
        i.paused_at = paused_at;
        i.last_failure = failure;
    }

    // MARK: Recovery key

    /// Stores a new recovery key on the server, and only when that worked lets backups start. The caller has already
    /// had the three words typed back; this is the one place the put and the confirmation meet, so no backup can start
    /// without the server holding the key. Nothing here keeps or logs the key.
    pub fn save_recovery_key(self: &Arc<Self>, key: &backup::recovery::RecoveryKey) -> SaveKey {
        let (account_id, exists) = match self.account_for_key() {
            Ok(a) => a,
            Err(e) => return e,
        };
        if exists {
            return SaveKey::AlreadySaved;
        }
        match self.env.put_first_recovery_key(key, &account_id) {
            Ok(()) => {
                self.recovery_key_saved();
                SaveKey::Saved
            }
            Err(f) if f.code == "proof_required" => SaveKey::AlreadySaved,
            Err(f) if f.code == "offline" => SaveKey::Unreachable,
            Err(f) if f.code == "no_group_key" => SaveKey::NoSyncKey,
            Err(_) => SaveKey::Failed,
        }
    }

    /// Proves `current` is the key on file and stores `new` in its place (issue 1383). The same key twice confirms it.
    /// Either way the person has just shown they hold the key, so backups may start, as after a first save.
    pub fn replace_recovery_key(self: &Arc<Self>, current: &backup::recovery::RecoveryKey, new: &backup::recovery::RecoveryKey) -> ProveKey {
        let account_id = match self.account_for_key() {
            Ok((_, false)) => return ProveKey::NoKeyOnFile,
            Ok((id, true)) => id,
            Err(SaveKey::NoSyncKey) => return ProveKey::NoSyncKey,
            Err(_) => return ProveKey::Unreachable,
        };
        match self.env.replace_recovery_key(current, new, &account_id) {
            Ok(()) => {
                self.recovery_key_saved();
                ProveKey::Done
            }
            Err(f) => match f.code.as_str() {
                "wrong_key" => ProveKey::WrongKey,
                "recovery_paused" => ProveKey::Paused { retry_after_s: f.retry_after_s },
                "no_recovery_key" => ProveKey::NoKeyOnFile,
                "offline" => ProveKey::Unreachable,
                "no_group_key" => ProveKey::NoSyncKey,
                _ => ProveKey::Failed,
            },
        }
    }

    /// The server's account id and whether it holds a key, or why neither can be known.
    fn account_for_key(&self) -> Result<(String, bool), SaveKey> {
        if !self.env.group_key_present() {
            return Err(SaveKey::NoSyncKey);
        }
        if !self.env.signed_in() {
            return Err(SaveKey::Unreachable);
        }
        // The account id comes from the server's own status (it is the AEAD context of the blob): read it again
        // when it is missing or old.
        let known = {
            let i = self.inner.lock().unwrap();
            i.status.as_ref().map(|s| (s.account_id.clone(), s.recovery_key.exists))
        };
        match known {
            Some(k) if !k.0.is_empty() && self.status_is_fresh() => Ok(k),
            _ => {
                self.refresh_status();
                match self.inner.lock().unwrap().status.as_ref() {
                    Some(s) if !s.account_id.is_empty() => Ok((s.account_id.clone(), s.recovery_key.exists)),
                    _ => Err(SaveKey::Unreachable),
                }
            }
        }
    }

    /// The recovery key was stored on the server and typed back (task d2): backups may start. The only place
    /// `key_confirmed` and `enabled` are set; nothing calls it before the server has the key.
    pub fn recovery_key_saved(self: &Arc<Self>) {
        self.env.kv_set(key::KEY_CONFIRMED, Some("1"));
        self.env.kv_set(key::ENABLED, Some("1"));
        {
            let mut i = self.inner.lock().unwrap();
            i.state.key_confirmed = true;
            i.state.enabled = true;
        }
        self.refresh_status();
        self.tick();
    }

    // MARK: Status

    /// Asks the server what it says about this account. Keeps the last good answer when it cannot be reached.
    pub fn refresh_status(&self) {
        if !self.env.signed_in() {
            self.inner.lock().unwrap().status_failure = Some(Failure::new("signed_out", "not signed in"));
            return;
        }
        // The network call is made with no lock held.
        let result = self.env.status();
        let now = self.env.now_ms();
        let mut i = self.inner.lock().unwrap();
        match result {
            Ok(s) => {
                i.status = Some(s);
                i.status_failure = None;
                i.status_at_ms = Some(now);
            }
            Err(f) => i.status_failure = Some(f),
        }
    }

    fn status_is_fresh(&self) -> bool {
        let at = self.inner.lock().unwrap().status_at_ms;
        at.is_some_and(|at| self.env.now_ms() - at < STATUS_MAX_AGE_MS)
    }

    /// The Backups card was opened: reads what the library keeps, and the server's status when the last answer is
    /// missing or an hour old. The one way status is read while backups are off.
    pub fn open_card(&self) {
        self.load_state();
        if !self.status_is_fresh() || self.inner.lock().unwrap().status.is_none() {
            self.refresh_status();
        }
    }

    /// "Try again" on the card: asks the server again, then runs a failed backup again or looks once more.
    pub fn try_again(self: &Arc<Self>) {
        self.refresh_status();
        let failed = self.inner.lock().unwrap().last_failure.as_ref().is_some_and(|f| f.code != "no_group_key");
        if failed {
            self.back_up_now();
        } else {
            self.tick();
        }
    }

    // MARK: Decisions

    fn conditions(&self, scratch_needed: u64) -> Conditions {
        Conditions {
            signed_in: self.env.signed_in(),
            on_ac: self.env.on_ac(),
            asleep: self.env.asleep(),
            free_disk_bytes: self.env.free_disk_bytes(),
            scratch_needed_bytes: scratch_needed,
            metered: self.env.metered(),
        }
    }

    /// One look: runs a backup when core says one is due. Called by the timer, and after a wake.
    pub fn tick(self: &Arc<Self>) {
        // An owed removal comes first, and while one is owed no backup or test starts: a backup made now could hold the
        // deleted client's text, and a test would read chunks the removal deletes.
        if self.look_for_removal() {
            return;
        }
        self.look(false, false);
        // The monthly test restore takes the tick only when no backup began on it.
        self.look_for_test(false);
    }

    /// "Test restore now": the same checks without the month, power and metered rules. Needs a verified backup.
    pub fn test_restore_now(self: &Arc<Self>) {
        self.look_for_test(true);
    }

    /// Whether a test restore is running now.
    pub fn testing(&self) -> bool {
        self.inner.lock().unwrap().phase == Phase::TestingRestore
    }

    /// Re-reads the library's state for the test, keeping the backup's failure as it is in memory (some are never kept
    /// in the library, such as a missing sync key), so a test never wipes what the card says about the backups.
    fn reload_keeping_failure(&self) {
        let failure = self.inner.lock().unwrap().last_failure.clone();
        self.load_state();
        self.inner.lock().unwrap().last_failure = failure;
    }

    fn look_for_test(self: &Arc<Self>, manual: bool) {
        let _one_at_a_time = self.look_lock.lock().unwrap();
        if self.inner.lock().unwrap().phase != Phase::Idle {
            return;
        }
        self.reload_keeping_failure();
        let state = self.inner.lock().unwrap().state.clone();
        // Dormant like the backups, and nothing to test before a verified backup exists.
        if !state.enabled || !state.key_confirmed || state.last_verified_ms.is_none() || self.removal_owed() {
            return;
        }
        if !self.status_is_fresh() || self.inner.lock().unwrap().status.is_none() {
            self.refresh_status();
        }
        // Restore stays open on a lapsed plan, so a test does too; it needs no upload.
        let may_restore = self.inner.lock().unwrap().status.as_ref().is_some_and(|s| s.available && s.access != "none");
        if !may_restore || !self.env.signed_in() || !self.env.group_key_present() {
            return;
        }
        if !manual {
            // The waits of the monthly run are not the backup's: they never show as "Waiting for power" on a card
            // whose backups are fine.
            let conditions = self.conditions(0);
            if schedule::test_restore_decision(self.env.now_ms(), &state, &conditions) != Decision::Run {
                return;
            }
        }
        self.start_test();
    }

    fn start_test(self: &Arc<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut i = self.inner.lock().unwrap();
            i.phase = Phase::TestingRestore;
            i.cancel = Some(cancel.clone());
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-test-restore".into()).spawn(move || {
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| this.env.test_restore(&cancel)))
                .unwrap_or_else(|_| Err(Failure::new("internal", "the test restore stopped unexpectedly")));
            this.finish_test(result);
        });
        match spawned {
            Ok(handle) => self.inner.lock().unwrap().run_thread = Some(handle),
            Err(e) => {
                tracing::error!(error = %e, "could not start the test restore");
                self.end_run();
            }
        }
    }

    /// Its own ending, apart from [`Self::finish`]: a test never counts as a failed attempt, never pauses a backup and
    /// never turns the card red. Only a verdict is kept.
    fn finish_test(&self, result: Result<(), Failure>) {
        self.end_run();
        let verdict = match &result {
            Ok(()) => Some("passed"),
            Err(f) if matches!(f.code.as_str(), "damaged" | "incomplete") => Some("failed"),
            Err(f) => {
                tracing::info!(code = %f.code, "the test restore did not run to a verdict");
                None
            }
        };
        if let Some(v) = verdict {
            self.env.kv_set(key::LAST_TEST_RESTORE, Some(&self.env.now_ms().to_string()));
            self.env.kv_set(key::LAST_TEST_RESULT, Some(v));
        }
        self.reload_keeping_failure();
    }

    // MARK: Remove from backups too

    /// A client was deleted with "Remove from backups too" ticked. The debt is written to the library before anything
    /// is sent, so a restart or an offline computer still ends in the removal. False (nothing written) when hosted
    /// backups are not on for this computer: there is nothing of ours on the server to remove.
    pub fn owe_removal(&self) -> bool {
        let on = self.env.kv_get(key::ENABLED).as_deref() == Some("1") && self.env.kv_get(key::KEY_CONFIRMED).as_deref() == Some("1");
        if !on {
            return false;
        }
        self.env.kv_set(key::OWED_REMOVAL, Some("1"));
        self.inner.lock().unwrap().removal_not_before_ms = 0;
        true
    }

    pub fn removal_owed(&self) -> bool {
        self.env.kv_get(key::OWED_REMOVAL).as_deref() == Some("1")
    }

    /// Whether a removal is running now.
    pub fn removing(&self) -> bool {
        self.inner.lock().unwrap().phase == Phase::RemovingBackups
    }

    /// Tries the owed removal now (no spacing), waits for it, and says whether it is still owed. Off the UI thread.
    pub fn remove_backups_now(self: &Arc<Self>) -> bool {
        self.inner.lock().unwrap().removal_not_before_ms = 0;
        self.look_for_removal();
        self.finished();
        self.removal_owed()
    }

    /// True while a removal is owed (the caller then starts nothing else). Starts it when it can run now.
    fn look_for_removal(self: &Arc<Self>) -> bool {
        if !self.removal_owed() {
            return false;
        }
        let _one_at_a_time = self.look_lock.lock().unwrap();
        if self.inner.lock().unwrap().phase != Phase::Idle {
            return true;
        }
        if self.env.now_ms() < self.inner.lock().unwrap().removal_not_before_ms {
            return true;
        }
        if !self.env.signed_in() || !self.env.group_key_present() {
            return true;
        }
        if !self.status_is_fresh() || self.inner.lock().unwrap().status.is_none() {
            self.refresh_status();
        }
        {
            let i = self.inner.lock().unwrap();
            match &i.status {
                // The server cannot be asked right now: stay owed.
                None => return true,
                // No plan with backups, nothing of ours is kept there to remove: the debt is void.
                Some(s) if !s.available || s.access == "none" => {
                    drop(i);
                    tracing::info!("no hosted backups on this account, so the owed removal is dropped");
                    self.env.kv_set(key::OWED_REMOVAL, None);
                    return false;
                }
                Some(_) => {}
            }
        }
        self.start_removal();
        true
    }

    fn start_removal(self: &Arc<Self>) {
        let cancel = Arc::new(AtomicBool::new(false));
        {
            let mut i = self.inner.lock().unwrap();
            i.phase = Phase::RemovingBackups;
            i.cancel = Some(cancel.clone());
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-backup-removal".into()).spawn(move || {
            // A big account needs several calls; the cap keeps a server that never says "done" from looping for good.
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
                for _ in 0..50 {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(Failure::cancelled());
                    }
                    if this.env.remove_all()? {
                        return Ok(());
                    }
                }
                Err(Failure::new("server_error", "the removal did not finish"))
            }))
            .unwrap_or_else(|_| Err(Failure::new("internal", "the removal stopped unexpectedly")));
            this.finish_removal(result);
        });
        match spawned {
            Ok(handle) => self.inner.lock().unwrap().run_thread = Some(handle),
            Err(e) => {
                tracing::error!(error = %e, "could not start the backup removal");
                self.end_run();
            }
        }
    }

    /// Its own ending: a removal never counts as a failed backup and never turns the tray red.
    fn finish_removal(self: &Arc<Self>, result: Result<(), Failure>) {
        self.end_run();
        match result {
            Ok(()) => {
                self.env.kv_set(key::OWED_REMOVAL, None);
                // Nothing is left to be "last backed up" or "last tested": the card must not claim either.
                for k in [key::LAST_VERIFIED, key::LAST_TEST_RESTORE, key::LAST_TEST_RESULT] {
                    self.env.kv_set(k, None);
                }
                self.clear_failure();
                self.load_state();
                self.refresh_status();
                // The fresh full backup, tonight's: here and now, unless the person paused backups.
                self.look(true, false);
            }
            Err(f) if f.is_cancelled() => {}
            Err(f) if matches!(f.code.as_str(), "not_available" | "not_rolled_out") => {
                tracing::info!(code = %f.code, "no hosted backups on this account, so the owed removal is dropped");
                self.env.kv_set(key::OWED_REMOVAL, None);
            }
            Err(f) => {
                tracing::info!(code = %f.code, "the backup removal did not finish; it stays owed");
                let wait_s = if f.code == "recovery_paused" { f.retry_after_s.unwrap_or(600) as i64 } else { 300 };
                self.inner.lock().unwrap().removal_not_before_ms = self.env.now_ms() + wait_s * 1000;
            }
        }
        self.reload_keeping_failure();
    }

    /// "Back up now": the same checks without the 20 hour rule, the power rule, the backoff and the daily limit.
    pub fn back_up_now(self: &Arc<Self>) {
        self.look(true, true);
    }

    /// What the server says when an account cannot upload (not on a plan with backups, not rolled out, storage full,
    /// too many computers). Such an account has no copy to make on the server; the library set aside beside the restored
    /// one is the safety net (the Mac's `noUploadCodes`).
    const NO_UPLOAD_CODES: [&'static str; 5] = ["not_available", "not_rolled_out", "storage_full", "retired_bytes", "too_many_computers"];

    /// The backup before a restore over this computer's library (backups phase 3, c4c; the Mac's `backUpBeforeRestore`).
    /// True when a backup finished and verified after this call began, or when no upload is possible for this account
    /// (restore only, a lapsed plan, a plan without backups, or an answer from the server that says so): the library set
    /// aside whole beside the restored one is then the safety net. False for a genuine failure on an account that can
    /// upload (offline, a failed run, a run that never started, backups off or the key unsaved). Blocks until the run
    /// has finished, so call it off the UI thread.
    pub fn back_up_before_restore(self: &Arc<Self>) -> bool {
        // A test restore in progress would make the backup below do nothing: stop it and wait for it first.
        if self.testing() || self.removing() {
            self.pause();
        }
        self.finished();
        // An owed removal goes first (the backup below would be removed by it); still owed means this cannot go on.
        let mut removed_first = false;
        let verified_before_removal = self.env.kv_get(key::LAST_VERIFIED);
        if self.removal_owed() {
            if self.remove_backups_now() {
                return false;
            }
            // A removal that went through starts a fresh backup of its own: wait for that one.
            self.finished();
            removed_first = true;
        }
        self.load_state();
        // That backup was made during this call, so it is the one the restore needs: no second run.
        let verified = self.env.kv_get(key::LAST_VERIFIED);
        if removed_first && verified.is_some() && verified != verified_before_removal && self.inner.lock().unwrap().last_failure.is_none() {
            return true;
        }
        self.refresh_status();
        {
            let i = self.inner.lock().unwrap();
            match (&i.status, &i.status_failure) {
                (Some(status), _) if !may_upload(status) => return true,
                (None, Some(f)) if Self::NO_UPLOAD_CODES.contains(&f.code.as_str()) => return true,
                _ => {}
            }
        }
        let before = self.inner.lock().unwrap().state.last_verified_ms.unwrap_or(0);
        self.back_up_now();
        self.finished();
        if self.inner.lock().unwrap().phase != Phase::Idle {
            return false;
        }
        self.load_state();
        let i = self.inner.lock().unwrap();
        if i.last_failure.as_ref().is_some_and(|f| Self::NO_UPLOAD_CODES.contains(&f.code.as_str())) {
            return true;
        }
        i.last_failure.is_none() && i.state.last_verified_ms.unwrap_or(0) > before
    }

    /// "Resume" after a pause: a normal run.
    pub fn resume(self: &Arc<Self>) {
        self.look(false, true);
    }

    fn look(self: &Arc<Self>, manual: bool, ignoring_pause: bool) {
        let _one_at_a_time = self.look_lock.lock().unwrap();
        if self.inner.lock().unwrap().phase != Phase::Idle {
            return;
        }
        // No backup while "Remove from backups too" is owed: it could hold the deleted client's text.
        if self.removal_owed() {
            return;
        }
        self.load_state();
        let state = self.inner.lock().unwrap().state.clone();
        // Dormant until backups are on and the key is saved: not one call to the server before that.
        if !state.enabled || !state.key_confirmed {
            self.inner.lock().unwrap().last_wait = Some(if state.enabled { Wait::NeedsKey } else { Wait::Off });
            return;
        }
        if self.inner.lock().unwrap().paused && !ignoring_pause {
            self.inner.lock().unwrap().last_wait = None;
            return;
        }
        if !self.status_is_fresh() || self.inner.lock().unwrap().status.is_none() {
            self.refresh_status();
        }
        let allowed = self.inner.lock().unwrap().status.as_ref().is_some_and(may_upload);
        if !allowed {
            self.inner.lock().unwrap().last_wait = None;
            return;
        }
        let scratch = self.env.scratch_needed_bytes();
        let conditions = self.conditions(scratch);
        let now = self.env.now_ms();
        let decision = if manual { schedule::decide_manual(&state, &conditions) } else { schedule::decide(now, &state, &conditions) };
        match decision {
            Decision::Wait(w) => self.inner.lock().unwrap().last_wait = Some(w),
            Decision::Run => {
                self.inner.lock().unwrap().last_wait = None;
                if conditions.signed_in {
                    self.start_run(manual, scratch);
                }
            }
        }
    }

    // MARK: Running

    fn start_run(self: &Arc<Self>, manual: bool, total_bytes: u64) {
        if !self.env.group_key_present() {
            // Not a run, and not a failure that counts toward red or the backoff.
            self.record(Failure::new("no_group_key", "the sync key is not on this computer"));
            return;
        }
        let started = self.env.now_ms();
        let cancel = Arc::new(AtomicBool::new(false));
        let was_paused = {
            let mut i = self.inner.lock().unwrap();
            i.phase = Phase::Running { manual };
            i.progress = None;
            i.busy_elsewhere = false;
            i.total_bytes = total_bytes;
            i.run_started_ms = Some(started);
            i.cancel = Some(cancel.clone());
            i.paused
        };
        if was_paused {
            self.set_paused(false, None);
        }
        let this = self.clone();
        let spawned = std::thread::Builder::new().name("whimbrel-backup-run".into()).spawn(move || {
            this.count_attempt(started);
            let request = RunRequest { created_at_ms: started, manual };
            let watcher = this.clone();
            let mut on_progress = move |p: &Progress| watcher.inner.lock().unwrap().progress = Some(ProgressView::from(p));
            // A panic in the run must not leave the scheduler "running" for good.
            let result = std::panic::catch_unwind(AssertUnwindSafe(|| this.env.run(&request, &cancel, &mut on_progress)))
                .unwrap_or_else(|_| Err(Failure::new("internal", "the backup stopped unexpectedly")));
            this.finish(result);
        });
        match spawned {
            Ok(handle) => self.inner.lock().unwrap().run_thread = Some(handle),
            Err(e) => {
                tracing::error!(error = %e, "could not start the backup run");
                self.end_run();
                self.record(Failure::new("io", "the backup could not start"));
            }
        }
    }

    fn end_run(&self) {
        let mut i = self.inner.lock().unwrap();
        i.phase = Phase::Idle;
        i.cancel = None;
        i.run_started_ms = None;
        i.progress = None;
    }

    fn count_attempt(&self, at_ms: i64) {
        let today = self.env.day_key(at_ms);
        let so_far = if self.env.kv_get(key::ATTEMPTS_DAY).as_deref() == Some(today.as_str()) { self.kv_u32(key::ATTEMPTS_TODAY).unwrap_or(0) } else { 0 };
        let count = so_far + 1;
        self.env.kv_set(key::ATTEMPTS_DAY, Some(&today));
        self.env.kv_set(key::ATTEMPTS_TODAY, Some(&count.to_string()));
        self.env.kv_set(key::LAST_ATTEMPT, Some(&at_ms.to_string()));
    }

    /// A busy slot, an "already done" or a pause is not an attempt that failed: give the attempt back.
    fn refund_attempt(&self) {
        let count = self.kv_u32(key::ATTEMPTS_TODAY).unwrap_or(1).saturating_sub(1);
        self.env.kv_set(key::ATTEMPTS_TODAY, Some(&count.to_string()));
    }

    fn finish(&self, result: Result<RunOutcome, Failure>) {
        let (progress_at_end, total) = {
            let i = self.inner.lock().unwrap();
            (i.progress.clone(), i.total_bytes)
        };
        self.end_run();
        match result {
            Ok(RunOutcome::Verified(_)) => {
                self.env.kv_set(key::LAST_VERIFIED, Some(&self.env.now_ms().to_string()));
                self.clear_failure();
                self.set_paused(false, None);
            }
            Ok(RunOutcome::AlreadyDone) => {
                self.refund_attempt();
                // A verified daily backup of this computer exists inside 20 hours: use the server's time for it.
                self.refresh_status();
                let at = self.inner.lock().unwrap().status.as_ref().and_then(|s| s.last_backup_at).unwrap_or_else(|| self.env.now_ms());
                self.env.kv_set(key::LAST_VERIFIED, Some(&at.to_string()));
                self.clear_failure();
            }
            Ok(RunOutcome::Busy) => {
                self.refund_attempt();
                self.inner.lock().unwrap().busy_elsewhere = true;
            }
            Err(f) if f.is_cancelled() => {
                self.refund_attempt();
                let fraction = progress_at_end.as_ref().filter(|p| p.tables_total > 0).map(|p| p.tables_done as f64 / p.tables_total as f64).unwrap_or(0.0);
                self.set_paused(true, Some(((fraction * total as f64) as i64, total as i64)));
            }
            Err(f) => {
                self.record(f.clone());
                self.persist_failure(&f);
            }
        }
        self.load_state();
        self.refresh_status();
    }

    fn clear_failure(&self) {
        self.env.kv_set(key::FAILURES, Some("0"));
        self.env.kv_set(key::FAILURE_CODE, None);
        self.env.kv_set(key::FAILURE_MESSAGE, None);
        self.inner.lock().unwrap().last_failure = None;
    }

    fn persist_failure(&self, f: &Failure) {
        let count = self.kv_u32(key::FAILURES).unwrap_or(0) + 1;
        self.env.kv_set(key::FAILURES, Some(&count.to_string()));
        self.env.kv_set(key::FAILURE_CODE, Some(&f.code));
        let message: String = f.message.chars().take(300).collect();
        self.env.kv_set(key::FAILURE_MESSAGE, Some(&message));
    }

    fn record(&self, f: Failure) {
        // The code only: a message can carry a path or a server word.
        tracing::error!(code = %f.code, "backup did not finish");
        self.inner.lock().unwrap().last_failure = Some(f);
    }

    /// "Pause": the run stops at the next piece; what was uploaded stays.
    pub fn pause(&self) {
        if let Some(c) = &self.inner.lock().unwrap().cancel {
            c.store(true, Ordering::Relaxed);
        }
    }

    /// Returns when the run that is going now (if any) has finished and been recorded.
    pub fn finished(&self) {
        let handle = self.inner.lock().unwrap().run_thread.take();
        if let Some(h) = handle {
            let _ = h.join();
        }
    }

    fn set_paused(&self, paused: bool, at: Option<(i64, i64)>) {
        self.env.kv_set(key::PAUSED, paused.then_some("1"));
        match at {
            Some((done, total)) => self.env.kv_set(key::PAUSED_PROGRESS, Some(&format!("{done}/{total}"))),
            None => self.env.kv_set(key::PAUSED_PROGRESS, None),
        }
        let mut i = self.inner.lock().unwrap();
        i.paused = paused;
        i.paused_at = at;
    }

    // MARK: What the card and the tray read

    /// Red: 7 days without a verified backup, or 3 failures in a row. Only red shows in the tray.
    pub fn is_red(&self) -> bool {
        let i = self.inner.lock().unwrap();
        let h = schedule::health(self.env.now_ms(), i.state.last_verified_ms, i.state.failures_in_row);
        i.status.as_ref().is_some_and(may_upload) && i.state.enabled && matches!(h, Health::Overdue | Health::Failing)
    }

    pub fn card_inputs(&self) -> CardInputs {
        let now = self.env.now_ms();
        let group_key_present = self.env.group_key_present();
        let i = self.inner.lock().unwrap();
        CardInputs {
            now_ms: now,
            status: i.status.clone(),
            status_failure: i.status_failure.clone(),
            enabled: i.state.enabled,
            key_confirmed: i.state.key_confirmed,
            group_key_present,
            last_verified_ms: i.state.last_verified_ms,
            failures_in_row: i.state.failures_in_row,
            last_failure: i.last_failure.clone(),
            health: schedule::health(now, i.state.last_verified_ms, i.state.failures_in_row),
            phase: i.phase.clone(),
            progress: i.progress.clone(),
            run_started_ms: i.run_started_ms,
            total_bytes: i.total_bytes,
            wait: i.last_wait,
            busy_elsewhere: i.busy_elsewhere,
            paused: i.paused,
            paused_at: i.paused_at,
            last_test_ms: i.state.last_test_restore_ms,
            last_test_passed: i.last_test_passed,
        }
    }
}
