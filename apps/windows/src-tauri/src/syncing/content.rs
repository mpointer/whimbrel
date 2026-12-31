//! Content sync (plan Task 6): rows flow between this PC and the account's other
//! devices through the Turso data plane, which is what puts Mac rows in this PC's
//! Library and this PC's rows in the Mac's.
//!
//! One call does all of it: `sync_engine::sync_content` (ensure schema, push this
//! device's rows, pull and apply peers' rows, dispatch the outbox), bounded by a 30 s
//! timeout. It `block_on`s a private runtime, so it runs on the store actor thread
//! (plan Decision 1), never in an async task.
//!
//! A round runs when enrollment turns Ready, then every 60 s (the Mac's
//! `ContentSyncCoordinator` cadence, with the same +/-10% jitter), and right after the PC wakes
//! from sleep. It also runs when the main window gets focus or the app is shown again, and a few
//! seconds after a local write. Failed rounds back off 2, 4, 8 and 15 minutes (reset by a good
//! round), as on the Mac.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::live_alerts::QuestionAlerts;
use crate::secrets::SecretStore;
use crate::settings::SettingsFile;
use crate::store_actor::StoreHandle;
use crate::syncing::controller::SyncController;
use crate::syncing::keys;
use crate::l10n::tr;

pub const INTERVAL: Duration = Duration::from_secs(60);
/// The gap between rounds while a peer has more rows waiting than one round pulls, so a
/// backlog drains in about an hour rather than a page a minute. Back to `INTERVAL` once caught up.
pub const CATCH_UP_INTERVAL: Duration = Duration::from_secs(10);
const TICK: Duration = Duration::from_secs(5);
/// A failed round's wait doubles per failure in a row, up to this (the Mac's `SyncTiming.maxBackoffSeconds`).
pub const MAX_BACKOFF: Duration = Duration::from_secs(15 * 60);
/// Spread of the wait between rounds: +/-10%.
const JITTER_FRACTION: f64 = 0.1;
/// Coming back to the app starts a round at once, but not within this long of the last one.
const ACTIVATION_MIN_GAP: Duration = Duration::from_secs(20);
/// While rounds are failing, coming back may retry earlier than the backoff, at most this often.
const ACTIVATION_RETRY_GAP: Duration = Duration::from_secs(120);
/// A local write starts a round this long after the first unsent one; writes in between join it.
const WRITE_DEBOUNCE: Duration = Duration::from_secs(3);
/// Rounds a local write starts are at least this far apart.
const WRITE_MIN_GAP: Duration = Duration::from_secs(10);

/// Perf review item 41: the interval while the PC is idle or on battery (the Mac's
/// `SyncTiming.quietIntervalSeconds`). Coming back to the app and a local write still start a round at once.
pub const QUIET_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// No keyboard or mouse input for this long counts as idle.
const QUIET_AFTER_IDLE: Duration = Duration::from_secs(5 * 60);

/// Idle or on battery, and not recording (a meeting can run with no input).
fn is_quiet(on_ac_power: bool, idle: Duration, recording: bool) -> bool {
    !recording && (!on_ac_power || idle >= QUIET_AFTER_IDLE)
}

/// This PC's state now; unknown power reads as mains (`jobs::on_ac_power`).
fn quiet_now() -> bool {
    is_quiet(crate::jobs::on_ac_power(), crate::capture::session_gate::idle_duration(), memory::background_gate::is_recording_active())
}

/// The wait after `failures` failed rounds in a row: 60 s, then 2, 4, 8 and 15 minutes.
pub fn backoff(failures: u32) -> Duration {
    (INTERVAL * (1u32 << failures.min(4))).min(MAX_BACKOFF)
}

/// `base` spread by +/-10%: `unit` is a random number in 0..1 (clamped).
pub fn jittered(base: Duration, unit: f64) -> Duration {
    let factor = 1.0 - JITTER_FRACTION + 2.0 * JITTER_FRACTION * unit.clamp(0.0, 1.0);
    base.mul_f64(factor).max(Duration::from_secs(1))
}

/// A random number in 0..1 without a dependency: the clock's sub-second part, run through a
/// multiplicative hash, so devices that started together still drift apart.
fn random_unit() -> f64 {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0) as u64;
    let mixed = nanos.wrapping_add(std::process::id() as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    (mixed >> 11) as f64 / (1u64 << 53) as f64
}

/// What wakes the loop before its tick ends: the main window got focus, or a local write was queued.
static ACTIVATED: AtomicBool = AtomicBool::new(false);
static PUSH: AtomicBool = AtomicBool::new(false);
static WAKE: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());

fn wake() {
    *WAKE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    WAKE.1.notify_all();
}

/// The main window got focus or was shown again: sync now (if it has been a while).
pub fn nudge_activation() {
    ACTIVATED.store(true, Ordering::Relaxed);
    wake();
}

/// Something that must reach other devices soon was written outside the content tables (an Away Mode mark,
/// #1283): a round after the local-write debounce. Unlike `nudge_activation`, it is not dropped when a
/// round just ran.
pub fn nudge_push() {
    PUSH.store(true, Ordering::Relaxed);
    wake();
}

/// Sleeps up to `timeout`, less when a nudge fires.
fn wait_for_tick(timeout: Duration) {
    let (lock, cv) = &WAKE;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (mut guard, _) = cv.wait_timeout_while(guard, timeout, |woken| !*woken).unwrap_or_else(|e| e.into_inner());
    *guard = false;
}
/// A wall-clock gap this much longer than a tick means the PC was asleep.
const SLEEP_GAP: Duration = Duration::from_secs(30);
/// How often an unknown peer may trigger a device-list refresh.
const LABEL_REFRESH_MIN: Duration = Duration::from_secs(5 * 60);

/// Whether a failed round looks like the Turso token was refused, which re-auth fixes
/// (the Worker's token lasts one day, and a revoke rotates every device's token).
pub fn is_auth_error(message: &str) -> bool {
    let m = message.to_lowercase();
    ["401", "403", "unauthorized", "forbidden", "jwt", "token expired", "expired token", "authentication"]
        .iter()
        .any(|k| m.contains(k))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    BecameReady,
    Interval,
    Resumed,
    /// The last round left rows to pull.
    CatchUp,
    /// The user came back to the app.
    Activated,
    /// A local write is waiting to be sent.
    LocalWrite,
}

/// When the next round is due. Pure over its inputs, so the cadence is tested.
#[derive(Debug, Default)]
pub struct Schedule {
    last_attempt: Option<Instant>,
    was_ready: bool,
    last_tick_wall: Option<SystemTime>,
    /// The last round left rows to pull (`sync_engine::more_to_pull`).
    catching_up: bool,
    /// Rounds that have failed in a row.
    failures: u32,
    /// The wait before the next regular round (jittered; longer while failing). `None`: `INTERVAL`.
    wait: Option<Duration>,
    activation_pending: bool,
    /// When the first local write not yet sent was seen.
    write_pending_since: Option<Instant>,
    /// The outbox count last seen, to notice a new local write.
    seen_writes: Option<u64>,
    /// Idle or on battery: regular rounds wait at least `QUIET_INTERVAL`.
    quiet: bool,
    /// The jitter's random number from the last round, so the quiet wait is spread too.
    unit: f64,
}

impl Schedule {
    /// Whether the last good round left rows to pull; the next comes after `CATCH_UP_INTERVAL`.
    pub fn set_catching_up(&mut self, on: bool) {
        self.catching_up = on;
    }

    /// How a round ended: a good one resets the backoff, a failed one lengthens it. `unit` is a random
    /// number in 0..1 for the jitter. A failed round never also reads as "rows left to pull".
    pub fn record_outcome(&mut self, ok: bool, unit: f64) {
        self.failures = if ok { 0 } else { self.failures.saturating_add(1) };
        self.wait = Some(jittered(backoff(self.failures), unit));
        self.unit = unit;
        if !ok {
            self.catching_up = false;
        }
    }

    /// Idle or on battery now (read every tick, so coming back to the keyboard restores the normal pace).
    pub fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
    }

    /// The wait before the next regular round: never shorter than a backoff, and at least the
    /// quiet interval while quiet.
    fn regular_wait(&self) -> Duration {
        let wait = self.wait.unwrap_or(INTERVAL);
        if self.quiet { wait.max(jittered(QUIET_INTERVAL, self.unit)) } else { wait }
    }

    pub fn failures(&self) -> u32 {
        self.failures
    }

    /// The app was brought back: a round soon, subject to `ACTIVATION_MIN_GAP`.
    pub fn note_activation(&mut self) {
        self.activation_pending = true;
    }

    /// A push was asked for: due like a local write.
    pub fn note_push(&mut self, now: Instant) {
        self.write_pending_since.get_or_insert(now);
    }

    /// `writes` is the process's running count of queued local writes (`memory::local_write_count`):
    /// a higher number than last time starts the debounce.
    pub fn note_writes(&mut self, writes: u64, now: Instant) {
        if self.seen_writes.is_some_and(|seen| writes > seen) && self.write_pending_since.is_none() {
            self.write_pending_since = Some(now);
        }
        self.seen_writes = Some(writes);
    }

    /// How long the loop may sleep: a tick, or less when a local write's wait ends sooner.
    pub fn next_wait(&self, now: Instant) -> Duration {
        match self.write_pending_since {
            Some(since) => {
                let due = since + WRITE_DEBOUNCE;
                TICK.min(due.saturating_duration_since(now)).max(Duration::from_millis(250))
            }
            None => TICK,
        }
    }

    pub fn decide(&mut self, ready: bool, now: Instant, wall: SystemTime) -> Option<Trigger> {
        // Instant stops while Windows sleeps; the wall clock doesn't. A gap in wall
        // time between ticks is how a resume shows up.
        let resumed = self
            .last_tick_wall
            .and_then(|previous| wall.duration_since(previous).ok())
            .is_some_and(|gap| gap > TICK + SLEEP_GAP);
        self.last_tick_wall = Some(wall);
        if !ready {
            self.was_ready = false;
            self.activation_pending = false;
            self.write_pending_since = None;
            return None;
        }
        let since_last = self.last_attempt.map(|t| now.saturating_duration_since(t));
        let activated = std::mem::take(&mut self.activation_pending)
            && since_last.is_none_or(|gap| gap >= if self.failures == 0 { ACTIVATION_MIN_GAP } else { ACTIVATION_RETRY_GAP });
        // A write waits out its debounce and the gap since the last round. While rounds fail the backoff
        // owns the retry, so it is dropped.
        let write_due = match self.write_pending_since {
            Some(_) if self.failures > 0 => {
                self.write_pending_since = None;
                false
            }
            Some(since) => now.saturating_duration_since(since) >= WRITE_DEBOUNCE && since_last.is_none_or(|gap| gap >= WRITE_MIN_GAP),
            None => false,
        };
        let trigger = if !self.was_ready {
            Some(Trigger::BecameReady)
        } else if resumed {
            Some(Trigger::Resumed)
        } else if activated {
            Some(Trigger::Activated)
        } else if write_due {
            Some(Trigger::LocalWrite)
        } else if self.catching_up && since_last.is_none_or(|gap| gap >= CATCH_UP_INTERVAL) {
            Some(Trigger::CatchUp)
        } else if since_last.is_none_or(|gap| gap >= self.regular_wait()) {
            Some(Trigger::Interval)
        } else {
            None
        };
        self.was_ready = true;
        if trigger.is_some() {
            self.last_attempt = Some(now);
            // Whatever started this round also sends what was waiting.
            self.write_pending_since = None;
        }
        trigger
    }
}

/// Deletes the files of every meeting a pulled tombstone removed since the last call, inside the
/// recordings folder only (core's allowlist). Returns how many meetings' files it deleted.
pub fn delete_forgotten_files(recordings: &std::path::Path) -> usize {
    let forgotten = sync_engine::take_forgotten_meeting_files();
    for files in &forgotten {
        api::retention::delete_all_meeting_files(files, recordings);
    }
    if !forgotten.is_empty() {
        tracing::info!(meetings = forgotten.len(), "deleted the files of meetings another device forgot");
    }
    forgotten.len()
}

/// One round on the store actor. The account key is read from Credential Manager
/// inside the job; `sync` is `sync_engine::sync_content` in production, a fake in tests.
pub fn run_round<F>(store: &StoreHandle, secrets: Arc<dyn SecretStore>, device_id: String, sync: F) -> Result<(), String>
where
    F: FnOnce(&sync::GroupKey, &memory::Store, &str) -> Result<(), String> + Send + 'static,
{
    store
        .call_blocking(move |s| {
            let key = keys::load_group_key(&*secrets)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| tr("This PC doesn't hold the account key yet.", &[]))?;
            // Rows applied from other devices queue outbox work on this thread: they are not local writes.
            let _paused = memory::LocalWriteCountPaused::new();
            sync(&key, s, &device_id)
        })
        .map_err(|e| e.to_string())?
}

/// One settings round (plan 2026-11-04-windows-settings-sync.md): the account key from Credential
/// Manager, then core's push and pull, off the store actor. It runs before the content round and
/// neither one's failure skips the other.
fn settings_round(settings: &Mutex<SettingsFile>, store: &StoreHandle, secrets: &dyn SecretStore, url: &str, token: &str) -> Result<usize, String> {
    let key = keys::load_group_key(secrets)
        .map_err(|e| e.to_string())?
        .ok_or_else(|| tr("This PC doesn't hold the account key yet.", &[]))?;
    super::settings::run_round(settings, store, secrets, |local| {
        api::sync_ops::coordinators::settings_iteration(url, token, &key, local).map_err(|e| e.to_string())
    })
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// A step that lasts this long is stuck: a round is bounded at 30 s, and an idle wait is 60 s.
const STUCK_AFTER: Duration = Duration::from_secs(10 * 60);
/// How often the watchdog looks.
const WATCHDOG_EVERY: Duration = Duration::from_secs(60);

/// What the sync loop is doing and since when, so a watchdog can say in the log when it stops
/// moving (issue 590: the Mac's outbox sent nothing for four days and no log showed why).
#[derive(Debug)]
pub struct Heartbeat {
    step: &'static str,
    since: Instant,
    /// The step the watchdog last reported as stuck, so it says so once.
    reported: Option<(&'static str, Instant)>,
}

impl Heartbeat {
    pub fn new(now: Instant) -> Self {
        Heartbeat { step: "idle", since: now, reported: None }
    }

    pub fn mark(&mut self, step: &'static str, now: Instant) {
        self.step = step;
        self.since = now;
    }

    /// What the watchdog should log now: `Some((step, how long, stuck))` once when a step passes
    /// `STUCK_AFTER` (stuck = true) and once when that stuck step finally ends (stuck = false).
    pub fn check(&mut self, now: Instant) -> Option<(&'static str, Duration, bool)> {
        if let Some((step, since)) = self.reported {
            if (step, since) != (self.step, self.since) {
                self.reported = None;
                return Some((step, self.since.saturating_duration_since(since), false));
            }
            return None;
        }
        let lasted = now.saturating_duration_since(self.since);
        // Idle only lasts long while sync isn't Ready, which the loop logs itself.
        if self.step != "idle" && lasted >= STUCK_AFTER {
            self.reported = Some((self.step, self.since));
            return Some((self.step, lasted, true));
        }
        None
    }
}

/// Logs a sync step that has stopped moving, and when it moves again.
fn start_watchdog(heartbeat: Arc<Mutex<Heartbeat>>) {
    let spawned = std::thread::Builder::new().name("whimbrel-sync-watchdog".into()).spawn(move || loop {
        std::thread::sleep(WATCHDOG_EVERY);
        match heartbeat.lock().unwrap().check(Instant::now()) {
            Some((step, lasted, true)) => tracing::warn!(step, minutes = lasted.as_secs() / 60, "content sync is stuck"),
            Some((step, lasted, false)) => tracing::info!(step, minutes = lasted.as_secs() / 60, "content sync moved on after being stuck"),
            None => {}
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "sync watchdog did not start");
    }
}

/// The outbox after a round, for the round's log line: how many changes wait and how old the
/// oldest is in minutes.
fn backlog_for_log(store: &StoreHandle) -> (i64, Option<i64>) {
    let now = now_ms();
    store
        .call_blocking(move |s| s.outbox_backlog().ok())
        .ok()
        .flatten()
        .map(|b| (b.pending, b.oldest_unix_ms.map(|t| (now - t).max(0) / 60_000)))
        .unwrap_or((0, None))
}

/// Starts the coordinator thread. It lives for the process and does nothing until
/// enrollment is Ready.
/// `skins_root` is this PC's skins folder: after each good round, skins from other devices are written
/// there and this PC's are queued (skins Task 15).
/// After every round, failed ones too (a round can apply rows before it fails), peer question
/// alerts go to `alerts` for the popup.
pub fn start(
    controller: Arc<SyncController>,
    store: StoreHandle,
    secrets: Arc<dyn SecretStore>,
    device_id: String,
    skins_root: PathBuf,
    alerts: Arc<QuestionAlerts>,
    settings: Arc<Mutex<SettingsFile>>,
    recordings: PathBuf,
    paused: Arc<dyn Fn() -> bool + Send + Sync>,
) {
    let spawned = std::thread::Builder::new().name("whimbrel-content-sync".into()).spawn(move || {
        crate::meetings::perf::background_thread();
        let purged = crate::skin_sync::purge_deleted(&skins_root);
        if purged > 0 {
            tracing::info!(purged, "dropped skins deleted over 30 days ago");
        }
        let mut schedule = Schedule::default();
        let mut last_label_refresh: Option<Instant> = None;
        let heartbeat = Arc::new(Mutex::new(Heartbeat::new(Instant::now())));
        start_watchdog(heartbeat.clone());
        let mark = |step: &'static str| heartbeat.lock().unwrap().mark(step, Instant::now());
        let mut was_ready = false;
        let mut was_paused = false;
        loop {
            // Not held when the PC is locked: a meeting just stopped may have notes waiting to leave. After sleep
            // the wall-clock gap in `Schedule::decide` already asks for a round at once.
            wait_for_tick(schedule.next_wait(Instant::now()));
            if ACTIVATED.swap(false, Ordering::Relaxed) {
                schedule.note_activation();
            }
            if PUSH.swap(false, Ordering::Relaxed) {
                schedule.note_push(Instant::now());
            }
            schedule.note_writes(memory::local_write_count(), Instant::now());
            schedule.set_quiet(quiet_now());
            let credentials = controller.ready_credentials();
            // Said once each way, so a long pause shows in the log (issue 590).
            if credentials.is_some() != was_ready {
                was_ready = credentials.is_some();
                if was_ready {
                    tracing::info!("content sync is ready");
                } else {
                    tracing::warn!("content sync paused: sync isn't ready");
                }
            }
            // A restored library waits for "Keep this library": nothing is sent or pulled meanwhile (the Mac gates both
            // rounds at the same point). Said once each way.
            let restore_pause = paused();
            if restore_pause != was_paused {
                was_paused = restore_pause;
                if restore_pause {
                    tracing::warn!("content sync paused: a restored library waits for the person's choice");
                } else {
                    tracing::info!("content sync resumes: the restored library was kept or put back");
                }
            }
            // A pause is the same as not ready to the schedule: a local write waiting for its round is forgotten (not left to
            // wake the loop every few hundred milliseconds for up to 30 days), and the round that follows the pause is the
            // "became ready" one, at once.
            let Some(trigger) = schedule.decide(credentials.is_some() && !restore_pause, Instant::now(), SystemTime::now()) else {
                continue;
            };
            let Some(credentials) = credentials else { continue };
            let (url, token) = (credentials.turso_database_url, credentials.turso_token);
            mark("settings round");
            let settings_round = settings_round(&settings, &store, &*secrets, &url, &token);
            match &settings_round {
                Ok(applied) => tracing::info!(?trigger, applied, "settings sync round ok"),
                Err(e) => tracing::warn!(?trigger, error = %e, "settings sync round failed"),
            }
            // A budget changed on another computer takes effect here at once.
            if matches!(settings_round, Ok(applied) if applied > 0) {
                crate::budget_alert::push(&store, &settings);
            }
            controller.record_settings_result(settings_round.map(|_| now_ms()));
            mark("content round");
            let (outbox_before, _) = backlog_for_log(&store);
            let round_started = Instant::now();
            let result = run_round(&store, secrets.clone(), device_id.clone(), move |key, s, device| {
                let round = sync_engine::sync_content(&url, &token, key, s, device).map_err(|e| e.to_string());
                // A peer's client setting or client delete may have arrived (a failed round may have
                // applied part of a pull): the streaming gate is read again either way.
                api::client_controls::after_sync_round(s);
                round
            });
            mark("after round");
            let (outbox_pending, outbox_oldest_min) = backlog_for_log(&store);
            match &result {
                Ok(()) => tracing::info!(?trigger, outbox_before, outbox_pending, ?outbox_oldest_min, "content sync round ok"),
                Err(e) => tracing::warn!(?trigger, outbox_before, outbox_pending, ?outbox_oldest_min, error = %e, "content sync round failed"),
            }
            // Per peer: rows fetched and applied, the cursor's move and whether the time budget cut the pass.
            tracing::info!(round_ms = round_started.elapsed().as_millis() as u64, pull = %sync_engine::last_pull_stats_json(), "content pull stats");
            // Meetings another device forgot (deletion sync, #584): their rows went in the round,
            // even one that failed later; their files here go now. The list reloads on its own.
            delete_forgotten_files(&recordings);
            crate::commands::notes::tell_changed();
            if let Err(message) = &result {
                if is_auth_error(message) {
                    controller.reauth_now();
                }
            }
            let enabled = settings.lock().unwrap().live_question_enabled();
            let queue = alerts.clone();
            if let Err(e) = store.call_blocking(move |s| queue.after_round(s, enabled, now_ms())) {
                tracing::warn!(error = %e, "question alerts after the sync round failed");
            }
            let ok = result.is_ok();
            if ok {
                // A Start fresh re-push ends once everything has gone up (nothing to do when none is running).
                if let Ok(Err(e)) = store.call_blocking(|s| s.end_start_fresh_repush_if_pushed().map_err(|e| e.to_string())) {
                    tracing::warn!(error = %e, "could not check whether the start fresh re-push finished");
                }
                let root = skins_root.clone();
                if let Err(e) = store.call_blocking(move |s| crate::skin_sync::after_round(s, &root)) {
                    tracing::warn!(error = %e, "skins after the sync round failed");
                }
            }
            schedule.set_catching_up(ok && sync_engine::more_to_pull());
            schedule.record_outcome(ok, random_unit());
            if !ok {
                tracing::info!(failures = schedule.failures(), "content sync backs off");
            }
            controller.record_content_result(result.map(|()| now_ms()));
            // The one-time history indexing runs inside the round; Settings shows how far it has got.
            let indexing = store.call_blocking(sync_engine::kind_backfill_percent).ok().flatten();
            controller.record_kind_backfill_percent(indexing);
            if ok && last_label_refresh.is_none_or(|t| t.elapsed() >= LABEL_REFRESH_MIN) && has_unnamed_peer(&controller, &store) {
                last_label_refresh = Some(Instant::now());
                if let Err(e) = controller.refresh_devices() {
                    tracing::warn!(error = %e, "device list refresh after sync failed");
                }
            }
            mark("idle");
        }
    });
    if let Err(e) = spawned {
        tracing::error!(error = %e, "content sync did not start");
    }
}

/// Whether a recent row came from a device this PC has no name for yet.
fn has_unnamed_peer(controller: &SyncController, store: &StoreHandle) -> bool {
    let ids = store
        .call_blocking(|s| s.recent(200).map(|rows| rows.into_iter().map(|r| r.device_id).collect::<Vec<_>>()).unwrap_or_default())
        .unwrap_or_default();
    ids.iter().any(|id| !controller.can_label(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemorySecrets;

    fn in_memory() -> StoreHandle {
        StoreHandle::spawn(|| memory::Store::open_in_memory().map_err(|e| e.to_string())).unwrap()
    }

    #[test]
    fn a_stuck_round_is_reported_once_then_when_it_moves_on() {
        let t0 = Instant::now();
        let mut h = Heartbeat::new(t0);
        h.mark("content round", t0);
        assert_eq!(h.check(t0 + Duration::from_secs(60)), None, "a minute is normal");
        let stuck = t0 + STUCK_AFTER;
        assert_eq!(h.check(stuck), Some(("content round", STUCK_AFTER, true)));
        assert_eq!(h.check(stuck + WATCHDOG_EVERY), None, "said once");
        let done = stuck + Duration::from_secs(120);
        h.mark("after round", done);
        assert_eq!(h.check(done), Some(("content round", STUCK_AFTER + Duration::from_secs(120), false)));
        assert_eq!(h.check(done + WATCHDOG_EVERY), None);
    }

    #[test]
    fn a_long_idle_is_not_stuck() {
        // Idle lasts as long as sync isn't Ready, which the loop logs itself.
        let t0 = Instant::now();
        let mut h = Heartbeat::new(t0);
        assert_eq!(h.check(t0 + STUCK_AFTER * 6), None);
    }

    #[test]
    fn the_round_log_counts_the_outbox() {
        let store = in_memory();
        assert_eq!(backlog_for_log(&store), (0, None));
    }

    #[test]
    fn auth_shaped_failures_are_recognized() {
        assert!(is_auth_error("settings sync connection failed: HTTP status 401 Unauthorized"));
        assert!(is_auth_error("Hrana: JWT is expired"));
        assert!(!is_auth_error("content sync timed out after 30s"));
        assert!(!is_auth_error("dns error: no such host"));
    }

    #[test]
    fn a_round_runs_on_ready_then_every_minute() {
        let t0 = Instant::now();
        let w0 = SystemTime::now();
        let mut s = Schedule::default();
        assert_eq!(s.decide(false, t0, w0), None, "nothing until enrolled");
        assert_eq!(s.decide(true, t0, w0 + TICK), Some(Trigger::BecameReady));
        assert_eq!(s.decide(true, t0 + Duration::from_secs(30), w0 + Duration::from_secs(35)), None);
        assert_eq!(s.decide(true, t0 + INTERVAL, w0 + INTERVAL + TICK), Some(Trigger::Interval));
    }

    #[test]
    fn a_backlog_runs_rounds_every_ten_seconds_until_caught_up() {
        let t0 = Instant::now();
        let w0 = SystemTime::now();
        let mut s = Schedule::default();
        assert_eq!(s.decide(true, t0, w0), Some(Trigger::BecameReady));
        s.set_catching_up(true);
        assert_eq!(s.decide(true, t0 + TICK, w0 + TICK), None);
        let ten = CATCH_UP_INTERVAL;
        assert_eq!(s.decide(true, t0 + ten, w0 + ten), Some(Trigger::CatchUp));
        // Caught up: back to once a minute.
        s.set_catching_up(false);
        assert_eq!(s.decide(true, t0 + ten + ten, w0 + ten + ten), None);
        // (The wall clock moves a tick, not 50 s, which would read as a wake from sleep.)
        assert_eq!(s.decide(true, t0 + ten + INTERVAL, w0 + ten + ten + TICK), Some(Trigger::Interval));
    }

    fn started() -> (Schedule, Instant, SystemTime) {
        let (t0, w0) = (Instant::now(), SystemTime::now());
        let mut s = Schedule::default();
        assert_eq!(s.decide(true, t0, w0), Some(Trigger::BecameReady));
        s.note_writes(5, t0);
        (s, t0, w0)
    }

    #[test]
    fn failed_rounds_back_off_two_four_eight_then_fifteen_minutes_and_a_good_round_resets() {
        let secs: Vec<u64> = (0..7).map(|f| backoff(f).as_secs()).collect();
        assert_eq!(secs, [60, 120, 240, 480, 900, 900, 900]);
        let (mut s, t0, w0) = started();
        s.record_outcome(false, 0.5);
        s.record_outcome(false, 0.5);
        assert_eq!(s.failures(), 2);
        // Two failures: 240 s. Not due at 200 s, due at 240 s.
        assert_eq!(s.decide(true, t0 + Duration::from_secs(200), w0 + TICK), None);
        assert_eq!(s.decide(true, t0 + Duration::from_secs(240), w0 + TICK * 2), Some(Trigger::Interval));
        s.record_outcome(true, 0.5);
        assert_eq!(s.failures(), 0);
        assert_eq!(s.decide(true, t0 + Duration::from_secs(240) + INTERVAL, w0 + TICK * 3), Some(Trigger::Interval));
    }

    #[test]
    fn a_failed_round_never_reads_as_catching_up() {
        let (mut s, t0, w0) = started();
        s.set_catching_up(true);
        s.record_outcome(false, 0.5);
        assert_eq!(s.decide(true, t0 + CATCH_UP_INTERVAL, w0 + TICK), None, "backing off, not catching up");
    }

    #[test]
    fn quiet_means_idle_five_minutes_or_on_battery_but_never_while_recording() {
        assert!(!is_quiet(true, Duration::from_secs(299), false));
        assert!(is_quiet(true, QUIET_AFTER_IDLE, false));
        assert!(is_quiet(false, Duration::ZERO, false));
        assert!(!is_quiet(false, Duration::from_secs(3600), true), "a meeting can record with no input");
    }

    #[test]
    fn a_quiet_pc_syncs_every_five_minutes_and_coming_back_restores_the_minute() {
        let (mut s, t0, w0) = started();
        s.record_outcome(true, 0.5);
        s.set_quiet(true);
        assert_eq!(s.decide(true, t0 + INTERVAL, w0 + TICK), None, "not after a minute while quiet");
        assert_eq!(s.decide(true, t0 + QUIET_INTERVAL, w0 + TICK * 2), Some(Trigger::Interval));
        // Back at the keyboard two minutes after that round: due on the next tick.
        s.set_quiet(false);
        let back = t0 + QUIET_INTERVAL + Duration::from_secs(120);
        assert_eq!(s.decide(true, back, w0 + TICK * 3), Some(Trigger::Interval));
    }

    #[test]
    fn a_push_asked_for_just_after_a_round_still_goes() {
        let (mut s, t0, w0) = (Schedule::default(), Instant::now(), SystemTime::now());
        assert!(s.decide(true, t0, w0).is_some());
        s.note_push(t0 + Duration::from_secs(1));
        assert_eq!(s.decide(true, t0 + Duration::from_secs(2), w0), None, "too soon after the last round");
        assert_eq!(s.decide(true, t0 + WRITE_MIN_GAP, w0), Some(Trigger::LocalWrite), "kept until it is due");
    }

    #[test]
    fn quiet_never_shortens_a_backoff_or_slows_a_catch_up_write_or_activation() {
        let (mut s, t0, w0) = started();
        for _ in 0..4 {
            s.record_outcome(false, 0.5);
        }
        s.set_quiet(true);
        assert_eq!(s.decide(true, t0 + QUIET_INTERVAL, w0 + TICK), None, "a 15-minute backoff stays 15 minutes");
        let (mut s, t0, w0) = started();
        s.record_outcome(true, 0.5);
        s.set_quiet(true);
        s.set_catching_up(true);
        assert_eq!(s.decide(true, t0 + CATCH_UP_INTERVAL, w0 + TICK), Some(Trigger::CatchUp));
        s.set_catching_up(false);
        let t1 = t0 + CATCH_UP_INTERVAL;
        s.note_activation();
        assert_eq!(s.decide(true, t1 + ACTIVATION_MIN_GAP, w0 + TICK * 2), Some(Trigger::Activated));
        let t2 = t1 + ACTIVATION_MIN_GAP;
        s.note_writes(6, t2);
        assert_eq!(s.decide(true, t2 + WRITE_MIN_GAP, w0 + TICK * 3), Some(Trigger::LocalWrite));
    }

    #[test]
    fn jitter_is_ten_percent_either_way_and_never_zero() {
        assert_eq!(jittered(Duration::from_secs(60), 0.0), Duration::from_secs(54));
        assert_eq!(jittered(Duration::from_secs(60), 0.5), Duration::from_secs(60));
        assert_eq!(jittered(Duration::from_secs(60), 1.0), Duration::from_secs(66));
        assert_eq!(jittered(Duration::from_secs(60), 9.0), Duration::from_secs(66), "clamped");
        assert_eq!(jittered(Duration::ZERO, 0.0), Duration::from_secs(1));
        for _ in 0..50 {
            let u = random_unit();
            assert!((0.0..1.0).contains(&u), "{u}");
        }
    }

    #[test]
    fn the_jittered_wait_sets_when_the_next_round_is_due() {
        let (mut s, t0, w0) = started();
        s.record_outcome(true, 0.0); // 54 s
        assert_eq!(s.decide(true, t0 + Duration::from_secs(53), w0 + TICK), None);
        assert_eq!(s.decide(true, t0 + Duration::from_secs(54), w0 + TICK * 2), Some(Trigger::Interval));
    }

    #[test]
    fn coming_back_to_the_app_syncs_at_once_but_not_twice_in_quick_succession() {
        let (mut s, t0, w0) = started();
        s.note_activation();
        assert_eq!(s.decide(true, t0 + Duration::from_secs(10), w0 + TICK), None, "a round ended 10 s ago");
        let later = t0 + Duration::from_secs(25);
        s.note_activation();
        assert_eq!(s.decide(true, later, w0 + TICK * 2), Some(Trigger::Activated));
        s.note_activation();
        assert_eq!(s.decide(true, later + Duration::from_secs(1), w0 + TICK * 3), None);
    }

    #[test]
    fn while_rounds_fail_activation_retries_no_more_than_every_two_minutes() {
        let (mut s, t0, w0) = started();
        s.record_outcome(false, 0.5);
        s.note_activation();
        assert_eq!(s.decide(true, t0 + Duration::from_secs(60), w0 + TICK), None);
        s.note_activation();
        assert_eq!(s.decide(true, t0 + Duration::from_secs(121), w0 + TICK * 2), Some(Trigger::Activated));
    }

    #[test]
    fn activation_before_sync_is_ready_does_nothing_later() {
        let (t0, w0) = (Instant::now(), SystemTime::now());
        let mut s = Schedule::default();
        s.note_activation();
        assert_eq!(s.decide(false, t0, w0), None);
        assert_eq!(s.decide(true, t0 + TICK, w0 + TICK), Some(Trigger::BecameReady), "the ready round is the first");
        assert_eq!(s.decide(true, t0 + Duration::from_secs(30), w0 + TICK * 2), None, "the old activation is gone");
    }

    #[test]
    fn a_pause_for_a_restore_leaves_no_write_waiting_so_the_loop_does_not_spin_and_the_round_after_it_is_at_once() {
        let (mut s, t0, w0) = started();
        let t = t0 + Duration::from_secs(30);
        s.note_writes(6, t);
        // Paused: the loop passes "not ready" for every tick, however long the pause and however many writes come.
        for i in 0..5u32 {
            let now = t + Duration::from_secs(10 * (i as u64 + 1));
            s.note_writes(7 + i as u64, now);
            assert_eq!(s.decide(false, now, w0 + TICK * (i + 1)), None);
            assert_eq!(s.next_wait(now), TICK, "nothing is waiting, so the loop sleeps a full tick");
        }
        let later = t + Duration::from_secs(120);
        assert_eq!(s.decide(true, later, w0 + TICK * 9), Some(Trigger::BecameReady), "Keep: a round runs at once");
    }

    #[test]
    fn a_local_write_starts_a_round_after_the_debounce_and_writes_in_between_join_it() {
        let (mut s, t0, w0) = started();
        let t = t0 + Duration::from_secs(30);
        s.note_writes(6, t);
        s.note_writes(7, t + Duration::from_secs(1));
        assert_eq!(s.next_wait(t + Duration::from_secs(1)), Duration::from_secs(2));
        assert_eq!(s.decide(true, t + Duration::from_secs(2), w0 + TICK), None);
        assert_eq!(s.decide(true, t + WRITE_DEBOUNCE, w0 + TICK * 2), Some(Trigger::LocalWrite));
        assert_eq!(s.next_wait(t + WRITE_DEBOUNCE), TICK, "nothing left waiting");
        assert_eq!(s.decide(true, t + WRITE_DEBOUNCE + Duration::from_secs(5), w0 + TICK * 3), None, "one round sent both writes");
    }

    #[test]
    fn writes_are_not_sent_more_than_every_ten_seconds() {
        let (mut s, t0, w0) = started();
        s.note_writes(6, t0 + Duration::from_secs(1));
        // Debounce is over at 4 s but the BecameReady round was 4 s ago: wait until 10 s.
        assert_eq!(s.decide(true, t0 + Duration::from_secs(4), w0 + TICK), None);
        assert_eq!(s.decide(true, t0 + WRITE_MIN_GAP, w0 + TICK * 2), Some(Trigger::LocalWrite));
    }

    #[test]
    fn a_write_does_not_cut_into_the_failure_backoff_and_no_write_means_no_round() {
        let (mut s, t0, w0) = started();
        s.note_writes(5, t0 + Duration::from_secs(1));
        assert_eq!(s.next_wait(t0 + Duration::from_secs(1)), TICK, "the count did not move");
        s.record_outcome(false, 0.5);
        s.note_writes(6, t0 + Duration::from_secs(2));
        assert_eq!(s.decide(true, t0 + Duration::from_secs(20), w0 + TICK), None);
        s.record_outcome(true, 0.5);
        assert_eq!(s.decide(true, t0 + Duration::from_secs(25), w0 + TICK * 2), None, "the dropped write is not sent early");
    }

    #[test]
    fn a_wake_from_sleep_syncs_right_away() {
        let t0 = Instant::now();
        let w0 = SystemTime::now();
        let mut s = Schedule::default();
        s.decide(true, t0, w0);
        // Instant barely moved (the PC slept); the wall clock jumped an hour.
        assert_eq!(s.decide(true, t0 + TICK, w0 + Duration::from_secs(3600)), Some(Trigger::Resumed));
    }

    #[test]
    fn losing_and_regaining_ready_syncs_again() {
        let t0 = Instant::now();
        let w0 = SystemTime::now();
        let mut s = Schedule::default();
        s.decide(true, t0, w0);
        assert_eq!(s.decide(false, t0 + TICK, w0 + TICK), None);
        assert_eq!(s.decide(true, t0 + TICK * 2, w0 + TICK * 2), Some(Trigger::BecameReady));
    }

    #[test]
    fn a_round_needs_the_account_key() {
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
        let err = run_round(&in_memory(), secrets, "dev".into(), |_, _, _| Ok(())).unwrap_err();
        assert!(err.contains("account key"), "{err}");
    }

    #[test]
    fn a_round_hands_the_key_store_and_device_to_sync_on_the_actor() {
        let secrets = Arc::new(MemorySecrets::default());
        let key = sync::GroupKey::generate();
        keys::save_group_key(&*secrets, &key).unwrap();
        let expected = key.to_bytes();
        let result = run_round(&in_memory(), secrets, "this-pc".into(), move |k, s, device| {
            assert_eq!(k.to_bytes(), expected);
            assert_eq!(device, "this-pc");
            s.recent(1).map(|_| ()).map_err(|e| e.to_string())
        });
        assert_eq!(result, Ok(()));
    }

    #[test]
    fn sync_failures_come_back_as_messages() {
        let secrets = Arc::new(MemorySecrets::default());
        keys::save_group_key(&*secrets, &sync::GroupKey::generate()).unwrap();
        let result = run_round(&in_memory(), secrets, "d".into(), |_, _, _| Err("HTTP status 401".into()));
        assert!(result.is_err_and(|m| is_auth_error(&m)));
    }
}
