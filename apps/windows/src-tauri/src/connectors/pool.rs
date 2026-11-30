//! Keeps each connector's Node child alive between polls (perf review item 17).
//!
//! Calendar and Gmail polled by spawning `node.exe`, handshaking, calling one tool and killing it,
//! every 5 minutes per account: a CPU and RAM spike each time. Here one child is kept per
//! (connector, access token) and reused. The token is read by the child from its environment at
//! spawn, so a refreshed token (about hourly) starts a fresh child, exactly the auth as before.
//!
//! - A call that fails because the child died or hung kills it and, if the child had been reused,
//!   retries once on a fresh one (the pooled calls are reads, so a retry is safe).
//! - A child that fails to start, or fails twice in a row, is not started again at once: the wait
//!   doubles from [`Config::backoff_base`] up to [`Config::backoff_max`], and calls in that window
//!   fail fast with [`PoolError::Backoff`].
//! - A child idle for [`Config::idle`] (nothing polled it: locked, asleep, account removed or its
//!   token rotated) is stopped by [`Pool::reap_idle`], so a paused app holds no Node.
//! - [`Pool::shutdown`] stops every child and refuses new calls (exit, before an update installs).
//!
//! Nothing here is Windows- or Tauri-specific; the process work is behind [`Backend`].

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How a child is started, called and stopped.
pub trait Backend: Send + Sync {
    type Id: Copy + Send;
    /// Starts the child and returns its id and the tool names it offers, or why it didn't start.
    fn connect(&self, connector: &str, token: &str) -> Result<(Self::Id, Vec<String>), String>;
    fn call(&self, id: Self::Id, tool: &str, args_json: &str) -> Result<String, CallError>;
    /// Stops the child without waiting on it; it may be hung or dead.
    fn kill(&self, id: Self::Id);
    /// Stops every child it started (bounded), for exit.
    fn kill_all(&self);
}

/// Why one call failed, as the backend sees it.
#[derive(Debug, PartialEq)]
pub enum CallError {
    /// The connector answered with an error: the child is fine and stays.
    Tool(String),
    /// The child died, hung or broke the protocol: it is stopped.
    Transport(String),
}

#[derive(Debug, PartialEq)]
pub enum PoolError {
    /// The child would not start.
    Start(String),
    Tool(String),
    /// The child doesn't offer this tool.
    NoSuchTool(String),
    Transport(String),
    /// A recent failure: not trying again for this long.
    Backoff(Duration),
    /// Whimbrel is quitting.
    Closed,
}

#[derive(Clone, Copy)]
pub struct Config {
    pub idle: Duration,
    pub backoff_base: Duration,
    pub backoff_max: Duration,
}

impl Default for Config {
    fn default() -> Self {
        // Idle just past the 5 minute poll, so a polled child stays and a token that rotated
        // (its old child never polled again) goes within one more cycle.
        Config { idle: Duration::from_secs(7 * 60), backoff_base: Duration::from_secs(10), backoff_max: Duration::from_secs(5 * 60) }
    }
}

struct Child<Id> {
    id: Id,
    tools: Vec<String>,
    last_used: Instant,
}

struct Entry<Id> {
    child: Option<Child<Id>>,
    fails: u32,
    retry_at: Option<Instant>,
}

type Key = (String, String);

pub struct Pool<B: Backend> {
    backend: B,
    cfg: Config,
    entries: Mutex<HashMap<Key, Arc<Mutex<Entry<B::Id>>>>>,
    closed: AtomicBool,
    /// No child starts before this (see `stop_all`).
    held_until: Mutex<Option<Instant>>,
}

impl<B: Backend> Pool<B> {
    pub fn new(backend: B, cfg: Config) -> Self {
        Pool { backend, cfg, entries: Mutex::new(HashMap::new()), closed: AtomicBool::new(false), held_until: Mutex::new(None) }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    /// One tool call on the child for (`connector`, `token`), starting it if it isn't running.
    /// Calls for one account run one at a time; different accounts don't wait on each other.
    pub fn call(&self, connector: &str, token: &str, tool: &str, args_json: &str) -> Result<String, PoolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(PoolError::Closed);
        }
        let entry = self
            .entries
            .lock()
            .unwrap()
            .entry((connector.to_string(), token.to_string()))
            .or_insert_with(|| Arc::new(Mutex::new(Entry { child: None, fails: 0, retry_at: None })))
            .clone();
        let mut entry = entry.lock().unwrap_or_else(|e| e.into_inner());
        for attempt in 0..2 {
            // Re-checked under the entry lock: shutdown takes it too, so a start never outlives it.
            if self.closed.load(Ordering::SeqCst) {
                return Err(PoolError::Closed);
            }
            let reused = entry.child.is_some();
            if !reused {
                let held = self.held_until.lock().unwrap().and_then(|at| at.checked_duration_since(Instant::now()));
                if let Some(wait) = held {
                    return Err(PoolError::Backoff(wait));
                }
                if let Some(wait) = entry.retry_at.and_then(|at| at.checked_duration_since(Instant::now())) {
                    return Err(PoolError::Backoff(wait));
                }
                match self.backend.connect(connector, token) {
                    Ok((id, tools)) => entry.child = Some(Child { id, tools, last_used: Instant::now() }),
                    Err(e) => {
                        self.record_failure(&mut entry);
                        return Err(PoolError::Start(e));
                    }
                }
            }
            let child = entry.child.as_mut().expect("a child is running here");
            if !child.tools.iter().any(|t| t == tool) {
                return Err(PoolError::NoSuchTool(tool.to_string()));
            }
            match self.backend.call(child.id, tool, args_json) {
                Ok(text) => {
                    child.last_used = Instant::now();
                    entry.fails = 0;
                    entry.retry_at = None;
                    return Ok(text);
                }
                Err(CallError::Tool(message)) => {
                    child.last_used = Instant::now();
                    entry.fails = 0;
                    entry.retry_at = None;
                    return Err(PoolError::Tool(message));
                }
                Err(CallError::Transport(message)) => {
                    let dead = entry.child.take().expect("a child is running here");
                    self.backend.kill(dead.id);
                    if reused && attempt == 0 {
                        // The child went stale (crashed or hung since the last poll): once more on a fresh one.
                        continue;
                    }
                    self.record_failure(&mut entry);
                    return Err(PoolError::Transport(message));
                }
            }
        }
        unreachable!("the second attempt always returns")
    }

    fn record_failure(&self, entry: &mut Entry<B::Id>) {
        entry.fails += 1;
        let factor = 1u32 << (entry.fails - 1).min(16);
        let wait = self.cfg.backoff_base.saturating_mul(factor).min(self.cfg.backoff_max);
        entry.retry_at = Some(Instant::now() + wait);
    }

    /// Stops children idle for [`Config::idle`] and forgets entries with nothing running (their
    /// token rotated or the account went away), keeping the ones still backing off. Skips a child
    /// that is in a call right now.
    pub fn reap_idle(&self) {
        let mut entries = self.entries.lock().unwrap();
        let now = Instant::now();
        entries.retain(|_, entry| {
            // Held by a caller between the map and the entry lock: leave it.
            if Arc::strong_count(entry) > 1 {
                return true;
            }
            let Ok(mut e) = entry.try_lock() else { return true };
            if e.child.as_ref().is_some_and(|c| now.duration_since(c.last_used) >= self.cfg.idle) {
                if let Some(child) = e.child.take() {
                    self.backend.kill(child.id);
                }
            }
            let backing_off = e.retry_at.is_some_and(|at| at > now);
            e.child.is_some() || backing_off
        });
    }

    /// Stops every child and refuses further calls (exit).
    pub fn shutdown(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.stop_all(Duration::ZERO);
    }

    /// Stops every child, and starts none for `hold`, so a poll that was in flight does not start a
    /// new one at once. For releasing `node.exe` before an update's installer overwrites it; after
    /// `hold` the next call starts a child again (if the install didn't happen).
    pub fn stop_all(&self, hold: Duration) {
        *self.held_until.lock().unwrap() = (!hold.is_zero()).then(|| Instant::now() + hold);
        let all: Vec<_> = self.entries.lock().unwrap().values().cloned().collect();
        for entry in all {
            // A call in flight holds its entry; it is not waited for (that could be minutes). The
            // backend's `kill_all` below ends its child, and the call fails at once.
            if let Ok(mut e) = entry.try_lock() {
                if let Some(child) = e.child.take() {
                    self.backend.kill(child.id);
                }
            }
        }
        self.backend.kill_all();
        self.entries.lock().unwrap().retain(|_, e| Arc::strong_count(e) > 1);
    }

    /// How many children are running (tests, and the log line when one starts).
    pub fn running(&self) -> usize {
        self.entries.lock().unwrap().values().filter(|e| e.lock().map(|e| e.child.is_some()).unwrap_or(true)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A scripted backend: each call pops the next outcome (default: success echoing the tool).
    #[derive(Default)]
    struct Fake {
        next_id: AtomicUsize,
        connects: AtomicUsize,
        kills: Mutex<Vec<usize>>,
        connect_failures: Mutex<Vec<String>>,
        outcomes: Mutex<Vec<Result<String, CallError>>>,
        killed_all: AtomicBool,
    }

    impl Backend for Arc<Fake> {
        type Id = usize;
        fn connect(&self, _connector: &str, _token: &str) -> Result<(usize, Vec<String>), String> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            if let Some(e) = self.connect_failures.lock().unwrap().pop() {
                return Err(e);
            }
            Ok((self.next_id.fetch_add(1, Ordering::SeqCst), vec!["sync_events".to_string()]))
        }
        fn call(&self, id: usize, tool: &str, _args: &str) -> Result<String, CallError> {
            let mut outcomes = self.outcomes.lock().unwrap();
            if outcomes.is_empty() {
                return Ok(format!("{tool}@{id}"));
            }
            outcomes.remove(0)
        }
        fn kill(&self, id: usize) {
            self.kills.lock().unwrap().push(id);
        }
        fn kill_all(&self) {
            self.killed_all.store(true, Ordering::SeqCst);
        }
    }

    fn pool(cfg: Config) -> (Pool<Arc<Fake>>, Arc<Fake>) {
        let fake = Arc::new(Fake::default());
        (Pool::new(fake.clone(), cfg), fake)
    }

    fn quick() -> Config {
        Config { idle: Duration::from_millis(300), backoff_base: Duration::from_millis(200), backoff_max: Duration::from_millis(500) }
    }

    #[test]
    fn polls_reuse_one_child_instead_of_spawning_each_time() {
        let (pool, fake) = pool(Config::default());
        for _ in 0..5 {
            assert_eq!(pool.call("gmail", "tok", "sync_events", "{}").unwrap(), "sync_events@0");
        }
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1);
        assert_eq!(pool.running(), 1);
    }

    #[test]
    fn a_new_token_or_connector_gets_its_own_child() {
        let (pool, fake) = pool(Config::default());
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        pool.call("gmail", "b", "sync_events", "{}").unwrap();
        pool.call("calendar", "a", "sync_events", "{}").unwrap();
        assert_eq!(fake.connects.load(Ordering::SeqCst), 3);
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        assert_eq!(fake.connects.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn a_tool_error_keeps_the_child() {
        let (pool, fake) = pool(Config::default());
        fake.outcomes.lock().unwrap().push(Err(CallError::Tool("401".into())));
        assert_eq!(pool.call("gmail", "t", "sync_events", "{}"), Err(PoolError::Tool("401".into())));
        assert!(fake.kills.lock().unwrap().is_empty());
        assert!(pool.call("gmail", "t", "sync_events", "{}").is_ok());
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_missing_tool_is_reported_without_a_call() {
        let (pool, _) = pool(Config::default());
        let err = pool.call("gmail", "t", "nope", "{}").unwrap_err();
        assert_eq!(err, PoolError::NoSuchTool("nope".into()));
    }

    #[test]
    fn a_child_that_died_between_polls_is_replaced_and_the_call_retried() {
        let (pool, fake) = pool(Config::default());
        pool.call("gmail", "t", "sync_events", "{}").unwrap();
        fake.outcomes.lock().unwrap().push(Err(CallError::Transport("closed".into())));
        // The stale child is killed and the same call succeeds on a new one, with no error shown.
        assert_eq!(pool.call("gmail", "t", "sync_events", "{}").unwrap(), "sync_events@1");
        assert_eq!(*fake.kills.lock().unwrap(), vec![0]);
        assert_eq!(fake.connects.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_fresh_child_that_fails_is_an_error_and_backs_off() {
        let (pool, fake) = pool(quick());
        fake.outcomes.lock().unwrap().push(Err(CallError::Transport("hung".into())));
        assert_eq!(pool.call("gmail", "t", "sync_events", "{}"), Err(PoolError::Transport("hung".into())));
        assert!(matches!(pool.call("gmail", "t", "sync_events", "{}"), Err(PoolError::Backoff(_))));
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1, "no start while backing off");
        std::thread::sleep(Duration::from_millis(250));
        assert!(pool.call("gmail", "t", "sync_events", "{}").is_ok());
    }

    #[test]
    fn a_child_that_will_not_start_backs_off_longer_each_time_up_to_the_cap() {
        let (pool, fake) = pool(quick());
        let mut waits = Vec::new();
        for _ in 0..4 {
            fake.connect_failures.lock().unwrap().push("spawn failed".into());
            assert_eq!(pool.call("gmail", "t", "sync_events", "{}"), Err(PoolError::Start("spawn failed".into())));
            let Err(PoolError::Backoff(w)) = pool.call("gmail", "t", "sync_events", "{}") else { panic!("expected backoff") };
            waits.push(w);
            std::thread::sleep(w + Duration::from_millis(5));
        }
        assert!(waits[0] <= Duration::from_millis(200));
        assert!(waits[1] > Duration::from_millis(200), "{waits:?}: the wait doubles");
        assert!(waits.iter().all(|w| *w <= Duration::from_millis(500)), "{waits:?}: capped");
    }

    #[test]
    fn success_clears_the_backoff() {
        let (pool, fake) = pool(quick());
        fake.connect_failures.lock().unwrap().push("x".into());
        pool.call("gmail", "t", "sync_events", "{}").unwrap_err();
        std::thread::sleep(Duration::from_millis(250));
        pool.call("gmail", "t", "sync_events", "{}").unwrap();
        fake.outcomes.lock().unwrap().push(Err(CallError::Transport("a".into())));
        // Reused child fails, retry on a fresh one succeeds: no failure recorded, so no backoff after.
        pool.call("gmail", "t", "sync_events", "{}").unwrap();
        assert!(pool.call("gmail", "t", "sync_events", "{}").is_ok());
    }

    #[test]
    fn an_idle_child_is_stopped_and_a_polled_one_is_kept() {
        let (pool, fake) = pool(quick());
        pool.call("gmail", "old", "sync_events", "{}").unwrap();
        std::thread::sleep(Duration::from_millis(350));
        pool.call("gmail", "live", "sync_events", "{}").unwrap();
        pool.reap_idle();
        assert_eq!(pool.running(), 1);
        assert_eq!(*fake.kills.lock().unwrap(), vec![0]);
        // The stopped one starts again on its next poll.
        pool.call("gmail", "old", "sync_events", "{}").unwrap();
        assert_eq!(fake.connects.load(Ordering::SeqCst), 3);
    }

    #[test]
    fn shutdown_stops_every_child_and_refuses_new_calls() {
        let (pool, fake) = pool(Config::default());
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        pool.call("calendar", "b", "sync_events", "{}").unwrap();
        pool.shutdown();
        assert_eq!(fake.kills.lock().unwrap().len(), 2);
        assert!(fake.killed_all.load(Ordering::SeqCst));
        assert_eq!(pool.call("gmail", "a", "sync_events", "{}"), Err(PoolError::Closed));
        assert_eq!(pool.running(), 0);
    }

    #[test]
    fn stop_all_holds_off_new_children_for_a_while() {
        let (pool, fake) = pool(Config::default());
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        pool.stop_all(Duration::from_millis(300));
        assert_eq!(fake.kills.lock().unwrap().len(), 1);
        assert!(matches!(pool.call("gmail", "a", "sync_events", "{}"), Err(PoolError::Backoff(_))));
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1, "nothing started during the hold");
        std::thread::sleep(Duration::from_millis(350));
        assert!(pool.call("gmail", "a", "sync_events", "{}").is_ok());
    }

    #[test]
    fn different_accounts_do_not_wait_on_each_other() {
        // A slow call on one entry must not hold the map lock.
        struct Slow(Arc<Fake>);
        impl Backend for Slow {
            type Id = usize;
            fn connect(&self, c: &str, t: &str) -> Result<(usize, Vec<String>), String> {
                self.0.connect(c, t)
            }
            fn call(&self, id: usize, tool: &str, a: &str) -> Result<String, CallError> {
                if tool == "sync_events" && a == "slow" {
                    std::thread::sleep(Duration::from_millis(300));
                }
                self.0.call(id, tool, a)
            }
            fn kill(&self, id: usize) {
                self.0.kill(id)
            }
            fn kill_all(&self) {}
        }
        let pool = Arc::new(Pool::new(Slow(Arc::new(Fake::default())), Config::default()));
        let p = pool.clone();
        let slow = std::thread::spawn(move || p.call("gmail", "a", "sync_events", "slow"));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        pool.call("gmail", "b", "sync_events", "{}").unwrap();
        assert!(started.elapsed() < Duration::from_millis(200));
        slow.join().unwrap().unwrap();
    }
}
