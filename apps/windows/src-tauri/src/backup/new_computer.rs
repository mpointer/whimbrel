//! Restore my library on a new computer (spec section 9.2, backups phase 3 task d3): the key, the sign-out notice, the
//! enrolment, the picker, the dry run and the download into a staged library. It stops at "Restore is ready": switching
//! to the staged library on a restart is task c4's swap, which is not built yet, so the entry ships dark (see
//! `commands::backup_restore`).
//!
//! The words, the file text, the passphrase, the sync key and the tokens live only in this session's memory while the
//! screen is open ([`Session::clear_secrets`] drops them) and wipe themselves on drop. Nothing here logs them, and the
//! view the screen reads holds none of them. The steps and their words are the Mac's `LibraryRestoreModel`.
//!
//! Rules that cost something if broken: the enrolment is sent ONCE after the sign-out notice and is never retried
//! (wrong proofs count toward the account's lock, and a success signs out every other computer); the sync key is saved
//! before anything is listed; sync is held from the enrolment until the person has chosen.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::Serialize;
use zeroize::Zeroizing;

use super::scheduler::Failure;

/// Locked accounts: how long the screen says to wait when the server did not say (the lock is ten minutes at most).
pub const DEFAULT_LOCK_SECONDS: u64 = 600;
/// A restore writes the library and keeps the sealed pieces beside it: about three times the backup's size.
pub const DISK_FACTOR: u64 = 3;

/// What the local check of typed words found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Diagnosis {
    Ok,
    /// The word at this position (1 to 24) is not in the list. Never the word itself.
    BadWord(usize),
    /// Every word is real but they do not check out, or there are not 24.
    BadChecksum,
}

/// The recovery key as typed or opened. Wipes itself on drop and has no `Debug`.
pub enum KeyInput {
    Words(Zeroizing<Vec<String>>),
    File { text: Zeroizing<String>, passphrase: Zeroizing<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum RowKind {
    Openable,
    /// Made by a newer Whimbrel.
    Newer,
    Unreadable,
}

/// One listed backup.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Row {
    pub id: String,
    pub created_at_ms: i64,
    pub bytes: u64,
    /// The computer the backup was made on, from its manifest.
    pub device_name: Option<String>,
    pub state: RowKind,
}

/// Where one restore builds its files. `dest_library` must not exist; the sealed pieces are cached in `cache_dir` so a
/// "Try again" picks up where it stopped.
#[derive(Debug, Clone)]
pub struct Job {
    pub snapshot_id: String,
    pub cache_dir: PathBuf,
    pub dest_library: PathBuf,
    pub new_device_id: String,
}

/// The sync key an enrolment returned (the type wipes itself on drop).
pub type SyncKey = sync::GroupKey;

/// What the session needs from the app. Tests give a script; `live` gives the real ones.
pub trait Env: Send + Sync + 'static {
    fn now_ms(&self) -> i64;
    /// Checks typed words against the word list and the checksum, with no server call.
    fn diagnose(&self, words: &[String]) -> Diagnosis;
    /// Whether this account has a recovery key (the one question the server answers for a computer it has not
    /// approved). A locked account answers `recovery_paused`.
    fn probe(&self) -> Result<(), Failure>;
    /// Marks "an enrolment is being sent" in the sync state, so nothing makes a second sync key. Refuses (and the
    /// enrolment must not be sent) when the mark cannot be kept.
    fn begin_enrol(&self) -> Result<(), String>;
    /// Proves the key to the server, enrols this computer and opens the sync key. ONE attempt.
    fn enrol(&self, key: &KeyInput) -> Result<SyncKey, Failure>;
    fn end_enrol_without_key(&self, may_have_enrolled: bool);
    /// Saves the sync key and holds sync until the person has chosen.
    fn save_key(&self, key: &SyncKey) -> Result<(), String>;
    /// The person has chosen: sync starts as for any signed-in computer.
    fn release(&self);
    /// Whether the sync state is held now (an enrolment was saved and nothing has been chosen).
    fn held(&self) -> bool;
    fn other_computers_signed_in(&self) -> bool;
    fn list(&self, key: &SyncKey) -> Result<Vec<Row>, Failure>;
    fn free_disk_bytes(&self) -> u64;
    fn job(&self, snapshot_id: &str) -> Option<Job>;
    /// The dry run: every piece exists, opens and holds the rows the manifest says. Writes only the cache.
    fn check(&self, key: &SyncKey, job: &Job, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64)) -> Result<(), Failure>;
    /// Builds the staged library under its own new key. The current library is not touched.
    fn run(&self, key: &SyncKey, job: &Job, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64)) -> Result<(), Failure>;
    fn clear_cache(&self, dir: &Path);
    /// Records that the staged library is built, closed and checked, ready for the switch at the next launch.
    fn stage(&self, job: &Job) -> Result<(), Failure>;
    /// Whether a meeting is recording: "Restart now" stays off and says why.
    fn recording(&self) -> bool {
        false
    }
    /// Relaunches the app so the launch can switch.
    fn restart(&self) {}
    /// Whether the last switch did not work and everything was put back. Said once: the record is cleared.
    fn take_switch_failure(&self) -> bool {
        false
    }
    /// A restore over a library this PC already has (spec 9.3), not on a computer with none (9.2). The restored library
    /// gets a new device identity, what the person has now is backed up first, and the switch pauses sync until they
    /// choose. Only the live env knows; the session asks, so one set of steps serves both.
    fn existing_library(&self) -> bool {
        false
    }
    /// Existing library only: backs up what the person has now before anything is built. False stops the restore.
    /// Blocks until the backup has finished.
    fn snapshot_current(&self) -> bool {
        true
    }
    /// A restored library is in use inside its 30 days (or going back): a second restore over it would drop the identity
    /// the restored library writes under. The card does not offer it; this is the second line of defence.
    fn window_open(&self) -> bool {
        false
    }
    /// A staged library is already marked for the switch at the next launch (the person chose "Later" earlier).
    fn swap_ready(&self) -> bool {
        false
    }
}

/// What the screen shows under the key fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Problem {
    BadWord { position: u32 },
    BadChecksum,
    WrongKey,
    WrongFilePassphrase,
    Unreachable,
    DeviceUnavailable,
    Generic,
    /// "Restart now" while a meeting records.
    Recording,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum FailureKind {
    Interrupted,
    LowDisk { needed_bytes: u64 },
    Newer,
    Server,
    /// The key was accepted but the backups do not open with it.
    KeyDidNotOpen,
    /// The switch to the restored library did not work and the library the person had was put back.
    SwitchFailed,
    /// The before-restore backup did not finish: nothing was built.
    SnapshotFailed,
    Generic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum PickerNotice {
    Newer,
    CannotOpen,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Step {
    Choose,
    Words,
    FilePassphrase,
    SignOutNotice,
    Working,
    NoKey,
    /// The account is locked until this time (Unix ms).
    Locked { until_ms: i64 },
    NoBackups,
    Picker,
    Checking,
    Downloading { done_bytes: u64, total_bytes: u64 },
    /// A computer that has a library: the person confirms before anything is saved or built.
    ConfirmGoBack,
    /// The staged library is built and marked for the switch at the next launch.
    Ready,
    Failed { failure: FailureKind },
}

/// Everything the screen reads. Holds no word, key, token or passphrase.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub step: Step,
    pub problem: Option<Problem>,
    pub picker_notice: Option<PickerNotice>,
    /// Other computers are signed in: "Approve on another computer" comes first.
    pub other_computers: bool,
    pub rows: Vec<Row>,
    pub selected: Option<String>,
    /// Sync is held (an enrolment was saved and nothing has been chosen): the screen offers a way out even after a restart.
    pub held: bool,
    /// The account has a recovery key (or is locked, which the screen explains): the entry may be offered.
    pub can_offer: bool,
    /// This is a restore over a library the PC already has (the screen's words differ).
    pub existing_library: bool,
}

struct Inner {
    step: Step,
    problem: Option<Problem>,
    picker_notice: Option<PickerNotice>,
    other_computers: bool,
    rows: Vec<Row>,
    selected: Option<String>,
    can_offer: bool,
    key: Option<KeyInput>,
    file_text: Option<Zeroizing<String>>,
    /// The person confirmed "Restore this backup?" for the row chosen (existing library only).
    go_back_confirmed: bool,
    /// The sync key the enrolment returned, kept only for this screen.
    sync_key: Option<SyncKey>,
    job: Option<Job>,
}

pub struct Session {
    env: Arc<dyn Env>,
    inner: Mutex<Inner>,
    cancel: AtomicBool,
}

impl Session {
    pub fn new(env: Arc<dyn Env>) -> Self {
        Session {
            env,
            inner: Mutex::new(Inner {
                step: Step::Choose,
                problem: None,
                picker_notice: None,
                other_computers: false,
                rows: Vec::new(),
                selected: None,
                can_offer: false,
                key: None,
                file_text: None,
                go_back_confirmed: false,
                sync_key: None,
                job: None,
            }),
            cancel: AtomicBool::new(false),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn view(&self) -> View {
        let held = self.env.held();
        let i = self.lock();
        View {
            step: i.step.clone(),
            problem: i.problem,
            picker_notice: i.picker_notice,
            other_computers: i.other_computers,
            rows: i.rows.clone(),
            selected: i.selected.clone(),
            held,
            can_offer: i.can_offer,
            existing_library: self.env.existing_library(),
        }
    }

    // MARK: Entry

    /// Whether the entry may be offered at all: the account has a recovery key, or is locked (so the person sees why).
    /// A server that cannot be reached offers nothing.
    pub fn probe(&self) {
        let offer = match self.env.probe() {
            Ok(()) => true,
            Err(f) => f.code == "recovery_paused",
        };
        self.lock().can_offer = offer;
    }

    /// Opens the screen at its first step. A locked account goes straight to the lock line.
    pub fn open(&self) {
        let other = !self.env.existing_library() && self.env.other_computers_signed_in();
        let probe = self.env.probe();
        let now = self.env.now_ms();
        let switch_failed = self.env.take_switch_failure();
        let swap_ready = self.env.swap_ready();
        let window_open = self.env.existing_library() && self.env.window_open();
        let mut i = self.lock();
        Self::reset(&mut i);
        i.other_computers = other;
        if window_open {
            i.step = Step::Failed { failure: FailureKind::Generic };
            return;
        }
        if switch_failed {
            i.step = Step::Failed { failure: FailureKind::SwitchFailed };
            return;
        }
        // A staged library waiting for the next launch ("Later") opens straight at "Restore is ready".
        if swap_ready {
            i.step = Step::Ready;
            return;
        }
        if let Err(f) = probe {
            if f.code == "recovery_paused" {
                i.step = Step::Locked { until_ms: lock_end(&f, now) };
            }
        }
    }

    fn reset(i: &mut Inner) {
        i.step = Step::Choose;
        i.problem = None;
        i.picker_notice = None;
        i.rows.clear();
        i.selected = None;
        i.key = None;
        i.file_text = None;
        i.go_back_confirmed = false;
        // A sync key kept from an earlier pass is dropped: a new pass enrols again.
        i.sync_key = None;
        i.job = None;
    }

    // MARK: The key

    pub fn choose_words(&self) {
        self.lock().step = Step::Words;
    }

    /// Back to the first step, dropping anything typed or opened.
    pub fn back(&self) {
        let mut i = self.lock();
        Self::reset(&mut i);
    }

    pub fn choose_no_key(&self) {
        self.lock().step = Step::NoKey;
    }

    /// The recovery file's text, read by the shell from the file the person picked. Next: its passphrase.
    pub fn set_file(&self, text: Zeroizing<String>) {
        let mut i = self.lock();
        i.file_text = Some(text);
        i.problem = None;
        i.step = Step::FilePassphrase;
    }

    /// The local check runs before the server hears anything, so a typo never spends one of the five tries.
    pub fn submit_words(&self, words: Vec<String>) {
        let words = Zeroizing::new(words);
        let diagnosis = self.env.diagnose(&words);
        let mut i = self.lock();
        match diagnosis {
            Diagnosis::Ok => {
                i.key = Some(KeyInput::Words(words));
                i.problem = None;
                i.step = Step::SignOutNotice;
            }
            Diagnosis::BadWord(n) => i.problem = Some(Problem::BadWord { position: n as u32 }),
            Diagnosis::BadChecksum => i.problem = Some(Problem::BadChecksum),
        }
    }

    pub fn submit_file(&self, passphrase: String) {
        let mut i = self.lock();
        let Some(text) = i.file_text.clone() else { return };
        if passphrase.is_empty() {
            return;
        }
        i.key = Some(KeyInput::File { text, passphrase: Zeroizing::new(passphrase) });
        i.problem = None;
        i.step = Step::SignOutNotice;
    }

    /// "Cancel" on the sign-out notice: nothing was sent.
    pub fn cancel_notice(&self) {
        let mut i = self.lock();
        i.step = if i.file_text.is_some() && !matches!(i.key, Some(KeyInput::Words(_))) { Step::FilePassphrase } else { Step::Words };
        i.key = None;
    }

    fn back_step(i: &Inner, from_file: bool) -> Step {
        if from_file && i.file_text.is_some() { Step::FilePassphrase } else { Step::Words }
    }

    /// "Continue" on the sign-out notice: prove the key, enrol this computer, then look for backups. Blocks.
    pub fn continue_after_notice(&self) {
        let (key, from_file) = {
            let mut i = self.lock();
            match i.key.take() {
                Some(k) => {
                    let from_file = matches!(k, KeyInput::File { .. });
                    i.step = Step::Working;
                    (k, from_file)
                }
                None => {
                    i.problem = Some(Problem::Generic);
                    i.step = Step::Words;
                    return;
                }
            }
        };
        // The marker is kept before the enrolment is sent; if it cannot be, nothing is sent.
        if self.env.begin_enrol().is_err() {
            let mut i = self.lock();
            i.problem = Some(Problem::Generic);
            i.step = Self::back_step(&i, from_file);
            return;
        }
        let result = self.env.enrol(&key);
        drop(key);
        match result {
            Ok(sync_key) => {
                // Saved before anything is listed, so a crash after this still has the key and the hold.
                if self.env.save_key(&sync_key).is_err() {
                    self.env.end_enrol_without_key(true);
                    self.lock().step = Step::Failed { failure: FailureKind::Generic };
                    return;
                }
                {
                    let mut i = self.lock();
                    i.sync_key = Some(sync_key);
                    i.file_text = None;
                }
                self.list_backups();
            }
            Err(f) => self.enrol_failed(&f, from_file),
        }
    }

    fn enrol_failed(&self, f: &Failure, from_file: bool) {
        // Only an answer the server may not have given leaves the "key not saved" marker set.
        let unknown = matches!(f.code.as_str(), "offline" | "server_error" | "damaged");
        self.env.end_enrol_without_key(unknown);
        let now = self.env.now_ms();
        let mut i = self.lock();
        let back = Self::back_step(&i, from_file);
        match f.code.as_str() {
            "wrong_key" => {
                i.problem = Some(Problem::WrongKey);
                i.step = back;
            }
            "recovery_paused" => i.step = Step::Locked { until_ms: lock_end(f, now) },
            "wrong_passphrase" => {
                i.problem = Some(Problem::WrongFilePassphrase);
                i.step = Step::FilePassphrase;
            }
            "offline" => {
                i.problem = Some(Problem::Unreachable);
                i.step = back;
            }
            "device_unavailable" => {
                i.problem = Some(Problem::DeviceUnavailable);
                i.step = back;
            }
            "damaged" => i.step = Step::Failed { failure: FailureKind::KeyDidNotOpen },
            _ => {
                i.problem = Some(Problem::Generic);
                i.step = back;
            }
        }
    }

    // MARK: The picker

    fn list_backups(&self) {
        let key = {
            let mut i = self.lock();
            i.step = Step::Working;
            match i.sync_key.as_ref() {
                Some(k) => SyncKey::from_bytes(k.to_bytes()),
                None => return,
            }
        };
        let result = self.env.list(&key);
        let mut i = self.lock();
        match result {
            Ok(list) if list.is_empty() => i.step = Step::NoBackups,
            Ok(list) => {
                i.selected = list.iter().find(|r| r.state == RowKind::Openable).map(|r| r.id.clone());
                i.rows = list;
                i.picker_notice = None;
                i.step = Step::Picker;
            }
            // The server says this account has none; the app never compares plans.
            Err(f) if f.code == "not_available" || f.code == "not_rolled_out" => i.step = Step::NoBackups,
            Err(f) => i.step = Step::Failed { failure: if f.code == "offline" { FailureKind::Server } else { FailureKind::Generic } },
        }
    }

    pub fn select(&self, id: &str) {
        let mut i = self.lock();
        if i.rows.iter().any(|r| r.id == id) {
            i.selected = Some(id.to_string());
            i.picker_notice = None;
        }
    }

    /// No backups, or the person left the picker: sync starts as for any signed-in computer.
    pub fn continue_without_restore(&self) {
        self.env.release();
        self.close();
    }

    // MARK: The restore

    /// The dry run, then the download into the staged library. Blocks; the screen reads [`Session::view`] meanwhile.
    pub fn restore_selected(&self) {
        let (row, key) = {
            let mut i = self.lock();
            let Some(id) = i.selected.clone() else { return };
            let Some(row) = i.rows.iter().find(|r| r.id == id).cloned() else { return };
            match row.state {
                RowKind::Newer => {
                    i.picker_notice = Some(PickerNotice::Newer);
                    return;
                }
                RowKind::Unreadable => {
                    i.picker_notice = Some(PickerNotice::CannotOpen);
                    return;
                }
                RowKind::Openable => {}
            }
            let Some(k) = i.sync_key.as_ref() else { return };
            (row, SyncKey::from_bytes(k.to_bytes()))
        };
        let needed = row.bytes.saturating_mul(DISK_FACTOR);
        if self.env.free_disk_bytes() < needed {
            self.lock().step = Step::Failed { failure: FailureKind::LowDisk { needed_bytes: needed } };
            return;
        }
        // The library in use is replaced: say what happens and ask first, before anything is saved or built.
        if self.env.existing_library() {
            let mut i = self.lock();
            if !i.go_back_confirmed {
                i.step = Step::ConfirmGoBack;
                return;
            }
        }
        let Some(job) = self.env.job(&row.id) else {
            self.lock().step = Step::Failed { failure: FailureKind::Generic };
            return;
        };
        self.cancel.store(false, Ordering::SeqCst);
        {
            let mut i = self.lock();
            i.picker_notice = None;
            i.job = Some(job.clone());
            i.step = Step::Checking;
        }
        if let Err(f) = self.env.check(&key, &job, &self.cancel, &mut |_| {}) {
            self.restore_failed(&f, &job, f.code == "damaged");
            return;
        }
        // What the person has now is saved before anything is built beside it. Only a finished, verified backup passes.
        if self.env.existing_library() {
            self.lock().step = Step::Working;
            if !self.env.snapshot_current() {
                let mut i = self.lock();
                i.go_back_confirmed = false;
                i.step = Step::Failed { failure: FailureKind::SnapshotFailed };
                return;
            }
        }
        let total = row.bytes;
        self.lock().step = Step::Downloading { done_bytes: 0, total_bytes: total };
        let mut progressed = |done: u64| {
            let mut i = self.lock();
            if matches!(i.step, Step::Downloading { .. }) {
                i.step = Step::Downloading { done_bytes: done.min(total.max(done)), total_bytes: total };
            }
        };
        match self.env.run(&key, &job, &self.cancel, &mut progressed) {
            Ok(()) => match self.env.stage(&job) {
                Ok(()) => self.lock().step = Step::Ready,
                Err(f) => self.restore_failed(&f, &job, false),
            },
            Err(f) => self.restore_failed(&f, &job, f.code == "damaged"),
        }
    }

    fn restore_failed(&self, f: &Failure, job: &Job, drop_cache: bool) {
        // A piece that fails its checks may be a bad copy in the cache: the next try fetches it again.
        if drop_cache {
            self.env.clear_cache(&job.cache_dir);
        }
        let mut i = self.lock();
        match f.code.as_str() {
            "cancelled" => i.step = Step::Picker,
            "incomplete" | "damaged" => {
                i.picker_notice = Some(PickerNotice::CannotOpen);
                i.step = Step::Picker;
            }
            "newer_than_this_app" => {
                i.picker_notice = Some(PickerNotice::Newer);
                i.step = Step::Picker;
            }
            _ => i.step = Step::Failed { failure: FailureKind::Interrupted },
        }
    }

    /// "Stop": the run ends at the next piece and the pieces stay for the next try.
    pub fn stop(&self) {
        self.cancel.store(true, Ordering::SeqCst);
    }

    /// "Restart now" on the Ready screen. Off while a meeting records.
    pub fn restart_now(&self) {
        if !matches!(self.lock().step, Step::Ready) {
            return;
        }
        if self.env.recording() {
            self.lock().problem = Some(Problem::Recording);
            return;
        }
        self.lock().problem = None;
        self.env.restart();
    }

    /// "Restore" on the confirm: the same row is restored, now that the person has said yes.
    pub fn confirm_go_back(&self) {
        {
            let mut i = self.lock();
            if !matches!(i.step, Step::ConfirmGoBack) {
                return;
            }
            i.go_back_confirmed = true;
        }
        self.restore_selected();
    }

    /// "Cancel" on the confirm: back to the picker, nothing saved or built.
    pub fn cancel_go_back(&self) {
        let mut i = self.lock();
        if matches!(i.step, Step::ConfirmGoBack) {
            i.go_back_confirmed = false;
            i.step = Step::Picker;
        }
    }

    /// "Try again" after a stop: the same row is still chosen.
    pub fn try_again(&self) {
        let has_rows = !self.lock().rows.is_empty();
        if !has_rows {
            self.close();
            return;
        }
        self.lock().step = Step::Picker;
        self.restore_selected();
    }

    /// Gives up a restore: the pieces and the staged library are removed. Sync stays held until the person chooses.
    pub fn abandon_cache(&self) {
        let job = self.lock().job.take();
        if let Some(job) = job {
            self.env.clear_cache(&job.cache_dir);
        }
    }

    // MARK: Ending

    /// Closes the screen: the words, the passphrase, the file and the keys are dropped from memory.
    pub fn close(&self) {
        self.clear_secrets();
        let mut i = self.lock();
        i.step = Step::Choose;
        i.rows.clear();
        i.selected = None;
        i.problem = None;
        i.picker_notice = None;
    }

    /// Drops the words, the passphrase, the file text and the sync key from memory.
    pub fn clear_secrets(&self) {
        let mut i = self.lock();
        i.key = None;
        i.file_text = None;
        i.sync_key = None;
    }
}

fn lock_end(f: &Failure, now_ms: i64) -> i64 {
    // The server sends no wait time with its 429 unless it did, so the lock is taken as the full ten minutes: the real
    // end can only be earlier.
    now_ms + f.retry_after_s.unwrap_or(DEFAULT_LOCK_SECONDS) as i64 * 1000
}
