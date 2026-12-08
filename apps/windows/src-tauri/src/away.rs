//! Whether nobody is at the PC: it is going to sleep, the session is locked, or the screen saver is
//! running. The background loops (meeting detection, the Calendar and Gmail polls, the job loops,
//! content sync) check it so a laptop in a bag, or a locked desk, does no polling, and each runs one
//! round when the person comes back.
//!
//! Lock and sleep arrive as notifications from the capture event pump (`capture/events.rs`); the screen
//! saver has none that a plain process can subscribe to cheaply, so it is read (`SPI_GETSCREENSAVERRUNNING`)
//! when somebody asks, and while a loop is held it is re-read every [`AWAY_RECHECK`].
//!
//! A recording is never paused: while one is starting or running, [`Gate::is_away`] says no, whatever the
//! session is doing, so the detector can still see the call end and the work around it keeps going.

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// How often a held loop re-reads the screen saver, which sends no event, when that is all that holds it.
pub const AWAY_RECHECK: Duration = Duration::from_secs(5);
/// How often a loop held by a lock or sleep looks again: coming back wakes it through the condvar, so this
/// only catches a recording that started meanwhile (a calendar meeting that starts itself on a locked PC).
pub const NOTIFIED_RECHECK: Duration = Duration::from_secs(30);

/// Why a [`Gate::sleep`] returned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wake {
    /// The time was up and the person is here: do the next round as usual.
    Timer,
    /// The person came back (unlock, wake, screen saver ended) while the loop slept or was held: do one round now.
    Returned,
}

#[derive(Debug, Default)]
struct State {
    suspended: bool,
    locked: bool,
    /// Counts every away-to-back change of the notified part (lock, sleep), so a sleeper can tell one happened.
    returns: u64,
}

impl State {
    fn notified_away(&self) -> bool {
        self.suspended || self.locked
    }
}

type Probe = Box<dyn Fn() -> bool + Send + Sync>;

/// The shared state and its probes. The process has one ([`gate`]); tests build their own.
pub struct Gate {
    state: Mutex<State>,
    changed: Condvar,
    screensaver: Probe,
    recording: OnceLock<Probe>,
    /// How often a sleep held by the screen saver re-reads it.
    recheck: Duration,
    /// Sleepers that have read their starting point; lets a test flip the state only after one has.
    #[cfg(test)]
    entered: std::sync::atomic::AtomicUsize,
}

impl Gate {
    pub fn new(screensaver: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Gate {
            state: Mutex::new(State::default()), changed: Condvar::new(), screensaver: Box::new(screensaver), recording: OnceLock::new(),
            recheck: AWAY_RECHECK,
            #[cfg(test)]
            entered: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    #[cfg(test)]
    fn with_recheck(mut self, recheck: Duration) -> Self {
        self.recheck = recheck;
        self
    }

    /// What says whether a recording is starting or running. Set once.
    pub fn set_recording_probe(&self, probe: impl Fn() -> bool + Send + Sync + 'static) {
        let _ = self.recording.set(Box::new(probe));
    }

    pub fn set_locked(&self, locked: bool) {
        self.update(|s| s.locked = locked);
    }

    pub fn set_suspended(&self, suspended: bool) {
        self.update(|s| s.suspended = suspended);
    }

    fn update(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let was_away = state.notified_away();
        change(&mut state);
        if was_away && !state.notified_away() {
            state.returns += 1;
        }
        self.changed.notify_all();
    }

    fn recording(&self) -> bool {
        self.recording.get().is_some_and(|probe| probe())
    }

    /// Whether the PC is suspended (asleep), not merely locked or idle. Backups wait on this alone: a locked
    /// screen on power is not asleep.
    pub fn is_suspended(&self) -> bool {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).suspended
    }

    /// Whether the loops should hold: sleeping, locked or on the screen saver, and no recording.
    pub fn is_away(&self) -> bool {
        if self.recording() {
            return false;
        }
        let notified = self.state.lock().unwrap_or_else(|e| e.into_inner()).notified_away();
        notified || (self.screensaver)()
    }

    /// Sleeps for `duration`. Returns early with [`Wake::Returned`] if the person comes back from a lock or
    /// from sleep meanwhile. When the time is up while they are away, it holds until they return, so the
    /// loop's round (which the caller runs next) happens once, on their return, not while they are gone.
    pub fn sleep(&self, duration: Duration) -> Wake {
        let deadline = Instant::now() + duration;
        let returns_at_start = self.state.lock().unwrap_or_else(|e| e.into_inner()).returns;
        #[cfg(test)]
        self.entered.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let mut held = false;
        loop {
            // Read the probes outside the lock: the recording probe takes the meeting controller's own lock.
            let away = self.is_away();
            let state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if state.returns != returns_at_start {
                return Wake::Returned;
            }
            let now = Instant::now();
            let timed_out = now >= deadline;
            if timed_out && !away {
                return if held { Wake::Returned } else { Wake::Timer };
            }
            held |= timed_out;
            // Held by a lock or sleep, coming back wakes the condvar, so only a recording starting needs a look;
            // held by the screen saver alone (no event), re-read it often. Otherwise wait for the time.
            let wait = if !timed_out {
                deadline - now
            } else if state.notified_away() {
                NOTIFIED_RECHECK
            } else {
                self.recheck
            };
            let _ = self.changed.wait_timeout(state, wait).unwrap_or_else(|e| e.into_inner());
        }
    }
}

/// The process's gate.
pub fn gate() -> &'static Gate {
    static GATE: OnceLock<Gate> = OnceLock::new();
    GATE.get_or_init(|| Gate::new(screensaver_running))
}

/// See [`Gate::is_away`].
pub fn is_away() -> bool {
    gate().is_away()
}

/// See [`Gate::is_suspended`].
pub fn is_suspended() -> bool {
    gate().is_suspended()
}

/// See [`Gate::sleep`].
pub fn sleep(duration: Duration) -> Wake {
    gate().sleep(duration)
}

/// See [`Gate::set_recording_probe`].
pub fn set_recording_probe(probe: impl Fn() -> bool + Send + Sync + 'static) {
    gate().set_recording_probe(probe);
}

/// Called by the event pump on lock and unlock.
pub fn note_locked(locked: bool) {
    gate().set_locked(locked);
}

/// Called by the event pump when the PC is going to sleep (`true`) and when it wakes (`false`).
pub fn note_suspended(suspended: bool) {
    gate().set_suspended(suspended);
}

fn screensaver_running() -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETSCREENSAVERRUNNING, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };
    // A Win32 BOOL is a 32-bit integer.
    let mut running: i32 = 0;
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETSCREENSAVERRUNNING,
            0,
            Some(&mut running as *mut i32 as *mut core::ffi::c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_ok() && running != 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    fn gate_without_screensaver() -> Gate {
        Gate::new(|| false)
    }

    /// Waits until a sleeper has started, so the test's next change cannot come before it.
    fn wait_until_entered(g: &Gate) {
        let started = Instant::now();
        while g.entered.load(Ordering::SeqCst) == 0 {
            assert!(started.elapsed() < Duration::from_secs(10), "the sleeper never started");
            std::thread::yield_now();
        }
    }

    #[test]
    fn a_present_person_is_not_away() {
        assert!(!gate_without_screensaver().is_away());
    }

    #[test]
    fn lock_sleep_and_screensaver_each_mean_away() {
        let g = gate_without_screensaver();
        g.set_locked(true);
        assert!(g.is_away());
        g.set_locked(false);
        g.set_suspended(true);
        assert!(g.is_away());
        g.set_suspended(false);
        assert!(!g.is_away());
        assert!(Gate::new(|| true).is_away(), "the screen saver alone");
    }

    #[test]
    fn a_recording_is_never_held() {
        let g = gate_without_screensaver();
        let recording = Arc::new(AtomicBool::new(true));
        let probe = recording.clone();
        g.set_recording_probe(move || probe.load(Ordering::SeqCst));
        g.set_locked(true);
        assert!(!g.is_away(), "locked but recording");
        recording.store(false, Ordering::SeqCst);
        assert!(g.is_away(), "locked, nothing recording");
    }

    #[test]
    fn a_sleep_that_ends_while_present_is_the_timer() {
        assert_eq!(gate_without_screensaver().sleep(Duration::from_millis(20)), Wake::Timer);
    }

    #[test]
    fn a_sleep_ends_early_when_the_person_returns() {
        let g = Arc::new(gate_without_screensaver());
        g.set_locked(true);
        let sleeper = g.clone();
        let started = Instant::now();
        let handle = std::thread::spawn(move || sleeper.sleep(Duration::from_secs(60)));
        wait_until_entered(&g);
        g.set_locked(false);
        assert_eq!(handle.join().unwrap(), Wake::Returned);
        assert!(started.elapsed() < Duration::from_secs(10), "it did not wait out the minute");
    }

    #[test]
    fn a_sleep_that_runs_out_while_away_holds_until_the_person_returns() {
        let g = Arc::new(gate_without_screensaver());
        g.set_suspended(true);
        let sleeper = g.clone();
        let handle = std::thread::spawn(move || sleeper.sleep(Duration::from_millis(30)));
        wait_until_entered(&g);
        std::thread::sleep(Duration::from_millis(150));
        assert!(!handle.is_finished(), "the time is up but the PC is asleep");
        g.set_suspended(false);
        assert_eq!(handle.join().unwrap(), Wake::Returned);
    }

    #[test]
    fn the_screensaver_ending_releases_a_held_sleep() {
        let on = Arc::new(AtomicBool::new(true));
        let probe = on.clone();
        let g = Arc::new(Gate::new(move || probe.load(Ordering::SeqCst)).with_recheck(Duration::from_millis(20)));
        let sleeper = g.clone();
        let handle = std::thread::spawn(move || sleeper.sleep(Duration::from_millis(10)));
        wait_until_entered(&g);
        std::thread::sleep(Duration::from_millis(100));
        assert!(!handle.is_finished());
        on.store(false, Ordering::SeqCst);
        assert_eq!(handle.join().unwrap(), Wake::Returned);
    }

    #[test]
    fn a_return_before_a_sleep_starts_does_not_wake_it() {
        let g = gate_without_screensaver();
        g.set_locked(true);
        g.set_locked(false);
        assert_eq!(g.sleep(Duration::from_millis(20)), Wake::Timer);
    }
}
