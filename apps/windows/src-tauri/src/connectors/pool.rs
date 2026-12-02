//! Keeps one Node child per connector alive between polls, shared by every account (perf review
//! item 17).
//!
//! Calendar and Gmail polled by spawning `node.exe`, handshaking, calling one tool and killing it,
//! every 5 minutes per account: a CPU and RAM spike each time. Then one child was kept per
//! (connector, account), its token in its environment, so three accounts ran five children (about
//! 65 MB each) and every hourly refresh started another. Now there is one child per connector, and
//! each call carries its account's token (`Backend::call`), so a refresh needs no new child.
//!
//! - Calls for different accounts run on the shared child at the same time; nothing is locked
//!   across a call. One account's slow or hung call doesn't hold up the others.
//! - A call that fails because the child died or hung stops it and, if the child had been started
//!   before this call, retries once on a fresh one (the pooled calls are reads, so a retry is safe).
//!   Calls in flight on the same dead child all see it fail; each child has a generation, so only
//!   the first of them stops it and the rest just retry on the new one: it restarts once.
//! - A child that fails to start, or a fresh one that fails, is not started again at once: the wait
//!   doubles from [`Config::backoff_base`] up to [`Config::backoff_max`], and calls in that window
//!   fail fast with [`PoolError::Backoff`]. Only the child's own failures count: an account whose
//!   token Google rejects gets a tool error, and never pauses the other accounts.
//! - A child idle for [`Config::idle`] (nothing polled it: locked, asleep, no accounts) is stopped
//!   by [`Pool::reap_idle`], so a paused app holds no Node.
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
    /// Starts the connector's child and returns its id and the tool names it offers, or why it
    /// didn't start. The child holds no account's token.
    fn connect(&self, connector: &str) -> Result<(Self::Id, Vec<String>), String>;
    /// One call for the account whose access token is `token`. May run while other calls are in
    /// flight on the same child.
    fn call(&self, id: Self::Id, tool: &str, args_json: &str, token: &str) -> Result<String, CallError>;
    /// Stops the child without waiting on it; it may be hung or dead. Calls in flight on it fail.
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
        // Idle just past the 5 minute poll, so a polled child stays and one nothing polls (the PC
        // locked or asleep, every account removed) goes within one more cycle.
        Config { idle: Duration::from_secs(7 * 60), backoff_base: Duration::from_secs(10), backoff_max: Duration::from_secs(5 * 60) }
    }
}

struct Child<Id> {
    id: Id,
    tools: Vec<String>,
    /// Which start of this connector's child this is (see the module notes).
    generation: u64,
    last_used: Instant,
    /// Calls on it right now; the reaper leaves a child with any.
    in_flight: usize,
}

struct Slot<Id> {
    child: Option<Child<Id>>,
    next_generation: u64,
    fails: u32,
    retry_at: Option<Instant>,
}

type Slots<Id> = Mutex<HashMap<String, Arc<Mutex<Slot<Id>>>>>;

pub struct Pool<B: Backend> {
    backend: B,
    cfg: Config,
    /// One slot per connector.
    slots: Slots<B::Id>,
    closed: AtomicBool,
    /// No child starts before this (see `stop_all`).
    held_until: Mutex<Option<Instant>>,
}

impl<B: Backend> Pool<B> {
    pub fn new(backend: B, cfg: Config) -> Self {
        Pool { backend, cfg, slots: Mutex::new(HashMap::new()), closed: AtomicBool::new(false), held_until: Mutex::new(None) }
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    fn slot(&self, connector: &str) -> Arc<Mutex<Slot<B::Id>>> {
        self.slots
            .lock()
            .unwrap()
            .entry(connector.to_string())
            .or_insert_with(|| Arc::new(Mutex::new(Slot { child: None, next_generation: 0, fails: 0, retry_at: None })))
            .clone()
    }

    /// One tool call on `connector`'s shared child for the account whose token is `token`, starting
    /// the child if it isn't running.
    pub fn call(&self, connector: &str, token: &str, tool: &str, args_json: &str) -> Result<String, PoolError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(PoolError::Closed);
        }
        let slot = self.slot(connector);
        for attempt in 0..2 {
            // Under the slot lock: find or start the child, and count this call on it.
            let (id, generation, reused) = {
                let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
                // Re-checked under the slot lock: shutdown takes it too, so a start never outlives it.
                if self.closed.load(Ordering::SeqCst) {
                    return Err(PoolError::Closed);
                }
                let reused = s.child.is_some();
                if !reused {
                    let held = self.held_until.lock().unwrap().and_then(|at| at.checked_duration_since(Instant::now()));
                    if let Some(wait) = held {
                        return Err(PoolError::Backoff(wait));
                    }
                    if let Some(wait) = s.retry_at.and_then(|at| at.checked_duration_since(Instant::now())) {
                        return Err(PoolError::Backoff(wait));
                    }
                    match self.backend.connect(connector) {
                        Ok((id, tools)) => {
                            let generation = s.next_generation;
                            s.next_generation += 1;
                            s.child = Some(Child { id, tools, generation, last_used: Instant::now(), in_flight: 0 });
                        }
                        Err(e) => {
                            self.record_failure(&mut s);
                            return Err(PoolError::Start(e));
                        }
                    }
                }
                let child = s.child.as_mut().expect("a child is running here");
                if !child.tools.iter().any(|t| t == tool) {
                    return Err(PoolError::NoSuchTool(tool.to_string()));
                }
                child.in_flight += 1;
                (child.id, child.generation, reused)
            };

            // The call itself holds no lock, so other accounts' calls run alongside it.
            let outcome = self.backend.call(id, tool, args_json, token);

            let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
            // Still the child this call ran on? (Another caller may have stopped it meanwhile.)
            let current = match s.child.as_mut() {
                Some(child) if child.generation == generation => {
                    child.in_flight -= 1;
                    child.last_used = Instant::now();
                    true
                }
                _ => false,
            };
            match outcome {
                Ok(text) => {
                    s.fails = 0;
                    s.retry_at = None;
                    return Ok(text);
                }
                // The child answered: it is fine, whatever this account's token said.
                Err(CallError::Tool(message)) => return Err(PoolError::Tool(message)),
                Err(CallError::Transport(message)) => {
                    if current {
                        let dead = s.child.take().expect("checked above");
                        self.backend.kill(dead.id);
                    }
                    // The child went stale (crashed or hung since it started), or another call already
                    // replaced it: once more, on the current or a fresh one.
                    if (reused || !current) && attempt == 0 {
                        continue;
                    }
                    self.record_failure(&mut s);
                    return Err(PoolError::Transport(message));
                }
            }
        }
        unreachable!("the second attempt always returns")
    }

    fn record_failure(&self, slot: &mut Slot<B::Id>) {
        slot.fails += 1;
        let factor = 1u32 << (slot.fails - 1).min(16);
        let wait = self.cfg.backoff_base.saturating_mul(factor).min(self.cfg.backoff_max);
        slot.retry_at = Some(Instant::now() + wait);
    }

    /// Stops children idle for [`Config::idle`] with no call in flight, and forgets slots with
    /// nothing running, keeping the ones still backing off.
    pub fn reap_idle(&self) {
        let mut slots = self.slots.lock().unwrap();
        let now = Instant::now();
        slots.retain(|_, slot| {
            let Ok(mut s) = slot.try_lock() else { return true };
            if s.child.as_ref().is_some_and(|c| c.in_flight == 0 && now.duration_since(c.last_used) >= self.cfg.idle) {
                if let Some(child) = s.child.take() {
                    self.backend.kill(child.id);
                }
            }
            let backing_off = s.retry_at.is_some_and(|at| at > now);
            // A caller holding the slot between the map and its lock keeps it.
            s.child.is_some() || backing_off || Arc::strong_count(slot) > 1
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
        let all: Vec<_> = self.slots.lock().unwrap().values().cloned().collect();
        for slot in all {
            // Calls in flight hold no lock; their child is stopped under them and they fail at once.
            let mut s = slot.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(child) = s.child.take() {
                self.backend.kill(child.id);
            }
        }
        self.backend.kill_all();
    }

    /// How many children are running (tests, and the log line when one starts).
    pub fn running(&self) -> usize {
        self.slots.lock().unwrap().values().filter(|s| s.lock().map(|s| s.child.is_some()).unwrap_or(true)).count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// A scripted backend: each call pops the next outcome (default: success echoing the tool, the
    /// child and the token).
    #[derive(Default)]
    struct Fake {
        next_id: AtomicUsize,
        connects: AtomicUsize,
        kills: Mutex<Vec<usize>>,
        connect_failures: Mutex<Vec<String>>,
        outcomes: Mutex<Vec<Result<String, CallError>>>,
        killed_all: AtomicBool,
        /// Children stopped or crashed: a call on one of these fails as a dead pipe would.
        dead: Mutex<Vec<usize>>,
    }

    impl Backend for Arc<Fake> {
        type Id = usize;
        fn connect(&self, _connector: &str) -> Result<(usize, Vec<String>), String> {
            self.connects.fetch_add(1, Ordering::SeqCst);
            if let Some(e) = self.connect_failures.lock().unwrap().pop() {
                return Err(e);
            }
            Ok((self.next_id.fetch_add(1, Ordering::SeqCst), vec!["sync_events".to_string()]))
        }
        fn call(&self, id: usize, tool: &str, _args: &str, token: &str) -> Result<String, CallError> {
            if self.dead.lock().unwrap().contains(&id) {
                return Err(CallError::Transport("pipe closed".into()));
            }
            let mut outcomes = self.outcomes.lock().unwrap();
            if outcomes.is_empty() {
                return Ok(format!("{tool}@{id}/{token}"));
            }
            outcomes.remove(0)
        }
        fn kill(&self, id: usize) {
            self.kills.lock().unwrap().push(id);
            self.dead.lock().unwrap().push(id);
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
            assert_eq!(pool.call("gmail", "tok", "sync_events", "{}").unwrap(), "sync_events@0/tok");
        }
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1);
        assert_eq!(pool.running(), 1);
    }

    #[test]
    fn every_account_shares_its_connectors_one_child_with_its_own_token() {
        let (pool, fake) = pool(Config::default());
        assert_eq!(pool.call("gmail", "a", "sync_events", "{}").unwrap(), "sync_events@0/a");
        assert_eq!(pool.call("gmail", "b", "sync_events", "{}").unwrap(), "sync_events@0/b");
        assert_eq!(pool.call("calendar", "a", "sync_events", "{}").unwrap(), "sync_events@1/a");
        // A refreshed token is just another call: no new child, nothing stopped.
        assert_eq!(pool.call("gmail", "a2", "sync_events", "{}").unwrap(), "sync_events@0/a2");
        assert_eq!(fake.connects.load(Ordering::SeqCst), 2, "one child per connector");
        assert!(fake.kills.lock().unwrap().is_empty());
        assert_eq!(pool.running(), 2);
    }

    #[test]
    fn a_tool_error_keeps_the_child_and_pauses_no_one() {
        let (pool, fake) = pool(Config::default());
        // One account's token is rejected: the child answered, so it stays and nothing backs off.
        fake.outcomes.lock().unwrap().push(Err(CallError::Tool("401".into())));
        assert_eq!(pool.call("gmail", "stale", "sync_events", "{}"), Err(PoolError::Tool("401".into())));
        assert!(fake.kills.lock().unwrap().is_empty());
        assert_eq!(pool.call("gmail", "good", "sync_events", "{}").unwrap(), "sync_events@0/good");
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_missing_tool_is_reported_without_a_call() {
        let (pool, _) = pool(Config::default());
        let err = pool.call("gmail", "t", "nope", "{}").unwrap_err();
        assert_eq!(err, PoolError::NoSuchTool("nope".into()));
    }

    #[test]
    fn a_crash_of_the_shared_child_restarts_it_and_the_call_succeeds() {
        let (pool, fake) = pool(Config::default());
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        fake.dead.lock().unwrap().push(0); // it crashed between polls
        // The stale child is stopped and the same call succeeds on a new one, with no error shown.
        assert_eq!(pool.call("gmail", "b", "sync_events", "{}").unwrap(), "sync_events@1/b");
        assert_eq!(*fake.kills.lock().unwrap(), vec![0]);
        assert_eq!(pool.call("gmail", "a", "sync_events", "{}").unwrap(), "sync_events@1/a", "the next call too");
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
        pool.call("calendar", "a", "sync_events", "{}").unwrap();
        std::thread::sleep(Duration::from_millis(350));
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        pool.reap_idle();
        assert_eq!(pool.running(), 1);
        assert_eq!(*fake.kills.lock().unwrap(), vec![0]);
        // The stopped one starts again on its next poll.
        pool.call("calendar", "a", "sync_events", "{}").unwrap();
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

    /// Wraps the fake: a call whose arguments are "slow" takes 300 ms.
    struct Slow(Arc<Fake>);
    impl Backend for Slow {
        type Id = usize;
        fn connect(&self, c: &str) -> Result<(usize, Vec<String>), String> {
            self.0.connect(c)
        }
        fn call(&self, id: usize, tool: &str, a: &str, token: &str) -> Result<String, CallError> {
            if a == "slow" {
                std::thread::sleep(Duration::from_millis(300));
            }
            self.0.call(id, tool, a, token)
        }
        fn kill(&self, id: usize) {
            self.0.kill(id)
        }
        fn kill_all(&self) {}
    }

    #[test]
    fn two_accounts_call_the_shared_child_at_the_same_time() {
        let fake = Arc::new(Fake::default());
        let pool = Arc::new(Pool::new(Slow(fake.clone()), Config::default()));
        let p = pool.clone();
        let slow = std::thread::spawn(move || p.call("gmail", "a", "sync_events", "slow"));
        std::thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        assert_eq!(pool.call("gmail", "b", "sync_events", "{}").unwrap(), "sync_events@0/b");
        assert!(started.elapsed() < Duration::from_millis(200), "b did not wait for a's call");
        assert_eq!(slow.join().unwrap().unwrap(), "sync_events@0/a");
        assert_eq!(fake.connects.load(Ordering::SeqCst), 1, "both on the one child");
    }

    #[test]
    fn calls_in_flight_on_a_child_that_dies_restart_it_once() {
        let fake = Arc::new(Fake::default());
        let pool = Arc::new(Pool::new(Slow(fake.clone()), Config::default()));
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        // Two slow calls are in flight on child 0 when it dies.
        let calls: Vec<_> = ["a", "b"]
            .into_iter()
            .map(|token| {
                let p = pool.clone();
                std::thread::spawn(move || p.call("gmail", token, "sync_events", "slow"))
            })
            .collect();
        std::thread::sleep(Duration::from_millis(100));
        fake.dead.lock().unwrap().push(0);
        let results: Vec<_> = calls.into_iter().map(|c| c.join().unwrap().unwrap()).collect();
        assert!(results.iter().all(|r| r.starts_with("sync_events@1/")), "{results:?}: both retried on the new child");
        assert_eq!(fake.connects.load(Ordering::SeqCst), 2, "restarted once, not once per call");
        assert_eq!(*fake.kills.lock().unwrap(), vec![0]);
    }

    #[test]
    fn the_reaper_leaves_a_child_with_a_call_in_flight() {
        let fake = Arc::new(Fake::default());
        let cfg = Config { idle: Duration::from_millis(10), ..quick() };
        let pool = Arc::new(Pool::new(Slow(fake.clone()), cfg));
        pool.call("gmail", "a", "sync_events", "{}").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let p = pool.clone();
        let slow = std::thread::spawn(move || p.call("gmail", "b", "sync_events", "slow"));
        std::thread::sleep(Duration::from_millis(50));
        pool.reap_idle();
        assert!(fake.kills.lock().unwrap().is_empty(), "not stopped under a call");
        assert_eq!(slow.join().unwrap().unwrap(), "sync_events@0/b");
    }
}
