//! The restore session over a scripted environment: no server, no real profile, no keychain.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use zeroize::Zeroizing;

use super::new_computer::*;
use super::scheduler::Failure;

#[derive(Default)]
struct Script {
    diagnosis: Option<Diagnosis>,
    probe: Option<Failure>,
    begin_fails: bool,
    enrol: Option<Failure>,
    save_fails: bool,
    list: Option<Result<Vec<Row>, Failure>>,
    free: u64,
    check: Option<Failure>,
    run: Option<Failure>,
    calls: Vec<String>,
    held: bool,
    stage: Option<Failure>,
    recording: bool,
    switch_failed: bool,
    /// A restore over a library this PC already has.
    existing: bool,
    snapshot_ok: bool,
    swap_ready: bool,
    window_open: bool,
}

struct Fake(Mutex<Script>);

impl Fake {
    fn new(s: Script) -> Arc<Self> {
        Arc::new(Fake(Mutex::new(s)))
    }
    fn calls(&self) -> Vec<String> {
        self.0.lock().unwrap().calls.clone()
    }
    fn count(&self, name: &str) -> usize {
        self.calls().iter().filter(|c| c.as_str() == name).count()
    }
    fn log(&self, s: &str) {
        self.0.lock().unwrap().calls.push(s.to_string());
    }
}

fn fail(code: &str) -> Failure {
    Failure::new(code, code)
}

impl Env for Fake {
    fn now_ms(&self) -> i64 {
        1_000_000
    }
    fn diagnose(&self, _w: &[String]) -> Diagnosis {
        self.0.lock().unwrap().diagnosis.unwrap_or(Diagnosis::Ok)
    }
    fn probe(&self) -> Result<(), Failure> {
        match self.0.lock().unwrap().probe.clone() {
            Some(f) => Err(f),
            None => Ok(()),
        }
    }
    fn begin_enrol(&self) -> Result<(), String> {
        self.log("begin_enrol");
        if self.0.lock().unwrap().begin_fails {
            Err("no".into())
        } else {
            Ok(())
        }
    }
    fn enrol(&self, _k: &KeyInput) -> Result<SyncKey, Failure> {
        self.log("enrol");
        match self.0.lock().unwrap().enrol.clone() {
            Some(f) => Err(f),
            None => Ok(SyncKey::generate()),
        }
    }
    fn end_enrol_without_key(&self, may: bool) {
        self.log(if may { "end_unknown" } else { "end_refused" });
    }
    fn save_key(&self, _k: &SyncKey) -> Result<(), String> {
        self.log("save_key");
        let mut s = self.0.lock().unwrap();
        if s.save_fails {
            return Err("no".into());
        }
        s.held = true;
        Ok(())
    }
    fn release(&self) {
        self.log("release");
        self.0.lock().unwrap().held = false;
    }
    fn held(&self) -> bool {
        self.0.lock().unwrap().held
    }
    fn other_computers_signed_in(&self) -> bool {
        true
    }
    fn list(&self, _k: &SyncKey) -> Result<Vec<Row>, Failure> {
        self.log("list");
        self.0.lock().unwrap().list.clone().unwrap_or(Ok(vec![]))
    }
    fn free_disk_bytes(&self) -> u64 {
        self.0.lock().unwrap().free
    }
    fn job(&self, id: &str) -> Option<Job> {
        Some(Job { snapshot_id: id.into(), cache_dir: PathBuf::from("c"), dest_library: PathBuf::from("d"), new_device_id: "me".into() })
    }
    fn check(&self, _k: &SyncKey, _j: &Job, _c: &AtomicBool, _b: &mut dyn FnMut(u64)) -> Result<(), Failure> {
        self.log("check");
        match self.0.lock().unwrap().check.clone() {
            Some(f) => Err(f),
            None => Ok(()),
        }
    }
    fn run(&self, _k: &SyncKey, _j: &Job, _c: &AtomicBool, on: &mut dyn FnMut(u64)) -> Result<(), Failure> {
        self.log("run");
        on(5);
        match self.0.lock().unwrap().run.clone() {
            Some(f) => Err(f),
            None => Ok(()),
        }
    }
    fn clear_cache(&self, _d: &Path) {
        self.log("clear_cache");
    }
    fn stage(&self, _j: &Job) -> Result<(), Failure> {
        self.log("stage");
        match self.0.lock().unwrap().stage.clone() {
            Some(f) => Err(f),
            None => Ok(()),
        }
    }
    fn recording(&self) -> bool {
        self.0.lock().unwrap().recording
    }
    fn restart(&self) {
        self.log("restart");
    }
    fn take_switch_failure(&self) -> bool {
        std::mem::take(&mut self.0.lock().unwrap().switch_failed)
    }
    fn existing_library(&self) -> bool {
        self.0.lock().unwrap().existing
    }
    fn snapshot_current(&self) -> bool {
        self.log("snapshot");
        self.0.lock().unwrap().snapshot_ok
    }
    fn swap_ready(&self) -> bool {
        self.0.lock().unwrap().swap_ready
    }
    fn window_open(&self) -> bool {
        self.0.lock().unwrap().window_open
    }
}

fn row(id: &str, bytes: u64, state: RowKind) -> Row {
    Row { id: id.into(), created_at_ms: 1, bytes, device_name: None, state }
}

fn words() -> Vec<String> {
    vec!["abandon".to_string(); 24]
}

fn at_notice(env: &Arc<Fake>) -> Session {
    let s = Session::new(env.clone());
    s.open();
    s.choose_words();
    s.submit_words(words());
    assert_eq!(s.view().step, Step::SignOutNotice);
    s
}

#[test]
fn a_typo_never_reaches_the_server_and_names_the_position_only() {
    let env = Fake::new(Script { diagnosis: Some(Diagnosis::BadWord(7)), ..Default::default() });
    let s = Session::new(env.clone());
    s.open();
    s.choose_words();
    s.submit_words(words());
    let v = s.view();
    assert_eq!((v.step, v.problem), (Step::Words, Some(Problem::BadWord { position: 7 })));
    assert!(env.calls().is_empty());
}

#[test]
fn the_notice_is_the_only_way_to_an_enrolment_and_cancel_sends_nothing() {
    let env = Fake::new(Script::default());
    let s = at_notice(&env);
    s.cancel_notice();
    assert_eq!(s.view().step, Step::Words);
    assert!(env.calls().is_empty());
}

#[test]
fn a_good_key_enrols_once_saves_the_key_then_lists() {
    let env = Fake::new(Script { list: Some(Ok(vec![row("a", 10, RowKind::Newer), row("b", 10, RowKind::Openable)])), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(env.calls(), vec!["begin_enrol", "enrol", "save_key", "list"]);
    let v = s.view();
    assert_eq!(v.step, Step::Picker);
    assert_eq!(v.selected.as_deref(), Some("b"), "the first openable row is chosen");
    assert!(v.held, "sync stays held until the person chooses");
}

#[test]
fn a_wrong_key_goes_back_and_the_enrolment_is_never_repeated() {
    let env = Fake::new(Script { enrol: Some(fail("wrong_key")), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    let v = s.view();
    assert_eq!((v.step, v.problem), (Step::Words, Some(Problem::WrongKey)));
    assert_eq!(env.count("enrol"), 1);
    assert!(env.calls().contains(&"end_refused".to_string()), "a refusal clears the marker");
}

#[test]
fn an_answer_that_may_not_have_been_given_keeps_the_marker() {
    for code in ["offline", "server_error", "damaged"] {
        let env = Fake::new(Script { enrol: Some(fail(code)), ..Default::default() });
        let s = at_notice(&env);
        s.continue_after_notice();
        assert!(env.calls().contains(&"end_unknown".to_string()), "{code}");
        assert_eq!(env.count("enrol"), 1, "{code}");
    }
}

#[test]
fn a_locked_account_says_until_when_and_defaults_to_ten_minutes() {
    let env = Fake::new(Script { enrol: Some(fail("recovery_paused")), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::Locked { until_ms: 1_000_000 + 600_000 });
    let mut f = fail("recovery_paused");
    f.retry_after_s = Some(30);
    let env = Fake::new(Script { enrol: Some(f), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::Locked { until_ms: 1_030_000 });
}

#[test]
fn a_marker_that_cannot_be_kept_sends_nothing() {
    let env = Fake::new(Script { begin_fails: true, ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(env.count("enrol"), 0);
    assert_eq!(s.view().problem, Some(Problem::Generic));
}

#[test]
fn a_key_that_cannot_be_saved_fails_and_keeps_the_marker_and_lists_nothing() {
    let env = Fake::new(Script { save_fails: true, ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::Generic });
    assert!(env.calls().contains(&"end_unknown".to_string()));
    assert_eq!(env.count("list"), 0);
}

#[test]
fn a_passphrase_that_does_not_open_the_file_asks_again_without_a_call() {
    let env = Fake::new(Script { enrol: Some(fail("wrong_passphrase")), ..Default::default() });
    let s = Session::new(env.clone());
    s.open();
    s.set_file(Zeroizing::new("file".into()));
    s.submit_file("x".into());
    s.continue_after_notice();
    let v = s.view();
    assert_eq!((v.step, v.problem), (Step::FilePassphrase, Some(Problem::WrongFilePassphrase)));
}

#[test]
fn no_backups_continue_releases_sync() {
    let env = Fake::new(Script::default());
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::NoBackups);
    s.continue_without_restore();
    assert_eq!(env.count("release"), 1);
    assert!(!s.view().held);
}

fn at_picker(script: Script) -> (Arc<Fake>, Session) {
    let env = Fake::new(Script { list: Some(Ok(vec![row("b", 100, RowKind::Openable)])), free: if script.free == 0 { 1000 } else { script.free }, ..script });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::Picker);
    (env, s)
}

#[test]
fn a_restore_checks_first_then_downloads_and_stops_at_ready() {
    let (env, s) = at_picker(Script::default());
    s.restore_selected();
    assert_eq!(s.view().step, Step::Ready);
    let calls = env.calls();
    let check = calls.iter().position(|c| c == "check").unwrap();
    let run = calls.iter().position(|c| c == "run").unwrap();
    assert!(check < run);
    assert_eq!(env.count("release"), 0, "sync stays held on Restore is ready");
}

#[test]
fn ready_means_the_switch_is_staged_and_restart_now_relaunches_once_nothing_records() {
    let (env, s) = at_picker(Script::default());
    s.restore_selected();
    assert_eq!(env.count("stage"), 1, "the switch is staged before Ready is shown");
    s.restart_now();
    assert_eq!(env.count("restart"), 1);
}

#[test]
fn restart_now_is_off_while_a_meeting_records_and_says_why() {
    let (env, s) = at_picker(Script { recording: true, ..Default::default() });
    s.restore_selected();
    s.restart_now();
    assert_eq!(env.count("restart"), 0);
    assert_eq!(s.view().problem, Some(Problem::Recording));
}

#[test]
fn restart_now_does_nothing_before_the_restore_is_ready() {
    let (env, s) = at_picker(Script::default());
    s.restart_now();
    assert_eq!(env.count("restart"), 0);
}

#[test]
fn a_switch_that_cannot_be_staged_fails_the_restore_instead_of_showing_ready() {
    let (env, s) = at_picker(Script { stage: Some(fail("damaged")), ..Default::default() });
    s.restore_selected();
    assert_ne!(s.view().step, Step::Ready);
    assert_eq!(env.count("restart"), 0);
}

#[test]
fn a_switch_that_failed_at_launch_is_said_once_when_the_screen_opens() {
    let env = Fake::new(Script { switch_failed: true, ..Default::default() });
    let s = Session::new(env.clone());
    s.open();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::SwitchFailed });
    s.open();
    assert_eq!(s.view().step, Step::Choose, "said once");
}

#[test]
fn not_enough_disk_stops_before_anything_is_downloaded() {
    let (env, s) = at_picker(Script { free: 299, ..Default::default() });
    s.restore_selected();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::LowDisk { needed_bytes: 300 } });
    assert_eq!(env.count("check") + env.count("run"), 0);
}

#[test]
fn a_damaged_piece_empties_the_cache_and_returns_to_the_picker() {
    let (env, s) = at_picker(Script { check: Some(fail("damaged")), ..Default::default() });
    s.restore_selected();
    let v = s.view();
    assert_eq!((v.step, v.picker_notice), (Step::Picker, Some(PickerNotice::CannotOpen)));
    assert_eq!(env.count("clear_cache"), 1);
}

#[test]
fn a_cancelled_run_keeps_the_cache_and_a_newer_backup_says_so() {
    let (env, s) = at_picker(Script { run: Some(fail("cancelled")), ..Default::default() });
    s.restore_selected();
    assert_eq!(s.view().step, Step::Picker);
    assert_eq!(env.count("clear_cache"), 0);
    let (_e, s) = at_picker(Script { run: Some(fail("newer_than_this_app")), ..Default::default() });
    s.restore_selected();
    assert_eq!(s.view().picker_notice, Some(PickerNotice::Newer));
}

#[test]
fn another_failure_is_interrupted_and_try_again_resumes() {
    let (env, s) = at_picker(Script { run: Some(fail("io")), ..Default::default() });
    s.restore_selected();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::Interrupted });
    env.0.lock().unwrap().run = None;
    s.try_again();
    assert_eq!(s.view().step, Step::Ready);
}

#[test]
fn a_newer_or_unreadable_row_is_refused_in_the_picker() {
    let env = Fake::new(Script { list: Some(Ok(vec![row("n", 1, RowKind::Newer)])), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    s.select("n");
    s.restore_selected();
    assert_eq!(s.view().picker_notice, Some(PickerNotice::Newer));
    assert_eq!(env.count("check"), 0);
}

#[test]
fn the_view_never_holds_a_secret() {
    let env = Fake::new(Script { list: Some(Ok(vec![row("b", 1, RowKind::Openable)])), ..Default::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    let json = format!("{:?}", s.view());
    assert!(!json.contains("abandon"));
}

// MARK: A restore over a library this PC already has (c4c)

fn at_picker_over_a_library(snapshot_ok: bool) -> (Arc<Fake>, Session) {
    let env = Fake::new(Script { existing: true, snapshot_ok, free: 1 << 40, list: Some(Ok(vec![row("a", 10, RowKind::Openable)])), ..Script::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    assert_eq!(s.view().step, Step::Picker);
    (env, s)
}

#[test]
fn over_a_library_the_screen_says_so_and_never_asks_about_other_computers() {
    let (_env, s) = at_picker_over_a_library(true);
    let v = s.view();
    assert!(v.existing_library);
    assert!(!v.other_computers);
}

#[test]
fn over_a_library_restore_asks_first_and_saves_and_builds_nothing_until_the_yes() {
    let (env, s) = at_picker_over_a_library(true);
    s.restore_selected();
    assert_eq!(s.view().step, Step::ConfirmGoBack);
    assert_eq!((env.count("snapshot"), env.count("check"), env.count("run")), (0, 0, 0));
    s.cancel_go_back();
    assert_eq!(s.view().step, Step::Picker);
    assert_eq!(env.count("snapshot"), 0);
}

#[test]
fn over_a_library_the_yes_checks_the_backup_opens_then_saves_what_the_person_has_then_builds_and_stages() {
    let (env, s) = at_picker_over_a_library(true);
    s.restore_selected();
    s.confirm_go_back();
    assert_eq!(s.view().step, Step::Ready);
    let calls = env.calls();
    let at = |n: &str| calls.iter().position(|c| c == n).unwrap();
    assert!(at("check") < at("snapshot") && at("snapshot") < at("run") && at("run") < at("stage"), "{calls:?}");
}

#[test]
fn over_a_library_a_backup_that_did_not_finish_stops_before_anything_is_built() {
    let (env, s) = at_picker_over_a_library(false);
    s.restore_selected();
    s.confirm_go_back();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::SnapshotFailed });
    assert_eq!((env.count("run"), env.count("stage")), (0, 0), "nothing was built");
}

#[test]
fn a_computer_with_no_library_is_never_asked_to_confirm() {
    let env = Fake::new(Script { free: 1 << 40, list: Some(Ok(vec![row("a", 10, RowKind::Openable)])), ..Script::default() });
    let s = at_notice(&env);
    s.continue_after_notice();
    s.restore_selected();
    assert_eq!(s.view().step, Step::Ready);
    assert_eq!(env.count("snapshot"), 0);
}

#[test]
fn a_restore_left_for_later_opens_at_ready() {
    let env = Fake::new(Script { existing: true, swap_ready: true, ..Script::default() });
    let s = Session::new(env);
    s.open();
    assert_eq!(s.view().step, Step::Ready);
}

#[test]
fn a_second_restore_over_a_library_is_refused_while_the_first_one_is_in_its_window() {
    let env = Fake::new(Script { existing: true, window_open: true, ..Script::default() });
    let s = Session::new(env.clone());
    s.open();
    assert_eq!(s.view().step, Step::Failed { failure: FailureKind::Generic });
    assert_eq!(env.count("begin_enrol"), 0);
}

#[test]
fn a_computer_with_no_library_ignores_a_window_it_cannot_have() {
    let env = Fake::new(Script { window_open: true, ..Script::default() });
    let s = Session::new(env);
    s.open();
    assert_eq!(s.view().step, Step::Choose);
}
