//! Settings > Sync & Devices > Backups (backups phase 3, d1b): the card's facts and its buttons. The words are the
//! UI's (`backupCardModel.ts`, the contract's section 2); this only says what is true: the server's status, what
//! the scheduler keeps, and what is running. Every button returns the card again, so the screen never guesses.
//!
//! No token, key or session is in a view: a failure is its code and the library's own message.

use std::sync::Arc;

use backup::http::Status;
use backup::schedule::{Health, Wait};
use schemars::JsonSchema;
use serde::Serialize;
use tauri::State;

use crate::backup::scheduler::{CardInputs, Phase, Scheduler};
use crate::state::AppState;

/// What the card reads from `/v1/backup/status`: only the fields it has words for.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupStatusView {
    pub available: bool,
    pub eligible: bool,
    /// `full`, `restore_only` or `none`, as the server said it.
    pub access: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    pub bytes_stored: u64,
    pub soft_cap_bytes: u64,
    pub hard_cap_bytes: u64,
    pub soft_cap_reached: bool,
    pub hard_cap_reached: bool,
    pub restorable_until: Option<i64>,
    pub recovery_key_exists: bool,
    pub reconfirm_needed: bool,
}

impl From<&Status> for BackupStatusView {
    fn from(s: &Status) -> Self {
        BackupStatusView {
            available: s.available,
            eligible: s.eligible,
            access: s.access.clone(),
            reason: s.reason.clone(),
            message: s.message.clone(),
            bytes_stored: s.bytes_stored,
            soft_cap_bytes: s.soft_cap_bytes,
            hard_cap_bytes: s.hard_cap_bytes,
            soft_cap_reached: s.soft_cap_reached,
            hard_cap_reached: s.hard_cap_reached,
            restorable_until: s.restorable_until,
            recovery_key_exists: s.recovery_key.exists,
            reconfirm_needed: s.recovery_key.reconfirm_needed,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BackupHealthView {
    NoBackupYet,
    Healthy,
    Behind,
    Overdue,
    Failing,
}

impl From<Health> for BackupHealthView {
    fn from(h: Health) -> Self {
        match h {
            Health::NoBackupYet => BackupHealthView::NoBackupYet,
            Health::Healthy => BackupHealthView::Healthy,
            Health::Behind => BackupHealthView::Behind,
            Health::Overdue => BackupHealthView::Overdue,
            Health::Failing => BackupHealthView::Failing,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BackupRunView {
    Idle,
    Running { manual: bool, done_bytes: u64, total_bytes: u64, fraction: f64, elapsed_seconds: f64 },
    /// Pause was pressed: how far the first backup got, in the same bytes as the total.
    Paused { done_bytes: u64, total_bytes: u64 },
}

/// Why the last look did not run a backup.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BackupWaitView {
    Off,
    NeedsKey,
    SignedOut,
    NotDue,
    Asleep,
    Power,
    Disk { needed_bytes: u64 },
    DailyLimit,
    Backoff { until_ms: i64 },
    Wifi,
}

impl From<Wait> for BackupWaitView {
    fn from(w: Wait) -> Self {
        match w {
            Wait::Off => BackupWaitView::Off,
            Wait::NeedsKey => BackupWaitView::NeedsKey,
            Wait::SignedOut => BackupWaitView::SignedOut,
            Wait::NotDue => BackupWaitView::NotDue,
            Wait::Asleep => BackupWaitView::Asleep,
            Wait::Power => BackupWaitView::Power,
            Wait::Disk { needed_bytes } => BackupWaitView::Disk { needed_bytes },
            Wait::DailyLimit => BackupWaitView::DailyLimit,
            Wait::Backoff { until_ms } => BackupWaitView::Backoff { until_ms },
            Wait::Wifi => BackupWaitView::Wifi,
        }
    }
}

/// Every fact the Backups card turns into words.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BackupCardView {
    pub now_ms: i64,
    pub status: Option<BackupStatusView>,
    /// The last status call failed (its code). With a `status` it is a stale answer.
    pub status_failure_code: Option<String>,
    pub enabled: bool,
    pub key_confirmed: bool,
    pub group_key_present: bool,
    pub last_verified_ms: Option<i64>,
    pub failures_in_row: u32,
    pub last_failure_code: Option<String>,
    /// For "Copy details". The library's own words: never a token or a key.
    pub last_failure_message: Option<String>,
    pub health: BackupHealthView,
    pub run: BackupRunView,
    pub wait: Option<BackupWaitView>,
    pub busy_elsewhere: bool,
    /// The test restore line (backups phase 3, c5).
    pub test_restore: BackupTestView,
}

/// Where the test restore stands. Times are unix milliseconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum BackupTestView {
    /// A verified backup exists and no test has run.
    NotRun,
    /// No verified backup yet: the button is off.
    NeedsBackup,
    Running,
    Passed { at_ms: i64 },
    Failed { at_ms: i64 },
}

/// The card for what the scheduler knows now.
pub fn card_view(i: &CardInputs) -> BackupCardView {
    let run = match &i.phase {
        Phase::Running { manual } => {
            let fraction = i
                .progress
                .as_ref()
                .filter(|p| p.tables_total > 0)
                .map(|p| (p.tables_done as f64 / p.tables_total as f64).clamp(0.0, 1.0))
                .unwrap_or(0.0);
            let elapsed_ms = i.run_started_ms.map(|s| (i.now_ms - s).max(0)).unwrap_or(0);
            BackupRunView::Running {
                manual: *manual,
                done_bytes: (fraction * i.total_bytes as f64) as u64,
                total_bytes: i.total_bytes,
                fraction,
                elapsed_seconds: elapsed_ms as f64 / 1000.0,
            }
        }
        Phase::Idle if i.paused => {
            let (done, total) = i.paused_at.unwrap_or((0, i.total_bytes as i64));
            BackupRunView::Paused { done_bytes: done.max(0) as u64, total_bytes: total.max(0) as u64 }
        }
        Phase::Idle | Phase::TestingRestore | Phase::RemovingBackups => BackupRunView::Idle,
    };
    let test_restore = if matches!(i.phase, Phase::TestingRestore) {
        BackupTestView::Running
    } else {
        match (i.last_test_ms, i.last_test_passed) {
            (Some(at_ms), Some(false)) => BackupTestView::Failed { at_ms },
            (Some(at_ms), _) => BackupTestView::Passed { at_ms },
            (None, _) if i.last_verified_ms.is_none() => BackupTestView::NeedsBackup,
            (None, _) => BackupTestView::NotRun,
        }
    };
    BackupCardView {
        now_ms: i.now_ms,
        status: i.status.as_ref().map(BackupStatusView::from),
        status_failure_code: i.status_failure.as_ref().map(|f| f.code.clone()),
        enabled: i.enabled,
        key_confirmed: i.key_confirmed,
        group_key_present: i.group_key_present,
        last_verified_ms: i.last_verified_ms,
        failures_in_row: i.failures_in_row,
        last_failure_code: i.last_failure.as_ref().map(|f| f.code.clone()),
        last_failure_message: i.last_failure.as_ref().map(|f| f.message.clone()).filter(|m| !m.is_empty()),
        health: i.health.into(),
        run,
        wait: i.wait.map(BackupWaitView::from),
        busy_elsewhere: i.busy_elsewhere,
        test_restore,
    }
}

fn view(s: &Scheduler) -> BackupCardView {
    card_view(&s.card_inputs())
}

/// Runs `f` off the async runtime (a look can ask the server) and returns the card as it is afterwards.
async fn acting(state: &AppState, f: impl FnOnce(&Arc<Scheduler>) + Send + 'static) -> Option<BackupCardView> {
    let scheduler = state.backups.clone()?;
    tokio::task::spawn_blocking(move || {
        f(&scheduler);
        view(&scheduler)
    })
    .await
    .ok()
}

/// The card, as the Backups card opens: reads the library's state, and the server's status when it is old.
/// `None` when this PC has no backups scheduler (sync did not start).
#[tauri::command]
pub async fn backup_card(state: State<'_, AppState>) -> Result<Option<BackupCardView>, ()> {
    Ok(acting(&state, |s| s.open_card()).await)
}

/// The card as it is now, with no call to the server: what the screen polls while a backup runs.
#[tauri::command]
pub fn backup_card_now(state: State<'_, AppState>) -> Option<BackupCardView> {
    state.backups.as_ref().map(|s| view(s))
}

/// "Back up now": the same checks without the 20 hour rule, the power rule, the backoff and the daily limit.
/// "Test restore now". Returns the card as it is a moment later (the test runs on its own thread).
#[tauri::command]
pub async fn backup_test_restore_now(state: State<'_, AppState>) -> Result<Option<BackupCardView>, ()> {
    Ok(acting(&state, |s| s.test_restore_now()).await)
}

#[tauri::command]
pub async fn backup_back_up_now(state: State<'_, AppState>) -> Result<Option<BackupCardView>, ()> {
    Ok(acting(&state, |s| s.back_up_now()).await)
}

/// "Pause": the run stops at the next piece; what was uploaded stays.
#[tauri::command]
pub fn backup_pause(state: State<'_, AppState>) -> Option<BackupCardView> {
    let s = state.backups.as_ref()?;
    s.pause();
    Some(view(s))
}

/// "Resume" after a pause: a normal run.
#[tauri::command]
pub async fn backup_resume(state: State<'_, AppState>) -> Result<Option<BackupCardView>, ()> {
    Ok(acting(&state, |s| s.resume()).await)
}

/// "Try again": asks the server again, then runs a failed backup again or looks once more.
#[tauri::command]
pub async fn backup_try_again(state: State<'_, AppState>) -> Result<Option<BackupCardView>, ()> {
    Ok(acting(&state, |s| s.try_again()).await)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backup::scheduler::{Failure, ProgressView};
    use backup::http::RecoveryKeyStatus;

    fn inputs() -> CardInputs {
        CardInputs {
            now_ms: 1_000_000,
            status: None,
            status_failure: None,
            enabled: true,
            key_confirmed: true,
            group_key_present: true,
            last_verified_ms: None,
            failures_in_row: 0,
            last_failure: None,
            health: Health::NoBackupYet,
            phase: Phase::Idle,
            progress: None,
            run_started_ms: None,
            total_bytes: 0,
            wait: None,
            busy_elsewhere: false,
            paused: false,
            paused_at: None,
            last_test_ms: None,
            last_test_passed: None,
        }
    }

    #[test]
    fn a_running_backup_reports_its_share_its_bytes_and_how_long_it_has_gone() {
        let mut i = inputs();
        i.phase = Phase::Running { manual: true };
        i.total_bytes = 400;
        i.run_started_ms = Some(1_000_000 - 90_000);
        i.progress = Some(ProgressView { table: "meeting".into(), tables_done: 1, tables_total: 4, rows_done: 10 });
        let BackupRunView::Running { manual, done_bytes, total_bytes, fraction, elapsed_seconds } = card_view(&i).run else { panic!("running") };
        assert!(manual);
        assert_eq!((done_bytes, total_bytes), (100, 400));
        assert_eq!(fraction, 0.25);
        assert_eq!(elapsed_seconds, 90.0);
    }

    #[test]
    fn a_run_that_has_reported_nothing_yet_is_at_zero_not_a_division_by_zero() {
        let mut i = inputs();
        i.phase = Phase::Running { manual: false };
        i.total_bytes = 400;
        i.progress = Some(ProgressView { table: String::new(), tables_done: 0, tables_total: 0, rows_done: 0 });
        let BackupRunView::Running { fraction, done_bytes, .. } = card_view(&i).run else { panic!("running") };
        assert_eq!((fraction, done_bytes), (0.0, 0));
    }

    #[test]
    fn a_paused_backup_says_how_far_it_got() {
        let mut i = inputs();
        i.paused = true;
        i.paused_at = Some((120, 400));
        assert_eq!(card_view(&i).run, BackupRunView::Paused { done_bytes: 120, total_bytes: 400 });
        // A running backup wins over a stale pause.
        i.phase = Phase::Running { manual: false };
        assert!(matches!(card_view(&i).run, BackupRunView::Running { .. }));
    }

    #[test]
    fn the_server_status_and_a_failure_come_across_as_codes_and_words() {
        let mut i = inputs();
        i.status = Some(Status {
            available: true,
            eligible: true,
            access: "full".into(),
            bytes_stored: 400,
            recovery_key: RecoveryKeyStatus { exists: true, reconfirm_needed: true, ..RecoveryKeyStatus::default() },
            ..Status::default()
        });
        i.status_failure = Some(Failure::new("offline", "no route"));
        i.last_failure = Some(Failure::new("io", ""));
        i.wait = Some(Wait::Disk { needed_bytes: 1_200 });
        let v = card_view(&i);
        let s = v.status.expect("status");
        assert!(s.available && s.recovery_key_exists && s.reconfirm_needed);
        assert_eq!(s.bytes_stored, 400);
        assert_eq!(v.status_failure_code.as_deref(), Some("offline"));
        assert_eq!(v.last_failure_code.as_deref(), Some("io"));
        assert_eq!(v.last_failure_message, None, "an empty message is no message");
        assert_eq!(v.wait, Some(BackupWaitView::Disk { needed_bytes: 1_200 }));
    }

    /// The view is plain facts: nothing in it can carry a token, because nothing it is built from does.
    #[test]
    fn the_view_names_no_token_or_key() {
        let json = serde_json::to_string(&card_view(&inputs())).unwrap().to_lowercase();
        for word in ["token", "secret", "password", "words"] {
            assert!(!json.contains(word), "{word} in {json}");
        }
    }
}
