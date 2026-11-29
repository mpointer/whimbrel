//! A wake-up for a thread that is only waiting for a state to change, in place of `sleep` and look.
//!
//! The waiter reads [`Signal::generation`] before it checks the state, then calls [`Signal::wait`] with that
//! number: a change between the check and the wait is not lost, because the wait returns at once when the
//! generation has moved. The changer calls [`Signal::notify`] after it changes the state. A timeout is still
//! given, so a waiter that also has a deadline of its own keeps it.

use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub struct Signal {
    generation: Mutex<u64>,
    changed: Condvar,
}

impl Signal {
    pub const fn new() -> Self {
        Signal { generation: Mutex::new(0), changed: Condvar::new() }
    }

    /// The count to hand to [`Signal::wait`]; read it before checking the state.
    pub fn generation(&self) -> u64 {
        *self.generation.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Wakes every waiter.
    pub fn notify(&self) {
        *self.generation.lock().unwrap_or_else(|e| e.into_inner()) += 1;
        self.changed.notify_all();
    }

    /// Waits until [`Signal::notify`] has been called since `seen`, or `timeout` passes. True when it was notified.
    pub fn wait(&self, seen: u64, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut generation = self.generation.lock().unwrap_or_else(|e| e.into_inner());
        while *generation == seen {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            generation = self.changed.wait_timeout(generation, deadline - now).unwrap_or_else(|e| e.into_inner()).0;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn a_wait_with_no_change_runs_out_its_time() {
        let signal = Signal::new();
        let seen = signal.generation();
        let started = Instant::now();
        assert!(!signal.wait(seen, Duration::from_millis(40)));
        assert!(started.elapsed() >= Duration::from_millis(40));
    }

    #[test]
    fn a_change_wakes_a_waiter_early() {
        let signal = Arc::new(Signal::new());
        let seen = signal.generation();
        let waiter = signal.clone();
        let handle = std::thread::spawn(move || waiter.wait(seen, Duration::from_secs(60)));
        std::thread::sleep(Duration::from_millis(30));
        signal.notify();
        assert!(handle.join().unwrap());
    }

    #[test]
    fn a_change_between_the_check_and_the_wait_is_not_lost() {
        let signal = Signal::new();
        let seen = signal.generation();
        signal.notify();
        let started = Instant::now();
        assert!(signal.wait(seen, Duration::from_secs(60)), "already changed");
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
