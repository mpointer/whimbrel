//! The scheduler against a scripted engine: the rules (`decide`, `health`) are core's and run for real, so these
//! tests pin the scheduler against them. Nothing reaches a server. Same cases as the Mac's `BackupSchedulerTests`.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use backup::hosted::{RunOutcome, RunReport};
use backup::http::Status;
use backup::schedule::{Health, Wait};
use backup::Progress;

use super::scheduler::{key, Env, Failure, Phase, RunRequest, Scheduler};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

struct FakeState {
    now: i64,
    kv: HashMap<String, String>,
    signed_in: bool,
    group_key: bool,
    on_ac: bool,
    asleep: bool,
    free_disk: u64,
    scratch: u64,
    status: Result<Status, Failure>,
    results: VecDeque<Result<RunOutcome, Failure>>,
    runs: Vec<RunRequest>,
    status_calls: usize,
    /// A run waits until `release` (or a cancel) while this is set.
    hold: bool,
    release: bool,
    panic_next: bool,
    /// The account ids the recovery key was put under, and what the server answers to the next put.
    puts: Vec<String>,
    put_result: Result<(), Failure>,
    /// The words of the key the server holds, for confirming and replacing; and how many proofs it was sent.
    on_file: Vec<String>,
    proofs: usize,
    /// The next replacement is stored but its answer is lost.
    lose_answer: bool,
    /// What the next test restores answer, how many ran, and whether one waits for a cancel.
    test_results: VecDeque<Result<(), Failure>>,
    tests: usize,
    test_hold: bool,
    metered: bool,
    /// What the next removal calls answer (`Ok(true)` is "done"), and how many were made.
    removal_results: VecDeque<Result<bool, Failure>>,
    removals: usize,
    /// Set while a removal call is made: the backups runs seen since.
    runs_at_removal: Vec<usize>,
}

struct Fake(Mutex<FakeState>);

fn account_that_can_back_up() -> Status {
    Status { available: true, eligible: true, access: "full".into(), ..Status::default() }
}

fn report() -> RunReport {
    RunReport { snapshot_id: "s1".into(), rows: 10, chunks: 4, chunks_uploaded: 4, bytes_uploaded: 100, bytes_stored: 100, soft_cap_reached: false, chunks_checked: 4 }
}

impl Fake {
    fn new() -> Arc<Self> {
        let kv = [(key::ENABLED, "1"), (key::KEY_CONFIRMED, "1")].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        Arc::new(Fake(Mutex::new(FakeState {
            now: NOW,
            kv,
            signed_in: true,
            group_key: true,
            on_ac: true,
            asleep: false,
            free_disk: 1_000_000,
            scratch: 1_000,
            status: Ok(account_that_can_back_up()),
            results: VecDeque::new(),
            runs: Vec::new(),
            status_calls: 0,
            hold: false,
            release: false,
            panic_next: false,
            puts: Vec::new(),
            put_result: Ok(()),
            on_file: Vec::new(),
            proofs: 0,
            lose_answer: false,
            test_results: VecDeque::new(),
            tests: 0,
            test_hold: false,
            metered: false,
            removal_results: VecDeque::new(),
            removals: 0,
            runs_at_removal: Vec::new(),
        })))
    }

    fn with<R>(&self, f: impl FnOnce(&mut FakeState) -> R) -> R {
        f(&mut self.0.lock().unwrap())
    }

    fn set(&self, k: &str, v: &str) {
        self.with(|s| s.kv.insert(k.to_string(), v.to_string()));
    }

    fn get(&self, k: &str) -> Option<String> {
        self.with(|s| s.kv.get(k).cloned())
    }

    fn runs(&self) -> usize {
        self.with(|s| s.runs.len())
    }

    fn status_calls(&self) -> usize {
        self.with(|s| s.status_calls)
    }
}

impl Env for Fake {
    fn now_ms(&self) -> i64 {
        self.with(|s| s.now)
    }
    fn day_key(&self, ms: i64) -> String {
        format!("day-{}", ms.div_euclid(DAY))
    }
    fn kv_get(&self, k: &str) -> Option<String> {
        self.get(k)
    }
    fn kv_set(&self, k: &str, v: Option<&str>) {
        self.with(|s| match v {
            Some(v) => s.kv.insert(k.to_string(), v.to_string()),
            None => s.kv.remove(k),
        });
    }
    fn signed_in(&self) -> bool {
        self.with(|s| s.signed_in)
    }
    fn group_key_present(&self) -> bool {
        self.with(|s| s.group_key)
    }
    fn on_ac(&self) -> bool {
        self.with(|s| s.on_ac)
    }
    fn asleep(&self) -> bool {
        self.with(|s| s.asleep)
    }
    fn metered(&self) -> bool {
        self.with(|s| s.metered)
    }
    fn free_disk_bytes(&self) -> u64 {
        self.with(|s| s.free_disk)
    }
    fn scratch_needed_bytes(&self) -> u64 {
        self.with(|s| s.scratch)
    }
    fn status(&self) -> Result<Status, Failure> {
        self.with(|s| {
            s.status_calls += 1;
            s.status.clone()
        })
    }
    fn put_first_recovery_key(&self, _key: &backup::recovery::RecoveryKey, account_id: &str) -> Result<(), Failure> {
        self.with(|s| {
            s.puts.push(account_id.to_string());
            s.put_result.clone()
        })
    }
    fn replace_recovery_key(&self, current: &backup::recovery::RecoveryKey, new: &backup::recovery::RecoveryKey, _account_id: &str) -> Result<(), Failure> {
        self.with(|s| {
            s.proofs += 1;
            s.put_result.clone()?;
            if current.to_words() != s.on_file {
                return Err(Failure::new("wrong_key", "x"));
            }
            s.on_file = new.to_words();
            if std::mem::take(&mut s.lose_answer) {
                return Err(Failure::new("offline", "x"));
            }
            Ok(())
        })
    }
    fn remove_all(&self) -> Result<bool, Failure> {
        self.with(|s| {
            s.removals += 1;
            let runs = s.runs.len();
            s.runs_at_removal.push(runs);
            s.removal_results.pop_front().unwrap_or(Ok(true))
        })
    }
    fn test_restore(&self, cancel: &AtomicBool) -> Result<(), Failure> {
        self.with(|s| s.tests += 1);
        while self.with(|s| s.test_hold) {
            if cancel.load(Ordering::Relaxed) {
                return Err(Failure::cancelled());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        self.with(|s| s.test_results.pop_front()).unwrap_or(Ok(()))
    }
    fn run(&self, req: &RunRequest, cancel: &AtomicBool, progress: &mut dyn FnMut(&Progress)) -> Result<RunOutcome, Failure> {
        if self.with(|s| {
            s.runs.push(*req);
            std::mem::take(&mut s.panic_next)
        }) {
            panic!("a scripted panic in the run");
        }
        progress(&Progress { table: "meeting".into(), tables_done: 1, tables_total: 4, rows_done: 10 });
        if self.with(|s| s.hold) {
            // A pause arrives as a cancel; `release` lets the test end the run by hand.
            loop {
                if cancel.load(Ordering::Relaxed) {
                    return Err(Failure::cancelled());
                }
                if self.with(|s| s.release) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        }
        self.with(|s| s.results.pop_front()).unwrap_or_else(|| Ok(RunOutcome::Verified(report())))
    }
}

fn setup() -> (Arc<Fake>, Arc<Scheduler>) {
    let fake = Fake::new();
    let scheduler = Scheduler::new(fake.clone());
    (fake, scheduler)
}

fn tick_and_finish(s: &Arc<Scheduler>) {
    s.tick();
    s.finished();
}

fn wait_until(what: &str, f: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_running(fake: &Arc<Fake>, s: &Arc<Scheduler>) {
    wait_until("the run to start", || fake.runs() >= 1 && matches!(s.card_inputs().phase, Phase::Running { .. }));
}

// MARK: When a backup runs

#[test]
fn a_due_backup_runs_once_and_is_recorded_as_verified() {
    let (fake, s) = setup();
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    assert_eq!(fake.get(key::LAST_VERIFIED), Some(NOW.to_string()));
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("1"));
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"));
    let card = s.card_inputs();
    assert_eq!(card.phase, Phase::Idle);
    assert_eq!(card.health, Health::Healthy);
    // Verified a moment ago: nothing is due, so a second look runs nothing.
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    assert_eq!(s.card_inputs().wait, Some(Wait::NotDue));
}

#[test]
fn nothing_runs_until_backups_are_on_and_the_key_is_saved() {
    let (fake, s) = setup();
    fake.with(|f| f.kv.remove(key::ENABLED));
    tick_and_finish(&s);
    assert_eq!(s.card_inputs().wait, Some(Wait::Off));
    fake.set(key::ENABLED, "1");
    fake.with(|f| f.kv.remove(key::KEY_CONFIRMED));
    tick_and_finish(&s);
    assert_eq!(s.card_inputs().wait, Some(Wait::NeedsKey));
    assert_eq!(fake.runs(), 0);
}

/// Ships dark: until the Recovery screen turns backups on, no PC calls `/v1/backup/*`.
#[test]
fn a_scheduler_that_is_off_makes_no_call_to_the_server() {
    let (fake, s) = setup();
    fake.with(|f| f.kv.clear());
    s.tick();
    s.back_up_now();
    s.resume();
    s.finished();
    assert_eq!(fake.status_calls(), 0, "no status read while off");
    assert_eq!(fake.runs(), 0);
}

#[test]
fn nothing_is_due_inside_twenty_hours() {
    let (fake, s) = setup();
    fake.set(key::LAST_VERIFIED, &(NOW - 19 * HOUR).to_string());
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 0);
    assert_eq!(s.card_inputs().wait, Some(Wait::NotDue));
}

#[test]
fn a_backup_due_after_twenty_hours_runs() {
    let (fake, s) = setup();
    fake.set(key::LAST_VERIFIED, &(NOW - 21 * HOUR).to_string());
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    assert_eq!(fake.get(key::LAST_VERIFIED), Some(NOW.to_string()));
}

#[test]
fn a_backup_waits_on_battery_while_asleep_and_when_the_disk_is_too_full() {
    let (fake, s) = setup();
    fake.with(|f| f.on_ac = false);
    tick_and_finish(&s);
    assert_eq!(s.card_inputs().wait, Some(Wait::Power));
    fake.with(|f| {
        f.on_ac = true;
        f.asleep = true;
    });
    tick_and_finish(&s);
    assert_eq!(s.card_inputs().wait, Some(Wait::Asleep));
    fake.with(|f| {
        f.asleep = false;
        f.free_disk = 1_000;
    });
    tick_and_finish(&s);
    // 1.2 times the 1,000 bytes of scratch space.
    assert_eq!(s.card_inputs().wait, Some(Wait::Disk { needed_bytes: 1_200 }));
    assert_eq!(fake.runs(), 0);
}

#[test]
fn signed_out_never_runs() {
    let (fake, s) = setup();
    fake.with(|f| f.signed_in = false);
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 0);
    assert_eq!(fake.status_calls(), 0, "no token, no call");
    assert_eq!(s.card_inputs().status_failure.map(|f| f.code), Some("signed_out".to_string()));
}

#[test]
fn accounts_that_cannot_back_up_never_run() {
    for status in [
        Status { available: false, eligible: true, access: "full".into(), ..Status::default() },
        Status { available: true, eligible: false, access: "full".into(), ..Status::default() },
        Status { available: true, eligible: true, access: "restore_only".into(), ..Status::default() },
    ] {
        let (fake, s) = setup();
        fake.with(|f| f.status = Ok(status));
        tick_and_finish(&s);
        assert_eq!(fake.runs(), 0);
        assert_eq!(s.card_inputs().wait, None, "the card says what the server said, not a wait");
    }
}

#[test]
fn a_missing_sync_key_is_not_a_run_and_not_a_failure_count() {
    let (fake, s) = setup();
    fake.with(|f| f.group_key = false);
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 0);
    assert_eq!(fake.get(key::FAILURES), None);
    assert_eq!(fake.get(key::ATTEMPTS_TODAY), None);
    let card = s.card_inputs();
    assert_eq!(card.last_failure.map(|f| f.code), Some("no_group_key".to_string()));
    assert_eq!(card.failures_in_row, 0);
}

#[test]
fn a_failure_is_recorded_and_backs_off() {
    let (fake, s) = setup();
    fake.with(|f| f.results.push_back(Err(Failure::new("io", "the disk said no"))));
    tick_and_finish(&s);
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("1"));
    assert_eq!(fake.get(key::FAILURE_CODE).as_deref(), Some("io"));
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("1"));
    assert_eq!(fake.get(key::LAST_VERIFIED), None);
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1, "inside the backoff");
    assert!(matches!(s.card_inputs().wait, Some(Wait::Backoff { .. })));
    // The first backoff is 5 minutes.
    fake.with(|f| f.now += 6 * 60 * 1000);
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 2);
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"), "a verified backup clears the count");
    assert_eq!(fake.get(key::FAILURE_CODE), None);
}

#[test]
fn a_long_failure_message_is_cut_before_it_is_kept() {
    let (fake, s) = setup();
    fake.with(|f| f.results.push_back(Err(Failure::new("io", &"x".repeat(900)))));
    tick_and_finish(&s);
    assert_eq!(fake.get(key::FAILURE_MESSAGE).map(|m| m.chars().count()), Some(300));
}

#[test]
fn at_most_six_attempts_a_day() {
    let (fake, s) = setup();
    fake.set(key::ATTEMPTS_DAY, &format!("day-{}", NOW.div_euclid(DAY)));
    fake.set(key::ATTEMPTS_TODAY, "6");
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 0);
    assert_eq!(s.card_inputs().wait, Some(Wait::DailyLimit));
}

#[test]
fn the_attempt_count_starts_again_each_day() {
    let (fake, s) = setup();
    fake.set(key::ATTEMPTS_DAY, &format!("day-{}", NOW.div_euclid(DAY) - 1));
    fake.set(key::ATTEMPTS_TODAY, "6");
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("1"));
}

#[test]
fn a_busy_slot_is_not_a_failure_and_gives_the_attempt_back() {
    let (fake, s) = setup();
    fake.with(|f| f.results.push_back(Ok(RunOutcome::Busy)));
    tick_and_finish(&s);
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("0"));
    assert_eq!(fake.get(key::FAILURES), None);
    assert_eq!(fake.get(key::LAST_VERIFIED), None);
    let card = s.card_inputs();
    assert!(card.busy_elsewhere);
    assert_eq!(card.last_failure, None);
}

#[test]
fn already_done_is_not_a_failure_and_takes_the_servers_time() {
    let (fake, s) = setup();
    let servers_time = NOW - HOUR;
    fake.with(|f| {
        f.status = Ok(Status { last_backup_at: Some(servers_time), ..account_that_can_back_up() });
        f.results.push_back(Ok(RunOutcome::AlreadyDone));
    });
    tick_and_finish(&s);
    assert_eq!(fake.get(key::LAST_VERIFIED), Some(servers_time.to_string()));
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("0"));
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"));
}

#[test]
fn back_up_now_skips_the_twenty_hour_rule_and_the_battery_rule() {
    let (fake, s) = setup();
    fake.set(key::LAST_VERIFIED, &(NOW - HOUR).to_string());
    fake.with(|f| f.on_ac = false);
    s.back_up_now();
    s.finished();
    assert_eq!(fake.runs(), 1);
    assert!(fake.with(|f| f.runs[0].manual));
}

#[test]
fn back_up_now_still_waits_when_signed_out_or_not_set_up() {
    let (fake, s) = setup();
    fake.with(|f| f.signed_in = false);
    s.back_up_now();
    s.finished();
    assert_eq!(fake.runs(), 0);
    fake.with(|f| {
        f.signed_in = true;
        f.kv.remove(key::KEY_CONFIRMED);
    });
    s.back_up_now();
    s.finished();
    assert_eq!(fake.runs(), 0);
    assert_eq!(s.card_inputs().wait, Some(Wait::NeedsKey));
}

#[test]
fn a_second_request_while_one_runs_is_ignored() {
    let (fake, s) = setup();
    fake.with(|f| f.hold = true);
    s.tick();
    wait_running(&fake, &s);
    s.back_up_now();
    s.tick();
    assert_eq!(fake.runs(), 1);
    assert_eq!(s.card_inputs().phase, Phase::Running { manual: false });
    assert_eq!(s.card_inputs().progress.map(|p| p.tables_done), Some(1));
    fake.with(|f| f.release = true);
    s.finished();
    assert_eq!(fake.runs(), 1);
}

// MARK: Pause

#[test]
fn pause_stops_the_run_keeps_no_failure_and_holds_scheduled_runs() {
    let (fake, s) = setup();
    fake.with(|f| f.hold = true);
    s.tick();
    wait_running(&fake, &s);
    s.pause();
    s.finished();
    assert_eq!(fake.get(key::PAUSED).as_deref(), Some("1"));
    // One of the four tables was done, of the 1,000 bytes of library.
    assert_eq!(fake.get(key::PAUSED_PROGRESS).as_deref(), Some("250/1000"));
    assert_eq!(fake.get(key::FAILURES), None);
    assert_eq!(fake.get(key::ATTEMPTS_TODAY).as_deref(), Some("0"), "a pause gives the attempt back");
    let card = s.card_inputs();
    assert!(card.paused);
    assert_eq!(card.paused_at, Some((250, 1000)));
    assert_eq!(card.last_failure, None);
    // A scheduled look does nothing while paused; Resume runs.
    fake.with(|f| {
        f.hold = false;
        f.release = true;
    });
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    s.resume();
    s.finished();
    assert_eq!(fake.runs(), 2);
    assert_eq!(fake.get(key::PAUSED), None);
    assert_eq!(fake.get(key::PAUSED_PROGRESS), None);
    assert!(!s.card_inputs().paused);
}

#[test]
fn a_pause_survives_a_restart() {
    let (fake, s) = setup();
    fake.set(key::PAUSED, "1");
    fake.set(key::PAUSED_PROGRESS, "100/400");
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 0);
    let card = s.card_inputs();
    assert!(card.paused);
    assert_eq!(card.paused_at, Some((100, 400)));
}

#[test]
fn shutdown_cancels_a_running_backup_and_waits_for_it() {
    let (fake, s) = setup();
    fake.with(|f| f.hold = true);
    s.tick();
    wait_running(&fake, &s);
    s.shutdown();
    assert_eq!(s.card_inputs().phase, Phase::Idle);
    assert_eq!(fake.get(key::PAUSED).as_deref(), Some("1"));
}

#[test]
fn a_panic_in_the_run_does_not_leave_the_scheduler_running() {
    let (fake, s) = setup();
    fake.with(|f| f.panic_next = true);
    tick_and_finish(&s);
    assert_eq!(s.card_inputs().phase, Phase::Idle);
    assert_eq!(fake.get(key::FAILURE_CODE).as_deref(), Some("internal"));
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("1"));
}

// MARK: What the card and the tray read

#[test]
fn only_red_shows_in_the_tray() {
    let (fake, s) = setup();
    // Asleep: a look loads the state and the status but runs nothing.
    fake.with(|f| f.asleep = true);
    fake.set(key::LAST_VERIFIED, &(NOW - 3 * DAY).to_string());
    s.tick();
    assert_eq!(s.card_inputs().health, Health::Behind);
    assert!(!s.is_red(), "amber is not red");
    fake.set(key::LAST_VERIFIED, &(NOW - 8 * DAY).to_string());
    s.tick();
    assert!(s.is_red());
    fake.set(key::LAST_VERIFIED, &NOW.to_string());
    fake.set(key::FAILURES, "3");
    s.tick();
    assert_eq!(s.card_inputs().health, Health::Failing);
    assert!(s.is_red());
}

#[test]
fn red_never_shows_for_an_account_that_cannot_back_up() {
    let (fake, s) = setup();
    fake.with(|f| {
        f.asleep = true;
        f.status = Ok(Status { available: true, eligible: false, access: "none".into(), ..Status::default() });
    });
    fake.set(key::LAST_VERIFIED, &(NOW - 30 * DAY).to_string());
    s.tick();
    assert!(!s.is_red());
}

#[test]
fn the_recovery_key_being_saved_turns_backups_on_and_looks_at_once() {
    let (fake, s) = setup();
    fake.with(|f| f.kv.clear());
    s.recovery_key_saved();
    s.finished();
    assert_eq!(fake.get(key::ENABLED).as_deref(), Some("1"));
    assert_eq!(fake.get(key::KEY_CONFIRMED).as_deref(), Some("1"));
    assert_eq!(fake.runs(), 1);
}

fn first_key_setup() -> (Arc<Fake>, Arc<Scheduler>) {
    let (fake, s) = setup();
    fake.with(|f| {
        f.kv.clear();
        f.status = Ok(Status { account_id: "acct-1".into(), ..account_that_can_back_up() });
    });
    (fake, s)
}

fn a_key() -> backup::recovery::RecoveryKey {
    backup::recovery::RecoveryKey::generate()
}

#[test]
fn a_saved_first_key_is_put_under_the_servers_account_id_and_only_then_backups_start() {
    use super::scheduler::SaveKey;
    let (fake, s) = first_key_setup();
    assert_eq!(s.save_recovery_key(&a_key()), SaveKey::Saved);
    s.finished();
    assert_eq!(fake.with(|f| f.puts.clone()), vec!["acct-1".to_string()]);
    assert_eq!(fake.get(key::ENABLED).as_deref(), Some("1"));
    assert_eq!(fake.get(key::KEY_CONFIRMED).as_deref(), Some("1"));
}

#[test]
fn a_key_the_server_does_not_take_never_turns_backups_on() {
    use super::scheduler::SaveKey;
    for (code, want) in [("proof_required", SaveKey::AlreadySaved), ("offline", SaveKey::Unreachable), ("no_group_key", SaveKey::NoSyncKey), ("server_error", SaveKey::Failed)] {
        let (fake, s) = first_key_setup();
        fake.with(|f| f.put_result = Err(Failure::new(code, "x")));
        assert_eq!(s.save_recovery_key(&a_key()), want, "{code}");
        assert_eq!(fake.get(key::ENABLED), None, "{code}");
        assert_eq!(fake.get(key::KEY_CONFIRMED), None, "{code}");
        assert_eq!(fake.runs(), 0, "{code}");
    }
}

#[test]
fn an_account_that_already_has_a_key_is_not_written_to() {
    use super::scheduler::SaveKey;
    let (fake, s) = first_key_setup();
    fake.with(|f| {
        f.status = Ok(Status {
            account_id: "acct-1".into(),
            recovery_key: backup::http::RecoveryKeyStatus { exists: true, ..Default::default() },
            ..account_that_can_back_up()
        })
    });
    assert_eq!(s.save_recovery_key(&a_key()), SaveKey::AlreadySaved);
    assert!(fake.with(|f| f.puts.is_empty()));
    assert_eq!(fake.get(key::ENABLED), None);
}

#[test]
fn no_sync_key_or_no_sign_in_or_no_account_id_means_no_put() {
    use super::scheduler::SaveKey;
    let (fake, s) = first_key_setup();
    fake.with(|f| f.group_key = false);
    assert_eq!(s.save_recovery_key(&a_key()), SaveKey::NoSyncKey);
    fake.with(|f| {
        f.group_key = true;
        f.signed_in = false;
    });
    assert_eq!(s.save_recovery_key(&a_key()), SaveKey::Unreachable);
    fake.with(|f| {
        f.signed_in = true;
        f.status = Ok(account_that_can_back_up());
    });
    assert_eq!(s.save_recovery_key(&a_key()), SaveKey::Unreachable, "a status with no account id cannot name the blob");
    assert!(fake.with(|f| f.puts.is_empty()));
    assert_eq!(fake.get(key::ENABLED), None);
}

// The Recovery screen's commands over the same scheduler: what the screen can and cannot make happen.
mod recovery_screen {
    use super::*;
    use crate::commands::backup_recovery::{begin, confirm, prove, RecoveryBegun, RecoveryConfirmed, RecoveryGiven, RecoveryProved, RecoveryState};

    fn open() -> (Arc<Fake>, Arc<Scheduler>, RecoveryState, Vec<String>, Vec<usize>) {
        let (fake, s) = first_key_setup();
        s.refresh_status();
        let session = RecoveryState::default();
        let RecoveryBegun::Words { words, .. } = begin(Some(&s), &session) else { panic!("expected words") };
        let positions = session.0.lock().unwrap().ask().unwrap().to_vec();
        (fake, s, session, words, positions)
    }

    fn typed(words: &[String], positions: &[usize]) -> Vec<String> {
        positions.iter().map(|p| words[p - 1].clone()).collect()
    }

    #[test]
    fn the_screen_opens_with_24_words_only_for_an_account_that_can_save_one() {
        let (fake, s) = first_key_setup();
        let session = RecoveryState::default();
        assert!(matches!(begin(None, &session), RecoveryBegun::Unavailable), "no scheduler");
        assert!(matches!(begin(Some(&s), &session), RecoveryBegun::Unavailable), "the server has not said anything yet");
        s.refresh_status();
        let RecoveryBegun::Words { words, min_passphrase_chars } = begin(Some(&s), &session) else { panic!() };
        assert_eq!((words.len(), min_passphrase_chars), (24, 12));
        fake.with(|f| f.group_key = false);
        assert!(matches!(begin(Some(&s), &session), RecoveryBegun::NoSyncKey));
        fake.with(|f| {
            f.group_key = true;
            f.status = Ok(Status {
                account_id: "acct-1".into(),
                recovery_key: backup::http::RecoveryKeyStatus { exists: true, ..Default::default() },
                ..account_that_can_back_up()
            })
        });
        s.refresh_status();
        assert!(matches!(begin(Some(&s), &session), RecoveryBegun::AlreadySaved));
        assert!(!session.0.lock().unwrap().is_open(), "an account with a key leaves no words behind");
    }

    #[test]
    fn a_wrong_word_makes_no_call_to_the_server_and_starts_nothing() {
        let (fake, s, session, words, positions) = open();
        let mut wrong = typed(&words, &positions);
        wrong[2] = "not-the-word".into();
        assert_eq!(confirm(Some(&s), &session, &wrong), RecoveryConfirmed::Wrong);
        assert_eq!(confirm(Some(&s), &session, &wrong[..2]), RecoveryConfirmed::Wrong, "two words are not three");
        assert!(fake.with(|f| f.puts.is_empty()));
        assert_eq!(fake.get(key::ENABLED), None);
        assert_eq!(fake.runs(), 0);
    }

    #[test]
    fn the_right_words_store_the_key_start_backups_and_wipe_the_session() {
        let (fake, s, session, words, positions) = open();
        assert_eq!(confirm(Some(&s), &session, &typed(&words, &positions)), RecoveryConfirmed::Saved);
        s.finished();
        assert_eq!(fake.with(|f| f.puts.clone()), vec!["acct-1".to_string()]);
        assert_eq!(fake.get(key::KEY_CONFIRMED).as_deref(), Some("1"));
        assert!(!session.0.lock().unwrap().is_open(), "the key is gone from the shell");
        assert_eq!(confirm(Some(&s), &session, &typed(&words, &positions)), RecoveryConfirmed::NotOpen, "a second Check does nothing");
        assert_eq!(fake.with(|f| f.puts.len()), 1);
    }

    #[test]
    fn a_server_that_cannot_be_reached_leaves_the_words_to_try_again() {
        let (fake, s, session, words, positions) = open();
        fake.with(|f| f.put_result = Err(Failure::new("offline", "no internet")));
        assert_eq!(confirm(Some(&s), &session, &typed(&words, &positions)), RecoveryConfirmed::Unreachable);
        assert_eq!(fake.get(key::KEY_CONFIRMED), None);
        assert!(session.0.lock().unwrap().is_open());
        fake.with(|f| f.put_result = Ok(()));
        assert_eq!(confirm(Some(&s), &session, &typed(&words, &positions)), RecoveryConfirmed::Saved);
    }

    #[test]
    fn cancel_and_a_closed_screen_confirm_nothing() {
        let (fake, s, session, words, positions) = open();
        session.0.lock().unwrap().clear();
        assert_eq!(confirm(Some(&s), &session, &typed(&words, &positions)), RecoveryConfirmed::NotOpen);
        assert!(fake.with(|f| f.puts.is_empty()));
        assert_eq!(fake.get(key::ENABLED), None);
    }

    /// An account whose key was saved by another computer: this one has not confirmed it, so backups are off here.
    fn key_on_file() -> (Arc<Fake>, Arc<Scheduler>, RecoveryState, backup::recovery::RecoveryKey) {
        let (fake, s) = first_key_setup();
        let key = a_key();
        fake.with(|f| {
            f.on_file = key.to_words();
            f.status = Ok(Status {
                account_id: "acct-1".into(),
                recovery_key: backup::http::RecoveryKeyStatus { exists: true, reconfirm_needed: true, ..Default::default() },
                ..account_that_can_back_up()
            })
        });
        s.refresh_status();
        (fake, s, RecoveryState::default(), key)
    }

    fn words_of(key: &backup::recovery::RecoveryKey) -> RecoveryGiven {
        RecoveryGiven::Words { words: key.to_words() }
    }

    #[test]
    fn confirming_the_key_on_file_turns_backups_on_and_keeps_the_key() {
        let (fake, s, session, key) = key_on_file();
        assert!(matches!(prove(Some(&s), &session, words_of(&key), false), RecoveryProved::Confirmed));
        s.finished();
        assert_eq!(fake.with(|f| (f.on_file.clone(), f.proofs)), (key.to_words(), 1));
        assert_eq!(fake.get(key::KEY_CONFIRMED).as_deref(), Some("1"));
        assert!(!session.0.lock().unwrap().is_open());
    }

    #[test]
    fn the_recovery_file_confirms_too_and_a_wrong_passphrase_is_not_sent() {
        let (fake, s, session, key) = key_on_file();
        session.0.lock().unwrap().set_file(zeroize::Zeroizing::new(key.sealed_file("a long enough passphrase").unwrap()));
        let file = |p: &str| RecoveryGiven::File { passphrase: p.into() };
        assert!(matches!(prove(Some(&s), &session, file("another long passphrase"), false), RecoveryProved::WrongPassphrase));
        assert_eq!(fake.with(|f| f.proofs), 0);
        assert!(matches!(prove(Some(&s), &session, file("a long enough passphrase"), false), RecoveryProved::Confirmed));
        assert!(session.0.lock().unwrap().file().is_none(), "the file's text is dropped");
    }

    #[test]
    fn a_typing_mistake_is_never_sent_so_it_costs_no_try() {
        let (fake, s, session, key) = key_on_file();
        let mut words = key.to_words();
        words[4] = "notaword".into();
        assert!(matches!(prove(Some(&s), &session, RecoveryGiven::Words { words }, false), RecoveryProved::BadWord { position: 5 }));
        let short = key.to_words()[..23].to_vec();
        assert!(matches!(prove(Some(&s), &session, RecoveryGiven::Words { words: short }, false), RecoveryProved::BadChecksum));
        assert_eq!(fake.with(|f| f.proofs), 0);
    }

    #[test]
    fn a_key_that_is_not_confirmed_never_turns_backups_on() {
        let (fake, s, session, key) = key_on_file();
        for replace in [false, true] {
            assert!(matches!(prove(Some(&s), &session, words_of(&a_key()), replace), RecoveryProved::WrongKey));
        }
        let mut paused = Failure::new("recovery_paused", "x");
        paused.retry_after_s = Some(600);
        fake.with(|f| f.put_result = Err(paused));
        assert!(matches!(prove(Some(&s), &session, words_of(&key), false), RecoveryProved::Paused { retry_after_s: Some(600) }));
        fake.with(|f| f.put_result = Err(Failure::new("offline", "x")));
        assert!(matches!(prove(Some(&s), &session, words_of(&key), false), RecoveryProved::Unreachable));
        assert_eq!(fake.get(key::KEY_CONFIRMED), None);
        assert_eq!(fake.runs(), 0);
        assert!(!session.0.lock().unwrap().is_open(), "no new words were made");
    }

    fn replacing() -> (Arc<Fake>, Arc<Scheduler>, RecoveryState, backup::recovery::RecoveryKey, Vec<String>, Vec<String>) {
        let (fake, s, session, key) = key_on_file();
        let RecoveryProved::NewWords { words, .. } = prove(Some(&s), &session, words_of(&key), true) else { panic!("expected new words") };
        s.finished();
        let positions = session.0.lock().unwrap().ask().unwrap().to_vec();
        let check = typed(&words, &positions);
        (fake, s, session, key, words, check)
    }

    #[test]
    fn replacing_stores_the_new_key_only_after_its_words_are_typed_back() {
        let (fake, s, session, key, words, check) = replacing();
        assert_ne!(words, key.to_words());
        assert_eq!(confirm(Some(&s), &session, &["no".into(), "no".into(), "no".into()]), RecoveryConfirmed::Wrong);
        assert_eq!(fake.with(|f| f.on_file.clone()), key.to_words(), "the old key still works until then");
        assert_eq!(confirm(Some(&s), &session, &check), RecoveryConfirmed::Saved);
        assert_eq!(fake.with(|f| f.on_file.clone()), words);
        let guard = session.0.lock().unwrap();
        assert!(!guard.is_open() && guard.current().is_none(), "both keys are gone from the shell");
    }

    #[test]
    fn a_replacement_whose_answer_was_lost_is_found_saved_on_the_next_try() {
        let (fake, s, session, _key, words, check) = replacing();
        fake.with(|f| f.lose_answer = true);
        assert_eq!(confirm(Some(&s), &session, &check), RecoveryConfirmed::Unreachable);
        assert_eq!(fake.with(|f| f.on_file.clone()), words, "the server has the new key, and this PC does not know it");
        assert_eq!(confirm(Some(&s), &session, &check), RecoveryConfirmed::Saved);
    }

    #[test]
    fn a_first_save_after_a_closed_replacement_does_not_reuse_its_key() {
        let (fake, s, session, _key, words, _check) = replacing();
        fake.with(|f| f.status = Ok(Status { account_id: "acct-1".into(), ..account_that_can_back_up() }));
        s.refresh_status();
        let RecoveryBegun::Words { words: first, .. } = begin(Some(&s), &session) else { panic!("expected words") };
        assert_ne!(first, words);
        assert!(session.0.lock().unwrap().current().is_none());
    }

    #[test]
    fn what_goes_back_to_the_screen_never_holds_the_words() {
        let (_fake, s, session, words, positions) = open();
        let outcome = confirm(Some(&s), &session, &typed(&words, &positions));
        // The exact reply, not a search for each word: "kind" and "save" can be recovery words, and both are in it.
        assert_eq!(serde_json::to_string(&outcome).unwrap(), r#"{"kind":"saved"}"#);
    }
}

/// The `kv` keys are the Mac's, so a restored library carries its backup history across.
#[test]
fn the_kv_keys_are_the_macs() {
    assert_eq!(
        [
            key::ENABLED,
            key::KEY_CONFIRMED,
            key::LAST_VERIFIED,
            key::LAST_ATTEMPT,
            key::ATTEMPTS_TODAY,
            key::ATTEMPTS_DAY,
            key::FAILURES,
            key::FAILURE_CODE,
            key::FAILURE_MESSAGE,
            key::PAUSED,
            key::PAUSED_PROGRESS,
            key::LAST_TEST_RESTORE
        ],
        [
            "backup:enabled",
            "backup:key_confirmed",
            "backup:last_verified_at",
            "backup:last_attempt",
            "backup:attempts_today",
            "backup:attempts_day",
            "backup:failures_in_row",
            "backup:last_failure_code",
            "backup:last_failure_message",
            "backup:paused",
            "backup:paused_progress",
            "backup:last_test_restore"
        ]
    );
}

// MARK: The card

/// Opening the card is the one thing that reads status while backups are off, so a Free account sees the
/// server's reason (the Mac does the same).
#[test]
fn opening_the_card_reads_the_status_even_while_backups_are_off() {
    let (fake, s) = setup();
    fake.with(|f| f.kv.clear());
    s.open_card();
    assert_eq!(fake.status_calls(), 1);
    let card = s.card_inputs();
    assert!(card.status.is_some());
    assert!(!card.enabled);
    // A second look an hour or less later reuses the answer.
    s.open_card();
    assert_eq!(fake.status_calls(), 1);
    fake.with(|f| f.now += 2 * HOUR);
    s.open_card();
    assert_eq!(fake.status_calls(), 2);
    assert_eq!(fake.runs(), 0, "opening the card never backs up");
}

#[test]
fn try_again_after_a_failure_backs_up_again_and_otherwise_just_looks() {
    let (fake, s) = setup();
    fake.with(|f| f.results.push_back(Err(Failure::new("offline", "no internet"))));
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    // A failed run is run again at once, past the backoff: that is what the button is for.
    s.try_again();
    s.finished();
    assert_eq!(fake.runs(), 2);
    assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"));
    // Nothing failed: Try again is one more look, and a verified backup means nothing is due.
    s.try_again();
    s.finished();
    assert_eq!(fake.runs(), 2);
}

// MARK: The backup before a restore over a library (c4c)

fn setup_with_an_older_backup() -> (Arc<Fake>, Arc<Scheduler>) {
    let (fake, s) = setup();
    fake.set(key::LAST_VERIFIED, &(NOW - 2 * HOUR).to_string());
    fake.with(|f| f.now = NOW);
    (fake, s)
}

#[test]
fn before_a_restore_a_backup_that_verifies_lets_it_go_on() {
    let (fake, s) = setup_with_an_older_backup();
    assert!(s.back_up_before_restore());
    assert_eq!(fake.runs(), 1, "the backup ran even though one was verified two hours ago");
    assert_eq!(fake.get(key::LAST_VERIFIED), Some(NOW.to_string()), "and it is newer than the one before");
}

#[test]
fn before_a_restore_a_failed_backup_stops_it() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.results.push_back(Err(Failure::new("offline", "no network"))));
    assert!(!s.back_up_before_restore());
    assert_eq!(fake.runs(), 1);
}

#[test]
fn before_a_restore_a_run_that_another_computer_held_up_does_not_count() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.results.push_back(Ok(RunOutcome::Busy)));
    assert!(!s.back_up_before_restore(), "no new verified backup, so the restore stops");
}

#[test]
fn before_a_restore_an_account_that_cannot_upload_needs_no_backup() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.status = Ok(Status { available: true, eligible: false, access: "restore_only".into(), ..Status::default() }));
    assert!(s.back_up_before_restore(), "the library set aside whole is the net");
    assert_eq!(fake.runs(), 0, "no call to upload");
}

#[test]
fn before_a_restore_a_server_that_says_no_upload_needs_no_backup_but_an_unreachable_one_does() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.status = Err(Failure::new("not_rolled_out", "")));
    assert!(s.back_up_before_restore());
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.status = Err(Failure::new("offline", "")));
    assert!(!s.back_up_before_restore(), "an account that may be able to upload but cannot be reached is not let through");
    assert_eq!(fake.runs(), 0);
}

#[test]
fn before_a_restore_a_run_that_ends_in_a_no_upload_code_needs_no_backup() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.results.push_back(Err(Failure::new("storage_full", ""))));
    assert!(s.back_up_before_restore());
}

#[test]
fn before_a_restore_backups_that_are_off_do_not_run_so_the_restore_is_stopped() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| f.kv.remove(key::ENABLED));
    assert!(!s.back_up_before_restore(), "no run, no new verified backup: the restore stops rather than going on unsaved");
    assert_eq!(fake.runs(), 0);
}

#[test]
fn before_a_restore_an_already_done_answer_that_is_not_newer_does_not_count() {
    let (fake, s) = setup_with_an_older_backup();
    fake.with(|f| {
        f.status = Ok(Status { last_backup_at: Some(NOW - 2 * HOUR), ..account_that_can_back_up() });
        f.results.push_back(Ok(RunOutcome::AlreadyDone));
    });
    assert!(!s.back_up_before_restore(), "an older backup is not what the person has now");
}

// MARK: Test restore (c5)

fn after_a_verified_backup() -> (Arc<Fake>, Arc<Scheduler>) {
    let (fake, s) = setup();
    tick_and_finish(&s);
    assert_eq!(fake.runs(), 1);
    (fake, s)
}

fn test_and_finish(s: &Arc<Scheduler>) {
    s.test_restore_now();
    s.finished();
}

#[test]
fn test_restore_now_records_a_pass_with_its_time() {
    let (fake, s) = after_a_verified_backup();
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 1);
    assert_eq!(fake.get(key::LAST_TEST_RESTORE), Some(NOW.to_string()));
    assert_eq!(fake.get(key::LAST_TEST_RESULT).as_deref(), Some("passed"));
    let card = s.card_inputs();
    assert_eq!((card.last_test_ms, card.last_test_passed), (Some(NOW), Some(true)));
    assert_eq!(card.phase, Phase::Idle);
}

#[test]
fn a_damaged_or_incomplete_backup_is_a_failed_test() {
    for code in ["damaged", "incomplete"] {
        let (fake, s) = after_a_verified_backup();
        fake.with(|f| f.test_results.push_back(Err(Failure::new(code, code))));
        test_and_finish(&s);
        assert_eq!(fake.get(key::LAST_TEST_RESULT).as_deref(), Some("failed"), "{code}");
        assert_eq!(s.card_inputs().last_test_passed, Some(false), "{code}");
        assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"), "a failed test is not a failed backup");
        assert!(!s.is_red(), "a failed test never turns the tray red");
    }
}

#[test]
fn a_test_that_could_not_run_writes_nothing_and_leaves_the_last_verdict() {
    for code in ["offline", "server_error", "cancelled", "newer_than_this_app", "io", "no_backup"] {
        let (fake, s) = after_a_verified_backup();
        fake.set(key::LAST_TEST_RESTORE, "5");
        fake.set(key::LAST_TEST_RESULT, "passed");
        fake.with(|f| f.test_results.push_back(Err(Failure::new(code, code))));
        test_and_finish(&s);
        assert_eq!(fake.get(key::LAST_TEST_RESTORE).as_deref(), Some("5"), "{code}");
        assert_eq!(fake.get(key::LAST_TEST_RESULT).as_deref(), Some("passed"), "{code}");
        assert!(!s.card_inputs().paused, "a cancelled test never pauses the backups ({code})");
    }
}

#[test]
fn a_time_with_no_verdict_beside_it_reads_as_passed() {
    let (fake, s) = after_a_verified_backup();
    fake.set(key::LAST_TEST_RESTORE, "7");
    s.open_card();
    assert_eq!(s.card_inputs().last_test_passed, Some(true));
}

#[test]
fn nothing_is_tested_before_a_verified_backup_or_while_backups_are_off() {
    let (fake, s) = setup();
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 0, "no verified backup yet");
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.kv.remove(key::ENABLED));
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 0);
}

#[test]
fn a_plan_that_only_restores_can_still_test_but_one_with_no_access_cannot() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.status = Ok(Status { available: true, eligible: false, access: "restore_only".into(), ..Status::default() }));
    s.refresh_status();
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 1);
    fake.with(|f| f.status = Ok(Status { available: true, eligible: false, access: "none".into(), ..Status::default() }));
    s.refresh_status();
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 1);
}

#[test]
fn the_monthly_test_runs_on_a_tick_when_it_is_a_month_since_the_last_one() {
    let (fake, s) = after_a_verified_backup();
    fake.set(key::LAST_TEST_RESTORE, &(NOW - 31 * DAY).to_string());
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 1);
    // And not again: the month starts over.
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 1);
}

#[test]
fn the_monthly_test_waits_for_power_and_for_an_unmetered_connection_without_greying_the_backup_card() {
    let (fake, s) = after_a_verified_backup();
    fake.set(key::LAST_TEST_RESTORE, &(NOW - 31 * DAY).to_string());
    fake.with(|f| f.on_ac = false);
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 0, "battery");
    fake.with(|f| {
        f.on_ac = true;
        f.metered = true;
    });
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 0, "metered");
    assert_ne!(s.card_inputs().wait, Some(Wait::Power));
    assert_ne!(s.card_inputs().wait, Some(Wait::Wifi));
    // The button still works on both.
    test_and_finish(&s);
    assert_eq!(fake.with(|f| f.tests), 1);
}

#[test]
fn a_test_that_is_not_yet_a_month_old_is_not_repeated_but_a_first_one_is_due_once_a_backup_exists() {
    let (fake, s) = after_a_verified_backup();
    fake.set(key::LAST_TEST_RESTORE, &(NOW - 10 * DAY).to_string());
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 0);
    let (fake, s) = after_a_verified_backup();
    s.tick();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 1, "never tested: the first one is due");
}

#[test]
fn while_a_test_runs_no_backup_starts_and_the_card_says_so() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.test_hold = true);
    s.test_restore_now();
    wait_until("the test to start", || fake.with(|f| f.tests) == 1 && s.testing());
    assert_eq!(s.card_inputs().phase, Phase::TestingRestore);
    s.back_up_now();
    assert_eq!(fake.runs(), 1, "no second backup");
    s.pause();
    s.finished();
    assert!(!s.testing());
    assert!(!s.card_inputs().paused, "stopping a test does not pause the backups");
}

#[test]
fn a_restore_over_a_library_stops_a_running_test_and_then_backs_up() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.test_hold = true);
    s.test_restore_now();
    wait_until("the test to start", || s.testing());
    fake.with(|f| f.now = NOW + HOUR);
    assert!(s.back_up_before_restore(), "the test is stopped and awaited, then the backup runs");
    assert_eq!(fake.runs(), 2);
}

// MARK: Remove from backups too (c7)

fn owe(s: &Arc<Scheduler>) {
    assert!(s.owe_removal());
}

#[test]
fn nothing_is_owed_when_backups_are_not_on() {
    let (fake, s) = setup();
    fake.with(|f| f.kv.remove(key::ENABLED));
    assert!(!s.owe_removal());
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 0);
}

#[test]
fn an_owed_removal_runs_first_then_the_fresh_backup_starts_and_the_old_claims_go() {
    let (fake, s) = after_a_verified_backup();
    fake.set(key::LAST_TEST_RESTORE, "5");
    fake.set(key::LAST_TEST_RESULT, "passed");
    fake.with(|f| f.now = NOW + HOUR);
    owe(&s);
    assert_eq!(fake.get(key::OWED_REMOVAL).as_deref(), Some("1"));
    tick_and_finish(&s);
    s.finished();
    assert_eq!(fake.with(|f| f.removals), 1);
    assert_eq!(fake.with(|f| f.runs_at_removal.clone()), vec![1], "the removal came before the second backup");
    assert_eq!(fake.runs(), 2, "the fresh backup of tonight");
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
    assert_eq!(fake.get(key::LAST_VERIFIED), Some((NOW + HOUR).to_string()), "the card's last backup is the new one");
    assert_eq!(fake.get(key::LAST_TEST_RESTORE), None, "a test of backups that are gone is not shown");
    assert_eq!(fake.get(key::LAST_TEST_RESULT), None);
}

#[test]
fn a_removal_the_server_does_in_several_calls_is_asked_again_until_done() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.removal_results.extend([Ok(false), Ok(false), Ok(true)]));
    owe(&s);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 3);
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
}

#[test]
fn a_busy_slot_or_no_network_keeps_it_owed_spaces_the_retries_and_never_counts_as_a_failed_backup() {
    for code in ["busy", "offline", "server_error"] {
        let (fake, s) = after_a_verified_backup();
        fake.with(|f| f.removal_results.push_back(Err(Failure::new(code, code))));
        owe(&s);
        tick_and_finish(&s);
        assert_eq!(fake.with(|f| f.removals), 1, "{code}");
        assert_eq!(fake.get(key::OWED_REMOVAL).as_deref(), Some("1"), "{code}");
        assert_eq!(fake.get(key::FAILURES).as_deref(), Some("0"), "{code}: not a failed backup");
        assert!(!s.is_red(), "{code}: never red");
        // The next ticks leave the server alone for a while (ten calls an hour is all it allows).
        fake.with(|f| f.now += 60_000);
        tick_and_finish(&s);
        assert_eq!(fake.with(|f| f.removals), 1, "{code}: spaced");
        assert_eq!(fake.runs(), 1, "{code}: no backup while it is owed");
        fake.with(|f| f.now += 6 * 60_000);
        tick_and_finish(&s);
        s.finished();
        assert_eq!(fake.with(|f| f.removals), 2, "{code}: tried again later");
        assert_eq!(fake.get(key::OWED_REMOVAL), None, "{code}");
    }
}

#[test]
fn a_rate_limited_removal_waits_as_long_as_the_server_said() {
    let (fake, s) = after_a_verified_backup();
    let mut limited = Failure::new("recovery_paused", "slow down");
    limited.retry_after_s = Some(1800);
    fake.with(|f| f.removal_results.push_back(Err(limited)));
    owe(&s);
    tick_and_finish(&s);
    fake.with(|f| f.now += 20 * 60_000);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 1, "20 minutes into a 30 minute wait");
    fake.with(|f| f.now += 11 * 60_000);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 2);
}

#[test]
fn it_survives_a_restart_and_stays_owed_while_signed_out() {
    let (fake, s) = after_a_verified_backup();
    owe(&s);
    fake.with(|f| f.signed_in = false);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 0);
    let restarted = Scheduler::new(fake.clone());
    fake.with(|f| f.signed_in = true);
    tick_and_finish(&restarted);
    assert_eq!(fake.with(|f| f.removals), 1);
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
}

#[test]
fn a_plan_that_only_restores_still_gets_the_removal_but_no_fresh_backup() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.status = Ok(Status { available: true, eligible: false, access: "restore_only".into(), ..Status::default() }));
    s.refresh_status();
    owe(&s);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 1);
    assert_eq!(fake.runs(), 1, "no upload is allowed on this plan");
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
}

#[test]
fn an_account_with_no_hosted_backups_drops_the_debt_without_asking_the_server_to_remove() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.status = Ok(Status { available: true, eligible: false, access: "none".into(), ..Status::default() }));
    s.refresh_status();
    owe(&s);
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 0);
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
}

#[test]
fn no_removal_starts_during_a_test_restore() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.test_hold = true);
    s.test_restore_now();
    wait_until("the test to start", || s.testing());
    owe(&s);
    s.tick();
    assert_eq!(fake.with(|f| f.removals), 0, "a test reads chunks the removal would delete");
    s.pause();
    fake.with(|f| f.test_hold = false);
    s.finished();
    tick_and_finish(&s);
    assert_eq!(fake.with(|f| f.removals), 1);
}

#[test]
fn no_backup_and_no_test_starts_while_a_removal_is_owed() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.removal_results.push_back(Err(Failure::new("busy", "busy"))));
    owe(&s);
    tick_and_finish(&s);
    s.back_up_now();
    s.finished();
    assert_eq!(fake.runs(), 1, "Back up now waits for the removal too");
    s.test_restore_now();
    s.finished();
    assert_eq!(fake.with(|f| f.tests), 0);
}

#[test]
fn a_restore_over_the_library_does_the_owed_removal_first_and_is_refused_while_it_cannot() {
    let (fake, s) = after_a_verified_backup();
    fake.with(|f| f.removal_results.push_back(Err(Failure::new("offline", "offline"))));
    owe(&s);
    fake.with(|f| f.now = NOW + HOUR);
    assert!(!s.back_up_before_restore(), "still owed: no backup could be made, so the restore does not go on");
    let runs = fake.runs();
    assert!(s.back_up_before_restore(), "the removal went through, then the backup ran and verified");
    assert!(fake.runs() > runs);
    assert_eq!(fake.get(key::OWED_REMOVAL), None);
}
