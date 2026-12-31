//! FR-RTN-1..4: the routine scheduler's tick. Moved from `core/ffi::whimbrel_routines_tick`
//! (M3.0). The other `whimbrel_routines_*` C functions are single-`Store`-call
//! pass-throughs and have no twin here — a Rust shell calls `memory::Store` directly.

use std::collections::{HashMap, HashSet};

use chrono::TimeZone;

use crate::routing::{build_chain_for_routine, RoutineModelPref, RoutingConfig, Transport};

/// Tests: the chain every routine of this thread's [`tick`] runs down (a recording transport), in place of the
/// one built from routing.
#[cfg(test)]
pub(crate) type TestChain = Box<dyn Fn(&memory::Store) -> Vec<llm::ChainLink>>;

#[cfg(test)]
thread_local! {
    pub(crate) static TEST_CHAIN: std::cell::RefCell<Option<TestChain>> = const { std::cell::RefCell::new(None) };
}

/// The routine's chain without over-budget providers; `Err` when a spent budget stops the
/// run. A pinned model that made it to the front of the chain does not fall through.
/// `transport`, when set, makes each link's client ([`crate::routing::with_transport`]).
fn routine_chain(
    store: &memory::Store,
    model_pref: &str,
    ollama_model: &str,
    routing: &RoutingConfig,
    now_unix_ms: i64,
    transport: Option<&Transport>,
) -> Result<Vec<llm::ChainLink>, crate::budget::BudgetSpent> {
    #[cfg(test)]
    if let Some(chain) = TEST_CHAIN.with(|c| c.borrow().as_ref().map(|f| f(store))) {
        return Ok(chain);
    }
    let pref = RoutineModelPref::parse(model_pref);
    let chain = build_chain_for_routine(&pref, ollama_model, routing, &crate::exclusion::current_gate(store));
    let chain = match transport {
        Some(t) => crate::routing::with_transport(store, chain, t),
        None => chain,
    };
    let pinned = matches!(&pref, RoutineModelPref::Pinned { provider, .. } if chain.first().is_some_and(|l| l.provider == *provider));
    crate::budget::apply_budgets(store, chain, pinned, now_unix_ms)
}

/// The spend cap, then [`routine_chain`]. The spend-cap refusal is recorded once per routine per UTC
/// day (route `routine:<id>`), not on every minute's check while the routine stays due.
#[allow(clippy::too_many_arguments)]
fn model_chain(
    store: &memory::Store,
    routine: &memory::Routine,
    ollama_model: &str,
    routing: &RoutingConfig,
    now_unix_ms: i64,
    transport: Option<&Transport>,
) -> Result<Vec<llm::ChainLink>, SkipReason> {
    let route = format!("routine:{}", routine.id);
    if llm::check_spend_cap_noting_once_a_day(store, &routing.spend_cap_config(), None, &route, now_unix_ms).is_err() {
        // The cap's day is UTC (`llm::check_spend_cap`): it resets at the next UTC midnight.
        let reset_at_unix_ms = (now_unix_ms.div_euclid(DAY_MS) + 1) * DAY_MS;
        return Err(SkipReason::SpendCap { reset_at_unix_ms });
    }
    routine_chain(store, &routine.model_pref, ollama_model, routing, now_unix_ms, transport)
        .map_err(|spent| SkipReason::BudgetSpent { provider: spent.provider.as_str().to_string() })
}

/// The `kv_meta` record of the links that answered one routine unreadably over one window, each
/// with the error it is counted as while it is not asked again.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Unread {
    window_start_unix_ms: i64,
    links: Vec<(String, String)>,
}

/// [`llm::try_chain_with_failures`] for a digest, whose answer has to be read. A link that answered
/// this routine unreadably, or was cut off, over the window starting at `window_start_unix_ms` is not
/// asked again for it: the answer was paid for, and the routine stays due every minute. It is counted
/// among the failures as before, so the skip is still reported. A link that never answered (offline,
/// a server down) is retried as ever. `by_person` (Run now) asks every link and records nothing.
fn try_digest_chain<'a, T>(
    store: &memory::Store,
    routine_id: i64,
    window_start_unix_ms: i64,
    by_person: bool,
    chain: &'a [llm::ChainLink],
    mut attempt: impl FnMut(&llm::ChainLink, &dyn llm::LlmClient) -> Result<T, llm::LlmError>,
) -> Result<(T, &'a llm::ChainLink), Vec<llm::ProviderFailureKind>> {
    let key = format!("routine_unread_answer:{routine_id}");
    let mut unread = store
        .get_meta(&key)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<Unread>(&raw).ok())
        .filter(|u| u.window_start_unix_ms == window_start_unix_ms)
        .unwrap_or(Unread { window_start_unix_ms, links: Vec::new() });
    llm::try_chain_with_failures(chain, |link| {
        let name = format!("{}/{}", link.provider.as_str(), link.model);
        if let Some((_, reason)) = unread.links.iter().find(|(asked, _)| !by_person && *asked == name) {
            return Err(llm::LlmError::Provider(reason.clone()));
        }
        let (result, answered) = crate::util::logging_unread(store, link, "routine", |client| attempt(link, client));
        // A cut-off answer is rejected inside the client, so it never reads as answered.
        let cut_off = match &result {
            Err(llm::LlmError::Provider(m)) if m == llm::OLLAMA_CUT_OFF || m.starts_with(llm::ANTHROPIC_CUT_OFF) => Some(m.clone()),
            _ => None,
        };
        let reason = cut_off.or_else(|| answered.then(|| "its answer could not be read".to_string()));
        if let Some(reason) = reason.filter(|_| !by_person) {
            unread.links.push((name, reason));
            if let Ok(raw) = serde_json::to_string(&unread) {
                let _ = store.set_meta(&key, &raw);
            }
        }
        result
    })
}

/// Longest `detail` a skip carries, in characters.
const MAX_DETAIL_CHARS: usize = 300;

/// An error on one line, at most [`MAX_DETAIL_CHARS`] characters plus "…".
pub fn one_line(err: &dyn std::fmt::Display) -> String {
    let line = err.to_string().split_whitespace().collect::<Vec<_>>().join(" ");
    let mut kept: String = line.chars().take(MAX_DETAIL_CHARS).collect();
    if line.chars().count() > MAX_DETAIL_CHARS {
        kept.push('…');
    }
    kept
}

/// Why a due routine did not run in one check (#1273). Only reasons the person can act on or should
/// know about: the design's own waits (not due, a draft still waits, the cloud runner's turn, failover
/// not yet eligible, a meeting recording) are not reported. The routine is due again next check.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum SkipReason {
    /// Today's spending limit is reached; it resets at `reset_at_unix_ms` (the next UTC midnight).
    SpendCap { reset_at_unix_ms: i64 },
    /// The monthly budget of `provider` (its id, such as `openai`) is used up.
    BudgetSpent { provider: String },
    /// Every model in the chain failed, in chain order. Never a provider's error text.
    NoModelAnswered { failures: Vec<llm::ProviderFailureKind> },
    /// The routine's last run could not be read, so whether it is due is unknown.
    LastRunUnreadable { detail: String },
    /// The model answered but the run could not be saved.
    NotSaved { detail: String },
}

/// One routine a check skipped, and why.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Skip {
    pub routine_id: i64,
    #[serde(flatten)]
    pub reason: SkipReason,
}

/// What one check did: the runs it made and the due routines it skipped.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TickReport {
    pub runs: Vec<memory::RoutineRun>,
    pub skipped: Vec<Skip>,
}

/// Local midnight of `now_local`'s calendar day in UTC milliseconds, falling back to
/// `now_unix_ms` when the local date can't be resolved (DST gap).
pub(crate) fn local_midnight_ms(now_local: chrono::DateTime<chrono::Local>, now_unix_ms: i64) -> i64 {
    now_local
        .date_naive()
        .and_hms_opt(0, 0, 0)
        .and_then(|dt| now_local.timezone().from_local_datetime(&dt).single())
        .map(|dt| dt.timestamp_millis())
        .unwrap_or(now_unix_ms)
}

/// Who may run routines on this device (docs/superpowers/specs/2026-10-12-routines-safety-net-design.md).
/// `Full`: everything due. `Failover`: another device is the primary, so only the read-only
/// routines that are 3 hours overdue (`routines::failover_eligible`). `Off`: seed only.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunGate {
    Off,
    Full,
    Failover,
}

impl RunGate {
    /// The FFI encoding: 0 = Off, 1 = Full, 2 = Failover. Anything else is Off, so a bad value
    /// can never run routines.
    pub fn from_byte(b: u8) -> Self {
        match b {
            1 => RunGate::Full,
            2 => RunGate::Failover,
            _ => RunGate::Off,
        }
    }
}

/// `true` means every due routine runs; `false` means none. Keeps callers that predate the
/// failover state (Windows, older tests) unchanged.
impl From<bool> for RunGate {
    fn from(may_run: bool) -> Self {
        if may_run { RunGate::Full } else { RunGate::Off }
    }
}

/// One scheduler tick, called every ~60 seconds by the shell.
///
/// Seeds any missing built-in routine (Daily Brief enabled at `08:30`; Focus Time, EOD
/// Recap and Weekly Digest disabled — write-capable routines are never silently on),
/// then checks every enabled routine against `routines::is_due` using `now_unix_ms`
/// converted to this machine's local timezone, both for the due-check and for the
/// day/week window bounds. Write steps (calendar event, email draft) are never executed
/// directly: they're persisted `PendingApproval` and gated behind the approval-gate
/// `Store` methods. Returns the runs that actually completed this tick (usually empty).
///
/// `Err` only if the `routine` table itself could not be read, before any routine was
/// considered. A spend-cap rejection, a spent budget or exhausted provider chain for one due routine does NOT fail
/// the tick — that routine is skipped (no `routine_run` row) and is due again next tick.
/// `routing` is only consulted when a routine is actually due; `gmail_connected` /
/// `recipient_email` only by the EOD Recap and Weekly Digest arms. `gate` Off makes this a
/// seed-only call: nothing runs; Failover runs only the read-only routines that are 3 hours overdue.
#[allow(clippy::too_many_arguments)]
pub fn tick(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: impl Into<RunGate>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    tick_report(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, gate).map(|r| r.runs)
}

/// [`tick`], plus the due routines it skipped and why ([`SkipReason`]).
#[allow(clippy::too_many_arguments)]
pub fn tick_report(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: impl Into<RunGate>,
) -> rusqlite::Result<TickReport> {
    run_due(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, gate.into(), Scope::Every, None)
}

/// Which routines the cloud runner owns (spec 2026-11-15-cloud-routine-runner-design.md, Amendment 8),
/// read from synced settings by the caller.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CloudPolicy {
    /// The templates flagged to run in the cloud, by their stored name (`daily_brief`, `eod_recap`, ...).
    /// A template that is not [`routines::cloud_eligible`] is never treated as flagged.
    pub cloud_templates: Vec<String>,
    /// Whether the runner's heartbeat is under its grace period old.
    pub runner_fresh: bool,
    /// Each template's ready-by time ("HH:MM", from `routine.<template>.readyBy`). Empty means every
    /// routine keeps its schedule.
    pub ready_by: HashMap<String, String>,
}

/// The run time the runner allows for when it starts a routine before its ready-by time. A placeholder
/// until the author-only phase measures the p95 (plan Task 9).
pub const READY_BY_P95_MS: i64 = 180_000;

/// The safety margin added to [`READY_BY_P95_MS`]. A placeholder until Task 9 measures.
pub const READY_BY_MARGIN_MS: i64 = 120_000;

/// The latest local time a device waits until before it stands in for a cloud routine with a ready-by
/// time: a ready-by whose grace would end after it (or tomorrow) stands in here instead, unless the
/// ready-by itself is later, when it stands in at the ready-by.
pub const DEVICE_STAND_IN_CAP_HHMM: &str = "23:30";

impl CloudPolicy {
    pub(crate) fn flags(&self, t: &memory::RoutineTemplate) -> bool {
        routines::cloud_eligible(t) && self.cloud_templates.iter().any(|c| *c == template_name(t))
    }

    /// The ready-by time set for `t`, if any.
    fn ready_by_for(&self, t: &memory::RoutineTemplate) -> Option<&str> {
        self.ready_by.get(&template_name(t)).map(String::as_str)
    }
}

/// Who is calling [`tick_cloud`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunnerRole {
    /// The cloud runner: no local model, no connectors.
    Runner,
    /// A person's own device.
    Device,
}

/// The stored name of `t`, as its serde form.
fn template_name(t: &memory::RoutineTemplate) -> String {
    serde_json::to_value(t).ok().and_then(|v| v.as_str().map(str::to_string)).unwrap_or_default()
}

/// The note on a run the runner could not make because the client settings keep it off hosted models
/// (Amendment 7). Not translated yet: `memory::l10n::text` falls back to this English key.
pub const LEFT_FOR_YOUR_COMPUTER: &str = "Left for your computer: your client settings keep this routine off hosted AI.";

/// The `output_json` field marking a run as [`LEFT_FOR_YOUR_COMPUTER`]; its value is why.
pub const LEFT_FOR_COMPUTER_FIELD: &str = "left_for_computer";

/// Whether `run` is the runner's "left for your computer" row: the computer does not count it as
/// that day's run.
pub fn is_left_for_computer(run: &memory::RoutineRun) -> bool {
    run.status == memory::RunStatus::Failed
        && serde_json::from_str::<serde_json::Value>(&run.output_json).is_ok_and(|j| j.get(LEFT_FOR_COMPUTER_FIELD).is_some())
}

/// [`tick`] for an account with the cloud runner.
///
/// On a `Device`, a routine flagged for the cloud is skipped until `routines::FAILOVER_GRACE_MS`
/// past its ready-by time (its scheduled time when it has none; with a ready-by, no later than
/// [`DEVICE_STAND_IN_CAP_HHMM`] and never before the ready-by), fresh runner or stale; after that it
/// runs here if no run is dated today
/// (the runner made nothing: spend cap, no provider, provider down, or no runner at all). A run the
/// runner left for this computer today is not counted as that day's run, so the device takes it back
/// at once. `gate` applies throughout. Unflagged routines behave as in [`tick`]. `runner_fresh` does
/// not change the device's rule today; it is kept for the caller's status display and later use.
///
/// On the `Runner`, only flagged and eligible templates run. One with a ready-by time is due once
/// [`routines::ready_by_start_ms`] (ready-by minus [`READY_BY_P95_MS`] and [`READY_BY_MARGIN_MS`]) has
/// passed today, else at its schedule; the once-a-day check is the same. `gate` is treated as `Full`, and no
/// email draft is made (`gmail_connected` and `recipient_email` are ignored). The chain is the
/// runner's own and passes the same exclusion filter and guard as on a device; when the guard
/// refuses (the request carries an excluded client, or the setting cannot be read) a `Failed` run
/// noted [`LEFT_FOR_YOUR_COMPUTER`] is stored instead, so the person's computer runs it. Meeting
/// prep is event-driven and is never run by either tick.
#[allow(clippy::too_many_arguments)]
pub fn tick_cloud(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: impl Into<RunGate>,
    policy: &CloudPolicy,
    role: RunnerRole,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    tick_cloud_with_transport(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, gate, policy, role, None)
}

/// [`tick_cloud_with_transport`], plus the due routines it skipped and why ([`SkipReason`]).
#[allow(clippy::too_many_arguments)]
pub fn tick_cloud_report(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: impl Into<RunGate>,
    policy: &CloudPolicy,
    role: RunnerRole,
    transport: Option<&Transport>,
) -> rusqlite::Result<TickReport> {
    let (gate, gmail_connected, recipient_email) = match role {
        RunnerRole::Runner => (RunGate::Full, false, None),
        RunnerRole::Device => (gate.into(), gmail_connected, recipient_email),
    };
    run_due(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, gate, Scope::Cloud(policy, role), transport)
}

/// [`tick_cloud`] with each chain link's client made by `transport` when it is set
/// ([`crate::routing::with_transport`]): the chain, its budgets and its exclusion gate are the
/// same. The cloud runner passes its own (`None` in production) so its tests need no network.
#[allow(clippy::too_many_arguments)]
pub fn tick_cloud_with_transport(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: impl Into<RunGate>,
    policy: &CloudPolicy,
    role: RunnerRole,
    transport: Option<&Transport>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    tick_cloud_report(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, gate, policy, role, transport)
        .map(|r| r.runs)
}

/// Which routines one tick considers.
#[derive(Clone, Copy)]
enum Scope<'a> {
    /// Every enabled routine ([`tick`]).
    Every,
    /// [`tick_cloud`]'s split between the runner and this device.
    Cloud(&'a CloudPolicy, RunnerRole),
    /// [`run_now`]: this one routine, now, whether or not it is due, on, or this device's to run.
    Only(i64),
}

/// What [`run_now`] did.
#[derive(Debug, Clone, PartialEq)]
pub enum RunNowOutcome {
    /// The runs it made (a run, and a pending draft when it proposed one). Empty when the run was
    /// skipped: the spend cap, a spent budget, no provider answered, or a draft still waits.
    Ran(Vec<memory::RoutineRun>),
    /// A meeting is recording; routines wait until it ends.
    Recording,
    /// Meeting Prep and the Away follow-up run per meeting, not on demand.
    NotRunnable,
    /// No routine has this id.
    NotFound,
}

/// Runs one routine now, on this device, because the person asked here (design decision 7: built-in
/// and custom routines alike). The schedule, the once-a-day rule, the switch and the primary-device
/// gate do not apply; the spend cap, budgets, the client exclusion filter and Limited Use do, exactly as
/// for a scheduled run. An after-meeting routine runs for the latest summarized meeting of the last week.
#[allow(clippy::too_many_arguments)]
pub fn run_now(
    store: &memory::Store,
    routine_id: i64,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
) -> rusqlite::Result<RunNowOutcome> {
    run_now_report(store, routine_id, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email).map(|r| r.outcome)
}

/// What [`run_now_report`] did: [`run_now`]'s outcome, plus why the routine did not run when it was
/// skipped (empty otherwise).
#[derive(Debug, Clone, PartialEq)]
pub struct RunNowReport {
    pub outcome: RunNowOutcome,
    pub skipped: Vec<Skip>,
}

/// [`run_now`], plus the reason when the run was skipped ([`SkipReason`]).
#[allow(clippy::too_many_arguments)]
pub fn run_now_report(
    store: &memory::Store,
    routine_id: i64,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
) -> rusqlite::Result<RunNowReport> {
    let only = |outcome| RunNowReport { outcome, skipped: Vec::new() };
    store.seed_builtin_routines()?;
    let Some(routine) = store.list_routines()?.into_iter().find(|r| r.id == routine_id) else {
        return Ok(only(RunNowOutcome::NotFound));
    };
    if matches!(routine.template, memory::RoutineTemplate::MeetingPrep | memory::RoutineTemplate::AwayFollowUp) {
        return Ok(only(RunNowOutcome::NotRunnable));
    }
    if memory::background_gate::recording_pauses_background_work() {
        return Ok(only(RunNowOutcome::Recording));
    }
    let report = run_due(store, now_unix_ms, ollama_model, routing, today_events, gmail_connected, recipient_email, RunGate::Full, Scope::Only(routine_id), None)?;
    Ok(RunNowReport { outcome: RunNowOutcome::Ran(report.runs), skipped: report.skipped })
}

/// Whether anything was captured or any meeting began in `[start, end)`.
fn had_activity(store: &memory::Store, start: i64, end: i64) -> bool {
    store.capture_activity_by_device(start, end).is_ok_and(|a| !a.is_empty())
        || store.meetings_starting_between(start, end).is_ok_and(|m| !m.is_empty())
}

/// Whether a missed-day catch-up of `routine` may run on this device: always when every routine is
/// this device's; with the cloud runner, only a routine the runner does not own (a flagged one is made
/// by the runner, which is always up, and the device's own stand-in is the same-day one).
fn catch_up_runs_here(scope: Scope, routine: &memory::Routine) -> bool {
    match scope {
        Scope::Every => true,
        Scope::Cloud(policy, RunnerRole::Device) => !policy.flags(&routine.template),
        Scope::Cloud(_, RunnerRole::Runner) | Scope::Only(_) => false,
    }
}

/// How long an after-meeting routine looks back for meetings it has not run for: a device that just
/// became the primary does not work through days of other people's calls.
const AFTER_MEETING_LOOKBACK_MS: i64 = 6 * 60 * 60 * 1000;
/// Most meetings one tick runs an after-meeting routine for; the rest wait for the next tick.
const AFTER_MEETING_PER_TICK: usize = 2;
const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// The window a scheduled custom run reads: since its last run (at most a week back; a day for its
/// first run), the last day, or the last week, ending now.
fn custom_window(store: &memory::Store, routine: &memory::Routine, custom: &memory::custom_routine::CustomRoutine, now_unix_ms: i64) -> (i64, i64) {
    use memory::custom_routine::CustomWindow;
    let start = match custom.window {
        CustomWindow::LastDay => now_unix_ms - DAY_MS,
        CustomWindow::LastWeek => now_unix_ms - 7 * DAY_MS,
        CustomWindow::SinceLastRun => match store.most_recent_routine_run(routine.id).ok().flatten() {
            Some(run) => run.ran_at_unix_ms.clamp(now_unix_ms - 7 * DAY_MS, now_unix_ms),
            None => now_unix_ms - DAY_MS,
        },
    };
    (start, now_unix_ms)
}

/// Calendar events from the library for a custom run, `[from, until)`, without an excluded client's
/// (by the event's id, title and start, and by its attendees). Whether each came from Google Calendar
/// rides along for Limited Use.
fn custom_events(store: &memory::Store, filter: &llm::ContextFilter, from: i64, until: i64) -> Vec<routines::CustomEvent> {
    let rows = store.upcoming_calendar_events(from, until, 50).unwrap_or_default();
    let current;
    let filter = if filter.is_active() {
        filter
    } else {
        current = crate::exclusion::context_filter(store);
        &current
    };
    rows.into_iter()
        .filter_map(|e| {
            let id = e.external_id.split('#').next().unwrap_or_default().to_string();
            if filter.excludes_event(&id, &e.title, e.start_unix_ms) || filter.addresses_client(&e.attendees) {
                return None;
            }
            Some(routines::CustomEvent {
                id: Some(id),
                title: e.title,
                start_unix_ms: e.start_unix_ms,
                google: e.source == memory::limited_use::GOOGLE_CALENDAR_SOURCE,
            })
        })
        .collect()
}

/// One custom routine run over `[start, end)` (or one meeting), stored with its provenance, plus its
/// proposed draft unless an earlier one still waits. `Err` says why it was skipped: the spend cap, a
/// spent budget, no provider answered, or the run could not be saved (due again next tick, like every
/// routine).
#[allow(clippy::too_many_arguments)]
fn run_custom_once(
    store: &memory::Store,
    routine: &memory::Routine,
    custom: &memory::custom_routine::CustomRoutine,
    (start, end): (i64, i64),
    meeting_id: Option<i64>,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    transport: Option<&Transport>,
    scope: Scope,
    draft_waits: bool,
) -> Result<Vec<memory::RoutineRun>, SkipReason> {
    let chain = model_chain(store, routine, ollama_model, routing, now_unix_ms, transport)?;
    // A chain that can reach a hosted model gets no excluded client's material.
    let filter = crate::exclusion::filter_for_chain(store, &chain);
    let events = if meeting_id.is_none() && custom.reads(memory::custom_routine::CustomSource::Calendar) {
        // What is on from the window's start through the next day.
        custom_events(store, &filter, start, end + DAY_MS)
    } else {
        Vec::new()
    };
    let extra = llm::profile::compose_instructions("", &routing.profile, &routing.output_language);
    let input = routines::CustomRunInput {
        custom,
        window_start_unix_ms: start,
        window_end_unix_ms: end,
        events: &events,
        meeting_id,
        extra_instructions: &extra,
    };
    let tried = llm::try_chain_with_failures(&chain, |entry| {
        routines::run_custom_with(
            store,
            entry.client.as_ref(),
            &filter,
            &input,
            now_unix_ms,
            &routing.output_language,
            llm::limited_use::link_may_receive_google_data(entry, routing.google_data_policy()),
            llm::recap_context::recap_budget_tokens(entry.provider),
        )
    });
    let (outcome, entry) = match tried {
        Ok(done) => done,
        Err(failures) => {
            note_refusal(store, scope, routine.id, now_unix_ms, &routing.output_language, &failures);
            return Err(SkipReason::NoModelAnswered { failures });
        }
    };
    crate::util::log_link_usage(store, entry, "routine", outcome.token_usage);
    let mut new_run = outcome.new_run;
    new_run.routine_id = routine.id;
    let run_id = store.insert_routine_run(&new_run).map_err(|e| SkipReason::NotSaved { detail: one_line(&e) })?;
    let _ = store.set_routine_run_provenance(run_id, &crate::exclusion::provenance_for(store, &filter, outcome.input_refs));
    let mut out = vec![memory::RoutineRun {
        id: run_id,
        routine_id: routine.id,
        ran_at_unix_ms: new_run.ran_at_unix_ms,
        status: new_run.status,
        output_summary: new_run.output_summary,
        output_json: new_run.output_json,
    }];
    // A draft is only ever proposed: it waits in Pending Approvals, never auto-approved (a custom
    // routine's auto-approve is always off). One waits at a time.
    if let Some(mut draft) = outcome.draft.filter(|_| !draft_waits) {
        draft.routine_id = routine.id;
        if let Ok(id) = store.insert_pending_routine_run(&draft) {
            out.push(memory::RoutineRun {
                id,
                routine_id: routine.id,
                ran_at_unix_ms: draft.ran_at_unix_ms,
                status: memory::RunStatus::PendingApproval,
                output_summary: draft.output_summary,
                output_json: "{}".to_string(),
            });
        }
    }
    Ok(out)
}

/// On the runner, a chain the exclusion guard refused leaves a "left for your computer" row. Other
/// failures, and every failure on a device, skip the routine as before (due again next tick).
fn note_refusal(store: &memory::Store, scope: Scope, routine_id: i64, now_unix_ms: i64, lang: &str, failures: &[llm::ProviderFailureKind]) {
    if !matches!(scope, Scope::Cloud(_, RunnerRole::Runner)) {
        return;
    }
    let why = if failures.contains(&llm::ProviderFailureKind::ExclusionUnreadable) {
        "exclusion_unreadable"
    } else if failures.contains(&llm::ProviderFailureKind::ExcludedClient) {
        "excluded_client"
    } else {
        return;
    };
    let _ = store.insert_routine_run(&memory::NewRoutineRun {
        routine_id,
        ran_at_unix_ms: now_unix_ms,
        status: memory::RunStatus::Failed,
        output_summary: memory::l10n::text(lang, LEFT_FOR_YOUR_COMPUTER, &[]),
        output_json: serde_json::json!({ LEFT_FOR_COMPUTER_FIELD: why }).to_string(),
    });
}

#[allow(clippy::too_many_arguments)]
fn run_due(
    store: &memory::Store,
    now_unix_ms: i64,
    ollama_model: &str,
    routing: &RoutingConfig,
    today_events: &[routines::CalendarEventSummary],
    gmail_connected: bool,
    recipient_email: Option<&str>,
    gate: RunGate,
    scope: Scope,
    transport: Option<&Transport>,
) -> rusqlite::Result<TickReport> {
    store.seed_builtin_routines()?;
    // The primary-device gate (docs/superpowers/specs/2026-10-08-primary-device-routines-design.md):
    // a device that is not the one chosen to run routines seeds them, so pulled runs have a routine to
    // attach to and a later promotion works, but runs nothing -- not even a due or write-capable one.
    if gate == RunGate::Off {
        return Ok(TickReport::default());
    }
    // No routine starts while a meeting records (Meeting Prep is a separate entry point and is exempt).
    if memory::background_gate::recording_pauses_background_work() {
        return Ok(TickReport::default());
    }
    let all_routines = store.list_routines()?;

    let now_local: chrono::DateTime<chrono::Local> = chrono::Local
        .timestamp_millis_opt(now_unix_ms)
        .single()
        .unwrap_or_else(chrono::Local::now);

    let mut completed_runs: Vec<memory::RoutineRun> = Vec::new();
    let mut skipped: Vec<Skip> = Vec::new();

    // A routine with an outstanding pending_approval row never gets a second WRITE
    // ACTION draft stacked on top of it -- without this, a draft that's failing to
    // approve (silently, or because the user just hasn't gotten to it) piled up a
    // near-identical new one every day it stayed unresolved. Checked per-template below
    // (not as a blanket skip of the whole routine): Focus Time's pending draft IS its
    // entire output, so the routine itself shouldn't re-run while unresolved -- but EOD
    // Recap's pending row is only the auxiliary EMAIL delivery; the recap itself is
    // unconditional, delivered every due day regardless of whether yesterday's email
    // draft was ever acted on.
    let routines_with_pending_approval: HashSet<i64> = store
        .pending_routine_runs()
        .map(|runs| runs.into_iter().map(|r| r.routine_id).collect())
        .unwrap_or_default();

    let only = match scope {
        Scope::Only(id) => Some(id),
        _ => None,
    };
    for routine in all_routines.iter().filter(|r| match only {
        Some(id) => r.id == id,
        None => r.enabled,
    }) {
        let last_run = match store.most_recent_routine_run(routine.id) {
            Ok(last_run) => last_run,
            Err(e) => {
                skipped.push(Skip { routine_id: routine.id, reason: SkipReason::LastRunUnreadable { detail: one_line(&e) } });
                continue;
            }
        };
        let has_run_before = last_run.is_some();
        let failover = gate == RunGate::Failover;
        let mut last_run_counts = true;
        // On the runner, a ready-by time moves the start earlier than the schedule.
        let mut early_start: Option<i64> = None;
        match scope {
            Scope::Every | Scope::Only(_) => {}
            Scope::Cloud(policy, RunnerRole::Runner) => {
                if !policy.flags(&routine.template) {
                    continue;
                }
                early_start = policy.ready_by_for(&routine.template).and_then(|hhmm| {
                    routines::ready_by_start_ms(hhmm, now_local, READY_BY_P95_MS, READY_BY_MARGIN_MS)
                });
            }
            Scope::Cloud(policy, RunnerRole::Device) => {
                if policy.flags(&routine.template) {
                    let left_today = last_run.as_ref().is_some_and(|run| {
                        is_left_for_computer(run)
                            && chrono::Local.timestamp_millis_opt(run.ran_at_unix_ms).single().map(|dt| dt.date_naive())
                                == Some(now_local.date_naive())
                    });
                    if left_today {
                        // The runner handed it back today: not today's run here, and no wait.
                        last_run_counts = false;
                    } else {
                        // Fresh or stale, the runner has until the grace has passed, counted from the
                        // ready-by time when one is set; after it, a routine with no run today (the runner
                        // made nothing) runs here. A ready-by whose grace would end after
                        // DEVICE_STAND_IN_CAP_HHMM is capped there, so a late ready-by still gets a stand-in
                        // the same day, but never before the ready-by itself.
                        let ready_by = policy
                            .ready_by_for(&routine.template)
                            .and_then(|hhmm| routines::scheduled_start_unix_ms(hhmm, now_local));
                        let stand_in = match ready_by {
                            Some(ready) => {
                                let after_grace = ready + routines::FAILOVER_GRACE_MS;
                                let capped = routines::scheduled_start_unix_ms(DEVICE_STAND_IN_CAP_HHMM, now_local)
                                    .map_or(after_grace, |cap| after_grace.min(cap));
                                Some(ready.max(capped))
                            }
                            None => routines::scheduled_start_unix_ms(&routine.schedule_hhmm, now_local)
                                .map(|start| start + routines::FAILOVER_GRACE_MS),
                        };
                        let grace_passed = stand_in.is_some_and(|at| now_unix_ms >= at);
                        if !grace_passed {
                            continue;
                        }
                    }
                }
            }
        }
        let last_run_local_date = last_run.filter(|_| last_run_counts).and_then(|run| {
            chrono::Local
                .timestamp_millis_opt(run.ran_at_unix_ms)
                .single()
                .map(|dt| dt.date_naive())
        });
        let due = match early_start {
            // The schedule's time of day is replaced by the early start; the on/off, once-a-day and
            // weekday checks are `is_due`'s.
            Some(start) => {
                let from_midnight = memory::Routine { schedule_hhmm: "00:00".to_string(), ..routine.clone() };
                now_unix_ms >= start && routines::is_due(&from_midnight, now_local, last_run_local_date)
            }
            // Run now: due by definition.
            None if only.is_some() => true,
            None => routines::is_due(routine, now_local, last_run_local_date),
        };
        // Not due today: an EOD Recap whose time came and went yesterday while the Mac was asleep or the
        // app was closed is made up now, once, for that day (`routines::eod_catch_up_day`).
        let mut catch_up_day: Option<chrono::NaiveDate> = None;
        if !due && gate == RunGate::Full && catch_up_runs_here(scope, routine) {
            catch_up_day = routines::eod_catch_up_day(routine, now_local, has_run_before, |day| {
                // Settled: already recapped (here or on another device), or nothing happened that day to
                // recap (a machine that was off all day sends no "no activity" mail). A day whose bounds or
                // runs cannot be read counts as settled: better a missed catch-up than a repeat.
                routines::local_day_bounds_ms(day, &chrono::Local).is_none_or(|(start, end)| {
                    store.routine_run_exists_between(routine.id, start, end).unwrap_or(true) || !had_activity(store, start, end)
                })
            });
        }
        if !due && catch_up_day.is_none() {
            continue;
        }
        if failover && !routines::failover_eligible(routine, now_unix_ms, now_local) {
            continue;
        }

        match routine.template {
            memory::RoutineTemplate::DailyBrief => {
                let yesterday_end = local_midnight_ms(now_local, now_unix_ms);
                let yesterday_start = yesterday_end - 24 * 60 * 60 * 1000;

                let chain = match model_chain(store, routine, ollama_model, routing, now_unix_ms, transport) {
                    Ok(chain) => chain,
                    Err(reason) => {
                        skipped.push(Skip { routine_id: routine.id, reason });
                        continue;
                    }
                };
                // A chain that can reach a hosted model gets no excluded client's material.
                let filter = crate::exclusion::filter_for_chain(store, &chain);
                // Today's events are stored in the run: an excluded client's are left out.
                let events = crate::exclusion::events_without_excluded(store, today_events, &filter);
                let tried = try_digest_chain(store, routine.id, yesterday_start, only.is_some(), &chain, |entry, client| {
                    routines::run_daily_brief_with(
                        store,
                        client,
                        &filter,
                        yesterday_start,
                        yesterday_end,
                        &events,
                        now_unix_ms,
                        &llm::profile::compose_instructions(&routing.daily_digest_instructions, &routing.profile, &routing.output_language),
                        &routing.output_language,
                        llm::limited_use::link_may_receive_google_data(entry, routing.google_data_policy()),
                        llm::recap_context::recap_budget_tokens(entry.provider),
                    )
                });
                let (outcome, entry) = match tried {
                    Ok(done) => done,
                    Err(failures) => {
                        note_refusal(store, scope, routine.id, now_unix_ms, &routing.output_language, &failures);
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NoModelAnswered { failures } });
                        continue;
                    }
                };
                crate::util::log_link_usage(store, entry, "routine", outcome.token_usage);
                let input_refs = outcome.input_refs;
                let mut new_run = outcome.new_run;
                new_run.routine_id = routine.id;
                let run_id = match store.insert_routine_run(&new_run) {
                    Ok(id) => id,
                    Err(e) => {
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NotSaved { detail: one_line(&e) } });
                        continue;
                    }
                };
                // Fix round 1, B3: clean only when built from filtered material.
                let _ = store.set_routine_run_provenance(run_id, &crate::exclusion::provenance_for(store, &filter, input_refs));
                completed_runs.push(memory::RoutineRun {
                    id: run_id,
                    routine_id: new_run.routine_id,
                    ran_at_unix_ms: new_run.ran_at_unix_ms,
                    status: new_run.status,
                    output_summary: new_run.output_summary,
                    output_json: new_run.output_json,
                });
            }
            memory::RoutineTemplate::FocusTime => {
                // The pending draft IS this routine's entire output -- skip re-drafting
                // while a prior one is still unresolved.
                if routines_with_pending_approval.contains(&routine.id) {
                    continue;
                }
                // Anchored to the routine's own scheduled wall-clock time today, NOT to
                // when this tick fired. A tick can land up to 60s late, and the draft
                // then sits in Pending Approvals until the user acts -- possibly hours.
                // The schedule is what the user actually asked for, so that's what the
                // drafted block describes. Falls back to the tick time only for a
                // schedule string `scheduled_start_unix_ms` can't resolve (malformed, or
                // inside a DST spring-forward gap).
                let block_start =
                    routines::scheduled_start_unix_ms(&routine.schedule_hhmm, now_local)
                        .unwrap_or(now_unix_ms);
                let block_end = block_start + 60 * 60 * 1000; // 1-hour block, deterministic
                let mut new_run =
                    routines::build_focus_time_draft(block_start, block_end, now_unix_ms);
                new_run.routine_id = routine.id;
                let run_id = match store.insert_pending_routine_run(&new_run) {
                    Ok(id) => id,
                    Err(e) => {
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NotSaved { detail: one_line(&e) } });
                        continue;
                    }
                };
                completed_runs.push(memory::RoutineRun {
                    id: run_id,
                    routine_id: routine.id,
                    ran_at_unix_ms: now_unix_ms,
                    status: memory::RunStatus::PendingApproval,
                    output_summary: new_run.output_summary,
                    output_json: "{}".to_string(),
                });
            }
            memory::RoutineTemplate::EodRecap => {
                // A catch-up covers its whole day and is dated at that day's scheduled time, so the day
                // counts as done and today's own recap still runs at today's time.
                let (today_start, today_end, ran_at) = match catch_up_day {
                    Some(day) => {
                        let Some((start, end)) = routines::local_day_bounds_ms(day, &chrono::Local) else {
                            continue;
                        };
                        let at = routines::scheduled_start_on_day_ms(day, &routine.schedule_hhmm, &chrono::Local).unwrap_or(end - 1);
                        (start, end, at.min(now_unix_ms))
                    }
                    None => (local_midnight_ms(now_local, now_unix_ms), now_unix_ms, now_unix_ms),
                };

                let chain = match model_chain(store, routine, ollama_model, routing, now_unix_ms, transport) {
                    Ok(chain) => chain,
                    Err(reason) => {
                        skipped.push(Skip { routine_id: routine.id, reason });
                        continue;
                    }
                };
                // A chain that can reach a hosted model gets no excluded client's material.
                let filter = crate::exclusion::filter_for_chain(store, &chain);
                let tried = try_digest_chain(store, routine.id, today_start, only.is_some(), &chain, |entry, client| {
                    routines::run_eod_recap_with(
                        store,
                        client,
                        &filter,
                        today_start,
                        today_end,
                        ran_at,
                        gmail_connected,
                        recipient_email,
                        &llm::profile::compose_instructions(&routing.daily_digest_instructions, &routing.profile, &routing.output_language),
                        &routing.output_language,
                        llm::limited_use::link_may_receive_google_data(entry, routing.google_data_policy()),
                        llm::recap_context::recap_budget_tokens(entry.provider),
                    )
                });
                let (outcome, entry) = match tried {
                    Ok(done) => done,
                    Err(failures) => {
                        note_refusal(store, scope, routine.id, now_unix_ms, &routing.output_language, &failures);
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NoModelAnswered { failures } });
                        continue;
                    }
                };
                crate::util::log_link_usage(store, entry, "routine", outcome.token_usage);
                let input_refs = outcome.input_refs;
                let mut new_run = outcome.new_run;
                new_run.routine_id = routine.id;
                let run_id = match store.insert_routine_run(&new_run) {
                    Ok(id) => id,
                    Err(e) => {
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NotSaved { detail: one_line(&e) } });
                        continue;
                    }
                };
                // Fix round 1, B3: clean only when built from filtered material.
                let _ = store.set_routine_run_provenance(run_id, &crate::exclusion::provenance_for(store, &filter, input_refs));
                completed_runs.push(memory::RoutineRun {
                    id: run_id,
                    routine_id: routine.id,
                    ran_at_unix_ms: new_run.ran_at_unix_ms,
                    status: new_run.status,
                    output_summary: new_run.output_summary,
                    output_json: new_run.output_json,
                });

                // Only the email delivery is skipped while a prior draft is still
                // unresolved -- the recap itself (inserted unconditionally above) is
                // never gated on it.
                if let Some(mut email_draft) = outcome.email_draft {
                    if routines_with_pending_approval.contains(&routine.id) {
                        continue;
                    }
                    email_draft.routine_id = routine.id;
                    if let Ok(email_run_id) = store.insert_pending_routine_run(&email_draft) {
                        completed_runs.push(memory::RoutineRun {
                            id: email_run_id,
                            routine_id: routine.id,
                            ran_at_unix_ms: email_draft.ran_at_unix_ms,
                            status: memory::RunStatus::PendingApproval,
                            output_summary: email_draft.output_summary,
                            output_json: "{}".to_string(),
                        });
                    }
                }
            }
            memory::RoutineTemplate::WeeklyDigest => {
                // `routines::is_due` only lets this arm run on WEEKLY_DIGEST_WEEKDAY, so
                // "today" here IS that fixed weekday -- the window is the 7 full days
                // ending at today's local midnight, mirroring DailyBrief's own
                // midnight-anchored "yesterday" window.
                let week_end = local_midnight_ms(now_local, now_unix_ms);
                let week_start = week_end - 7 * 24 * 60 * 60 * 1000;

                let chain = match model_chain(store, routine, ollama_model, routing, now_unix_ms, transport) {
                    Ok(chain) => chain,
                    Err(reason) => {
                        skipped.push(Skip { routine_id: routine.id, reason });
                        continue;
                    }
                };
                // A chain that can reach a hosted model gets no excluded client's material.
                let filter = crate::exclusion::filter_for_chain(store, &chain);
                let tried = try_digest_chain(store, routine.id, week_start, only.is_some(), &chain, |entry, client| {
                    routines::run_weekly_digest_with(
                        store,
                        client,
                        &filter,
                        week_start,
                        week_end,
                        now_unix_ms,
                        gmail_connected,
                        recipient_email,
                        &llm::profile::compose_instructions(&routing.weekly_digest_instructions, &routing.profile, &routing.output_language),
                        llm::limited_use::link_may_receive_google_data(entry, routing.google_data_policy()),
                        llm::recap_context::recap_budget_tokens(entry.provider),
                    )
                });
                let (outcome, entry) = match tried {
                    Ok(done) => done,
                    Err(failures) => {
                        note_refusal(store, scope, routine.id, now_unix_ms, &routing.output_language, &failures);
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NoModelAnswered { failures } });
                        continue;
                    }
                };
                crate::util::log_link_usage(store, entry, "routine", outcome.token_usage);
                let input_refs = outcome.input_refs;
                let mut new_run = outcome.new_run;
                new_run.routine_id = routine.id;
                let run_id = match store.insert_routine_run(&new_run) {
                    Ok(id) => id,
                    Err(e) => {
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NotSaved { detail: one_line(&e) } });
                        continue;
                    }
                };
                // Fix round 1, B3: clean only when built from filtered material.
                let _ = store.set_routine_run_provenance(run_id, &crate::exclusion::provenance_for(store, &filter, input_refs));
                completed_runs.push(memory::RoutineRun {
                    id: run_id,
                    routine_id: routine.id,
                    ran_at_unix_ms: new_run.ran_at_unix_ms,
                    status: new_run.status,
                    output_summary: new_run.output_summary,
                    output_json: new_run.output_json,
                });

                if let Some(mut email_draft) = outcome.email_draft {
                    if routines_with_pending_approval.contains(&routine.id) {
                        continue;
                    }
                    email_draft.routine_id = routine.id;
                    if let Ok(email_run_id) = store.insert_pending_routine_run(&email_draft) {
                        completed_runs.push(memory::RoutineRun {
                            id: email_run_id,
                            routine_id: routine.id,
                            ran_at_unix_ms: email_draft.ran_at_unix_ms,
                            status: memory::RunStatus::PendingApproval,
                            output_summary: email_draft.output_summary,
                            output_json: "{}".to_string(),
                        });
                    }
                }
            }
            // Event-driven: `api::meeting_prep::run` prepares briefs shortly before each
            // calendar meeting. The daily schedule has nothing to do for it.
            // Event-driven too: `api::away_followup` files its drafts when Away Mode skips a meeting.
            memory::RoutineTemplate::MeetingPrep | memory::RoutineTemplate::AwayFollowUp => continue,
            memory::RoutineTemplate::Custom => {
                let Some(custom) = routine.custom.as_ref() else {
                    continue;
                };
                let draft_waits = routines_with_pending_approval.contains(&routine.id);
                let done = if custom.cadence == memory::custom_routine::CustomCadence::AfterMeeting {
                    // By the clock only for Run now: the latest summarized meeting of the last week.
                    // Scheduled after-meeting runs happen below, per meeting.
                    if only.is_none() {
                        continue;
                    }
                    let latest = store
                        .custom_after_meeting_due("", now_unix_ms - 7 * DAY_MS, now_unix_ms, usize::MAX)
                        .ok()
                        .and_then(|m| m.into_iter().last());
                    let Some(m) = latest else {
                        continue;
                    };
                    let window = (m.start_unix_ms, m.end_unix_ms.unwrap_or(now_unix_ms) + 1);
                    run_custom_once(store, routine, custom, window, Some(m.id), now_unix_ms, ollama_model, routing, transport, scope, draft_waits)
                } else {
                    let window = custom_window(store, routine, custom, now_unix_ms);
                    run_custom_once(store, routine, custom, window, None, now_unix_ms, ollama_model, routing, transport, scope, draft_waits)
                };
                match done {
                    Ok(done) => completed_runs.extend(done),
                    Err(reason) => skipped.push(Skip { routine_id: routine.id, reason }),
                }
            }
            memory::RoutineTemplate::ReplyPriorities => {
                // Deterministic: no spend cap, no provider chain, nothing to approve.
                let mut new_run = routines::run_reply_priorities(store, now_unix_ms, &routing.output_language);
                new_run.routine_id = routine.id;
                let run_id = match store.insert_routine_run(&new_run) {
                    Ok(id) => id,
                    Err(e) => {
                        skipped.push(Skip { routine_id: routine.id, reason: SkipReason::NotSaved { detail: one_line(&e) } });
                        continue;
                    }
                };
                // Built from every waiting thread, unfiltered: clean only while nothing is excluded.
                // No recorded inputs: never clean while a client is excluded.
                let _ = store.set_routine_run_provenance(run_id, memory::topics::exclusion::UNFILTERED_PROVENANCE);
                completed_runs.push(memory::RoutineRun {
                    id: run_id,
                    routine_id: routine.id,
                    ran_at_unix_ms: new_run.ran_at_unix_ms,
                    status: new_run.status,
                    output_summary: new_run.output_summary,
                    output_json: new_run.output_json,
                });
            }
        }
    }

    // After-meeting custom routines: once per call whose summary is stored, on the device that runs
    // everything (never on failover, never on the runner, never from Run now's scope).
    if gate == RunGate::Full && matches!(scope, Scope::Every | Scope::Cloud(_, RunnerRole::Device)) {
        let pending: HashSet<i64> = store
            .pending_routine_runs()
            .map(|runs| runs.into_iter().map(|r| r.routine_id).collect())
            .unwrap_or_default();
        for routine in all_routines.iter().filter(|r| r.enabled && r.template == memory::RoutineTemplate::Custom) {
            let Some(custom) = routine.custom.as_ref() else {
                continue;
            };
            if custom.cadence != memory::custom_routine::CustomCadence::AfterMeeting {
                continue;
            }
            let not_before = routine.created_at_unix_ms.max(now_unix_ms - AFTER_MEETING_LOOKBACK_MS);
            let Ok(due) = store.custom_after_meeting_due(&custom.uid, not_before, now_unix_ms, AFTER_MEETING_PER_TICK) else {
                continue;
            };
            for m in due {
                let window = (m.start_unix_ms, m.end_unix_ms.unwrap_or(now_unix_ms) + 1);
                let draft_waits = pending.contains(&routine.id);
                let done = match run_custom_once(store, routine, custom, window, Some(m.id), now_unix_ms, ollama_model, routing, transport, scope, draft_waits) {
                    Ok(done) => done,
                    Err(reason) => {
                        // Skipped (cap, budget, provider, not saved): due again next tick.
                        skipped.push(Skip { routine_id: routine.id, reason });
                        break;
                    }
                };
                let _ = store.mark_custom_meeting_run(&custom.uid, &[m.id], now_unix_ms);
                completed_runs.extend(done);
            }
        }
    }

    Ok(TickReport { runs: completed_runs, skipped })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn local_millis_at(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> i64 {
        chrono::Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .unwrap()
            .timestamp_millis()
    }

    fn run_tick(store: &memory::Store, ms: i64, gate: RunGate) -> Vec<memory::RoutineRun> {
        tick(store, ms, "gemma4:12b", &RoutingConfig::default(), &[], false, None, gate).unwrap()
    }

    #[test]
    fn failover_runs_the_daily_brief_only_after_the_grace_period() {
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_tick(&store, local_millis_at(2026, 8, 3, 10, 0), RunGate::Failover).is_empty());
        assert!(run_tick(&store, local_millis_at(2026, 8, 3, 11, 29), RunGate::Failover).is_empty());
        let ran = run_tick(&store, local_millis_at(2026, 8, 3, 11, 30), RunGate::Failover);
        assert_eq!(ran.len(), 1);
        assert!(ran[0].output_summary.contains("No activity captured today"));
    }

    #[test]
    fn failover_never_runs_a_write_capable_routine() {
        let store = memory::Store::open_in_memory().unwrap();
        run_tick(&store, 0, RunGate::Full); // seed
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, true).unwrap();
        }
        let ran = run_tick(&store, local_millis_at(2026, 8, 3, 23, 0), RunGate::Failover);
        let routines = store.list_routines().unwrap();
        assert!(!ran.is_empty(), "the read-only routines still stand in");
        for run in ran {
            let t = routines.iter().find(|r| r.id == run.routine_id).unwrap().template.clone();
            assert!(
                matches!(t, memory::RoutineTemplate::DailyBrief | memory::RoutineTemplate::ReplyPriorities),
                "{t:?} must not fail over"
            );
        }
        assert!(store.pending_routine_runs().unwrap().is_empty(), "no draft is parked on a stand-in device");
    }

    #[test]
    fn a_run_dated_today_from_the_primary_suppresses_failover() {
        let store = memory::Store::open_in_memory().unwrap();
        // The primary's run arrives by sync and counts as a run today; a local Full run is the same row shape.
        assert_eq!(run_tick(&store, local_millis_at(2026, 8, 3, 9, 0), RunGate::Full).len(), 1);
        assert!(run_tick(&store, local_millis_at(2026, 8, 3, 12, 0), RunGate::Failover).is_empty());
    }

    #[test]
    fn a_failover_run_syncs_as_exactly_one_outbox_row() {
        let store = memory::Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-secondary");
        let before = store.list_outbox_operations().unwrap().len();
        assert_eq!(run_tick(&store, local_millis_at(2026, 8, 3, 12, 0), RunGate::Failover).len(), 1);
        assert_eq!(store.list_outbox_operations().unwrap().len(), before + 1);
    }

    #[test]
    fn full_and_off_still_behave_like_true_and_false() {
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_tick(&store, local_millis_at(2026, 8, 3, 9, 0), RunGate::Off).is_empty());
        assert_eq!(store.list_routines().unwrap().len(), 6, "Off still seeds");
        assert_eq!(run_tick(&store, local_millis_at(2026, 8, 3, 9, 0), RunGate::Full).len(), 1);
        assert_eq!(RunGate::from(true), RunGate::Full);
        assert_eq!(RunGate::from(false), RunGate::Off);
        assert_eq!(RunGate::from_byte(2), RunGate::Failover);
        assert_eq!(RunGate::from_byte(7), RunGate::Off);
    }

    /// Mirrors `core/ffi`'s `routines_tick_seeds_the_daily_brief_then_runs_it_once_due_
    /// then_not_again_same_day` at the typed layer (an empty store means the daily brief
    /// short-circuits to its "No activity" placeholder without a provider call).
    #[test]
    fn tick_seeds_then_runs_daily_brief_once_when_due_and_not_again_same_day() {
        let store = memory::Store::open_in_memory().unwrap();
        let routing = RoutingConfig::default();

        let early = tick(
            &store,
            local_millis_at(2026, 8, 3, 7, 0),
            "gemma4:12b",
            &routing,
            &[],
            false,
            None, true,
        )
        .unwrap();
        assert!(early.is_empty());
        assert_eq!(store.list_routines().unwrap().len(), 6);

        let due = tick(
            &store,
            local_millis_at(2026, 8, 3, 9, 0),
            "gemma4:12b",
            &routing,
            &[],
            false,
            None, true,
        )
        .unwrap();
        assert_eq!(due.len(), 1);
        assert!(due[0].output_summary.contains("No activity captured today"));

        let later = tick(
            &store,
            local_millis_at(2026, 8, 3, 20, 0),
            "gemma4:12b",
            &routing,
            &[],
            false,
            None, true,
        )
        .unwrap();
        assert!(later.is_empty());
    }

    /// Mirrors `tick_seeds_missing_templates_into_a_database_that_already_has_daily_brief`.
    #[test]
    fn tick_seeds_only_missing_templates_and_never_enables_write_capable_ones() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_routine(&memory::NewRoutine {
                name: "Daily Brief".to_string(),
                template: memory::RoutineTemplate::DailyBrief,
                schedule_hhmm: "07:15".to_string(),
                enabled: true,
            })
            .unwrap();
        tick(
            &store,
            0,
            "gemma4:12b",
            &RoutingConfig::default(),
            &[],
            false,
            None, true,
        )
        .unwrap();
        tick(
            &store,
            0,
            "gemma4:12b",
            &RoutingConfig::default(),
            &[],
            false,
            None, true,
        )
        .unwrap();

        let routines = store.list_routines().unwrap();
        assert_eq!(routines.len(), 6);
        let daily: Vec<_> = routines
            .iter()
            .filter(|r| r.template == memory::RoutineTemplate::DailyBrief)
            .collect();
        assert_eq!(daily.len(), 1);
        assert_eq!(daily[0].schedule_hhmm, "07:15");
        for r in routines
            .iter()
            .filter(|r| r.template != memory::RoutineTemplate::DailyBrief)
        {
            assert!(!r.enabled, "{} must seed disabled", r.name);
            assert!(!r.auto_approve_write_actions);
        }
    }

    #[test]
    fn tick_seeds_meeting_prep_disabled_and_never_runs_it_itself() {
        let store = memory::Store::open_in_memory().unwrap();
        let routing = RoutingConfig::default();
        tick(&store, local_millis_at(2026, 8, 3, 7, 0), "gemma4:12b", &routing, &[], false, None, true).unwrap();

        let routine = store
            .list_routines()
            .unwrap()
            .into_iter()
            .find(|r| r.template == memory::RoutineTemplate::MeetingPrep)
            .expect("seeded");
        assert!(!routine.enabled, "never silently on");

        store.set_routine_enabled(routine.id, true).unwrap();
        let runs = tick(&store, local_millis_at(2026, 8, 3, 8, 30), "gemma4:12b", &routing, &[], false, None, true).unwrap();
        assert!(runs.iter().all(|r| r.routine_id != routine.id), "event-driven: the daily tick never runs it");
        assert!(store.most_recent_routine_run(routine.id).unwrap().is_none());
    }

    #[test]
    fn tick_skips_away_followup() {
        let store = memory::Store::open_in_memory().unwrap();
        let routing = RoutingConfig::default();
        tick(&store, local_millis_at(2026, 8, 3, 7, 0), "gemma4:12b", &routing, &[], false, None, true).unwrap();
        let routine_id = store.ensure_away_routine().unwrap();
        let routine = store.list_routines().unwrap().into_iter().find(|r| r.id == routine_id).unwrap();
        store.set_routine_enabled(routine.id, true).unwrap();
        let runs = tick(&store, local_millis_at(2026, 8, 3, 8, 30), "gemma4:12b", &routing, &[], false, None, true).unwrap();
        assert!(runs.iter().all(|r| r.routine_id != routine.id));
        assert!(store.most_recent_routine_run(routine.id).unwrap().is_none());
    }

    #[test]
    fn a_device_that_may_not_run_routines_seeds_them_but_runs_nothing() {
        let store = memory::Store::open_in_memory().unwrap();
        let routing = RoutingConfig::default();
        tick(&store, local_millis_at(2026, 8, 3, 7, 0), "gemma4:12b", &routing, &[], false, None, false).unwrap();
        let routines = store.list_routines().unwrap();
        assert_eq!(routines.len(), 6, "the routines are still seeded so a later promotion works");
        for template in [memory::RoutineTemplate::ReplyPriorities, memory::RoutineTemplate::FocusTime] {
            let id = routines.iter().find(|r| r.template == template).unwrap().id;
            store.set_routine_enabled(id, true).unwrap();
        }
        let due = local_millis_at(2026, 8, 3, 9, 30);
        let ran = tick(&store, due, "gemma4:12b", &routing, &[], false, None, false).unwrap();
        assert!(ran.is_empty(), "nothing runs when this device may not");
        assert!(store.pending_routine_runs().unwrap().is_empty(), "no draft was parked");
        assert!(store.recent_routine_runs_across_all(10).unwrap().is_empty());

        // The same state on a device that may run does run them.
        let ran = tick(&store, due, "gemma4:12b", &routing, &[], false, None, true).unwrap();
        assert!(ran.iter().any(|r| r.status == memory::RunStatus::PendingApproval), "Focus Time parks its draft");
        assert!(ran.iter().any(|r| r.output_summary.contains("Nothing to rank yet")), "Reply Priorities ran");
    }

    #[test]
    fn tick_seeds_reply_priorities_disabled_and_runs_it_when_enabled() {
        let store = memory::Store::open_in_memory().unwrap();
        let routing = RoutingConfig::default();
        tick(&store, local_millis_at(2026, 8, 3, 7, 0), "gemma4:12b", &routing, &[], false, None, true).unwrap();

        let routine = store.list_routines().unwrap().into_iter()
            .find(|r| r.template == memory::RoutineTemplate::ReplyPriorities)
            .expect("seeded");
        assert!(!routine.enabled, "never silently on");
        assert_eq!(routine.schedule_hhmm, "08:00");

        store.set_routine_enabled(routine.id, true).unwrap();
        let runs = tick(&store, local_millis_at(2026, 8, 3, 8, 30), "gemma4:12b", &routing, &[], false, None, true).unwrap();
        let run = runs.iter().find(|r| r.routine_id == routine.id).expect("ran once due");
        assert!(run.output_summary.contains("Nothing to rank yet"));

        let again = tick(&store, local_millis_at(2026, 8, 3, 9, 30), "gemma4:12b", &routing, &[], false, None, true).unwrap();
        assert!(again.iter().all(|r| r.routine_id != routine.id), "not again the same day");
    }

    fn policy(templates: &[&str], runner_fresh: bool) -> CloudPolicy {
        CloudPolicy { cloud_templates: templates.iter().map(|t| t.to_string()).collect(), runner_fresh, ..CloudPolicy::default() }
    }

    fn with_ready_by(mut policy: CloudPolicy, template: &str, hhmm: &str) -> CloudPolicy {
        policy.ready_by.insert(template.to_string(), hhmm.to_string());
        policy
    }

    #[test]
    fn the_runner_starts_a_flagged_routine_early_enough_to_be_ready_by_the_ready_by_time() {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        // The brief is scheduled at 08:30 but must be ready by 07:00.
        let cloud = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "07:00");
        let ready = local_millis_at(2026, 8, 3, 7, 0);
        let start = ready - READY_BY_P95_MS - READY_BY_MARGIN_MS;
        assert!(run_cloud(&store, start - 60_000, RunGate::Full, &cloud, RunnerRole::Runner).is_empty(), "not before its start");
        let ran = run_cloud(&store, start, RunGate::Full, &cloud, RunnerRole::Runner);
        assert_eq!(ran.len(), 1, "runs at ready-by minus p95 and margin, before its 08:30 schedule");
        assert_eq!(template_of(&store, &ran[0]), memory::RoutineTemplate::DailyBrief);
        // The once-a-day check holds: not again at its schedule, nor later that day.
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 8, 30), RunGate::Full, &cloud, RunnerRole::Runner).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 0), RunGate::Full, &cloud, RunnerRole::Runner).is_empty());
        // A malformed ready-by falls back to the schedule.
        let store = memory::Store::open_in_memory().unwrap();
        let bad = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "7am");
        assert!(run_cloud(&store, start, RunGate::Full, &bad, RunnerRole::Runner).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 8, 30), RunGate::Full, &bad, RunnerRole::Runner).len(), 1);
    }

    #[test]
    fn without_ready_by_the_runner_uses_the_schedule() {
        let store = memory::Store::open_in_memory().unwrap();
        // A ready-by for another template does not move the brief.
        let cloud = with_ready_by(policy(&["daily_brief"], true), "eod_recap", "07:00");
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 8, 29), RunGate::Full, &cloud, RunnerRole::Runner).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 8, 30), RunGate::Full, &cloud, RunnerRole::Runner).len(), 1);
    }

    #[test]
    fn a_late_ready_by_still_lets_the_device_stand_in_at_23_30_when_nothing_synced() {
        // Ready by 21:30: ready-by plus the grace is 00:30 tomorrow, so the device stands in at 23:30 today.
        let cloud = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "21:30");
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 29), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 30), RunGate::Full, &cloud, RunnerRole::Device).len(), 1);
        // A run synced in for today: the device does not stand in.
        let synced = memory::Store::open_in_memory().unwrap();
        assert_eq!(run_cloud(&synced, local_millis_at(2026, 8, 3, 21, 0), RunGate::Full, &policy(&["daily_brief"], true), RunnerRole::Runner).len(), 1);
        assert!(run_cloud(&synced, local_millis_at(2026, 8, 3, 23, 45), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
    }

    #[test]
    fn a_ready_by_whose_grace_ends_before_23_30_stands_in_at_ready_by_plus_grace() {
        let cloud = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "20:00");
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 22, 59), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 0), RunGate::Full, &cloud, RunnerRole::Device).len(), 1);
    }

    #[test]
    fn the_cap_never_fires_before_ready_by_itself() {
        // Ready by 23:45 (after the 23:30 cap): the device stands in at 23:45, never before.
        let cloud = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "23:45");
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 30), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 44), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 23, 45), RunGate::Full, &cloud, RunnerRole::Device).len(), 1);
    }

    #[test]
    fn the_device_grace_counts_from_ready_by() {
        // Brief at 08:30, ready by 10:00: the device waits until 13:00, not 11:30.
        let cloud = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "10:00");
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 11, 30), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 12, 59), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 13, 0), RunGate::Full, &cloud, RunnerRole::Device).len(), 1);
        // Ready by 07:00 (before the 08:30 schedule): the device may stand in from 10:00.
        let early = with_ready_by(policy(&["daily_brief"], true), "daily_brief", "07:00");
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 9, 59), RunGate::Full, &early, RunnerRole::Device).is_empty());
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 10, 0), RunGate::Full, &early, RunnerRole::Device).len(), 1);
    }

    fn run_cloud(store: &memory::Store, ms: i64, gate: RunGate, policy: &CloudPolicy, role: RunnerRole) -> Vec<memory::RoutineRun> {
        tick_cloud(store, ms, "gemma4:12b", &RoutingConfig::default(), &[], false, None, gate, policy, role).unwrap()
    }

    fn template_of(store: &memory::Store, run: &memory::RoutineRun) -> memory::RoutineTemplate {
        store.list_routines().unwrap().into_iter().find(|r| r.id == run.routine_id).unwrap().template
    }

    #[test]
    fn device_skips_a_cloud_routine_while_the_runner_is_fresh() {
        let store = memory::Store::open_in_memory().unwrap();
        let at = local_millis_at(2026, 8, 3, 9, 0);
        assert!(run_cloud(&store, at, RunGate::Full, &policy(&["daily_brief"], true), RunnerRole::Device).is_empty());
        assert!(store.recent_routine_runs_across_all(10).unwrap().is_empty());
        // Control: the same device runs it when it is not flagged for the cloud.
        assert_eq!(run_cloud(&store, at, RunGate::Full, &policy(&[], true), RunnerRole::Device).len(), 1);
    }

    #[test]
    fn device_runs_it_under_the_failover_rule_when_the_runner_is_stale() {
        let store = memory::Store::open_in_memory().unwrap();
        let stale = policy(&["daily_brief"], false);
        // 08:30 brief: not before the grace period has passed, even on the primary.
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 9, 0), RunGate::Full, &stale, RunnerRole::Device).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 11, 29), RunGate::Full, &stale, RunnerRole::Device).is_empty());
        let ran = run_cloud(&store, local_millis_at(2026, 8, 3, 11, 30), RunGate::Full, &stale, RunnerRole::Device);
        assert_eq!(ran.len(), 1);
        assert_eq!(template_of(&store, &ran[0]), memory::RoutineTemplate::DailyBrief);
        // Off still runs nothing.
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 12, 0), RunGate::Off, &stale, RunnerRole::Device).is_empty());
    }

    #[test]
    fn runner_runs_only_flagged_eligible_templates() {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, true).unwrap();
        }
        // Write routines and reply priorities are flagged too: the runner still never runs them.
        let flagged = policy(&["daily_brief", "reply_priorities", "focus_time", "away_follow_up"], true);
        let late = local_millis_at(2026, 8, 3, 23, 0);
        // The gate is the device's own setting; the runner treats it as Full.
        let ran = tick_cloud(&store, late, "gemma4:12b", &RoutingConfig::default(), &[], true, Some("me@example.com"), RunGate::Off, &flagged, RunnerRole::Runner)
            .unwrap();
        assert_eq!(ran.len(), 1, "{ran:?}");
        assert_eq!(template_of(&store, &ran[0]), memory::RoutineTemplate::DailyBrief);
        assert!(store.pending_routine_runs().unwrap().is_empty(), "no draft is parked on the runner");
        // An eligible template that is not flagged does not run there either.
        let store = memory::Store::open_in_memory().unwrap();
        assert!(run_cloud(&store, late, RunGate::Full, &policy(&["eod_recap"], true), RunnerRole::Runner).is_empty());
        assert!(store.recent_routine_runs_across_all(10).unwrap().is_empty());
    }

    /// A model transport that keeps every prompt it is sent.
    struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

    impl llm::LlmClient for Recorder {
        fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            self.0.lock().unwrap().push(prompt.to_string());
            Ok(llm::Completion { text: r#"{"summary": "A day.", "open_loops": []}"#.into(), token_usage: llm::TokenUsage::default() })
        }
    }

    /// A store with Acme excluded from hosted models and one meeting yesterday that does not name it.
    fn excluded_client_store() -> (tempfile::TempDir, memory::Store) {
        use memory::topics::client_controls::ClientControl;
        let dir = tempfile::tempdir().unwrap();
        let store = memory::Store::open(&dir.path().join("t.db"), dir.path()).unwrap();
        let acme = store.create_seed_topic("Acme", &[], None).unwrap();
        store.set_client_control(&acme.key, &ClientControl { exclude_hosted: true, keep_months: None }).unwrap();
        let start = local_millis_at(2026, 8, 2, 14, 0);
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: start,
                end_unix_ms: Some(start + 60_000),
                title: "Team call".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Calendar,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        assert!(store.set_meeting_calendar_source(id, memory::limited_use::CALENDAR_SOURCE_OTHER).unwrap());
        store
            .insert_transcript_segments(&[memory::NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "Speaker 1".into(), text: "The Globex review is next week.".into() }])
            .unwrap();
        store.update_meeting_summary(id, "Globex review next week.", &[], &[], &[], "anthropic", "m").unwrap();
        (dir, store)
    }

    #[test]
    fn an_excluded_client_request_is_refused_on_the_runner_chain_and_the_run_row_notes_it() {
        let (_dir, store) = excluded_client_store();
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        // The runner's chain: hosted only, behind the gate production uses.
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |s: &memory::Store| {
                vec![llm::guard_hosted(
                    llm::ChainLink { provider: llm::Provider::Anthropic, model: "claude-test".into(), client: Box::new(Recorder(recorder.clone())) },
                    crate::exclusion::current_gate(s),
                )]
            }))
        });
        // The routine's own request names the client.
        let routing = RoutingConfig { daily_digest_instructions: "Always lead with Acme.".into(), ..RoutingConfig::default() };
        let cloud = policy(&["daily_brief"], true);
        let at = local_millis_at(2026, 8, 3, 9, 0);
        let ran = tick_cloud(&store, at, "gemma4:12b", &routing, &[], false, None, RunGate::Full, &cloud, RunnerRole::Runner);
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        assert!(ran.unwrap().is_empty(), "nothing was produced");
        assert!(sent.lock().unwrap().is_empty(), "nothing was sent to the hosted model");
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        let row = store.most_recent_routine_run(brief.id).unwrap().expect("the run row says why");
        assert_eq!(row.status, memory::RunStatus::Failed);
        assert_eq!(row.output_summary, LEFT_FOR_YOUR_COMPUTER);
        assert!(is_left_for_computer(&row));
        let stored = format!("{} {}", row.output_summary, row.output_json).to_lowercase();
        assert!(!stored.contains("acme"), "the note never names the client: {stored}");
        // The runner does not try again the same day.
        assert!(tick_cloud(&store, at + 60_000, "gemma4:12b", &routing, &[], false, None, RunGate::Full, &cloud, RunnerRole::Runner).unwrap().is_empty());
        assert_eq!(store.recent_routine_runs(brief.id, 10).unwrap().len(), 1);
    }

    /// The cloud runner's seam: a substituted transport changes only the client a link talks
    /// through. The chain still comes from routing and every hosted link stays behind the gate.
    #[test]
    fn a_substituted_transport_stays_behind_the_exclusion_gate() {
        let (_dir, store) = excluded_client_store();
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen_by = seen.clone();
        let transport = move |provider: llm::Provider, model: &str| -> Box<dyn llm::LlmClient> {
            seen_by.lock().unwrap().push((provider, model.to_string()));
            Box::new(Recorder(recorder.clone()))
        };
        let routing = RoutingConfig {
            preferred_provider: "anthropic".into(),
            anthropic_key: Some("k".into()),
            use_local_model: false,
            daily_digest_instructions: "Always lead with Acme.".into(),
            ..RoutingConfig::default()
        };
        let cloud = policy(&["daily_brief"], true);
        let at = local_millis_at(2026, 8, 3, 9, 0);
        let ran = tick_cloud_with_transport(&store, at, "", &routing, &[], false, None, RunGate::Full, &cloud, RunnerRole::Runner, Some(&transport))
            .unwrap();
        assert!(ran.is_empty());
        assert!(sent.lock().unwrap().is_empty(), "the gate refused before the transport");
        assert_eq!(seen.lock().unwrap().iter().map(|(p, _)| *p).collect::<Vec<_>>(), vec![llm::Provider::Anthropic], "the chain is routing's");
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        assert!(is_left_for_computer(&store.most_recent_routine_run(brief.id).unwrap().unwrap()));

        // The same request without the client's name goes through the substituted transport.
        let (_dir, store) = excluded_client_store();
        let routing = RoutingConfig { daily_digest_instructions: String::new(), ..routing };
        let ran = tick_cloud_with_transport(&store, at, "", &routing, &[], false, None, RunGate::Full, &cloud, RunnerRole::Runner, Some(&transport))
            .unwrap();
        assert_eq!(ran.len(), 1);
        assert_eq!(sent.lock().unwrap().len(), 1);
    }

    #[test]
    fn the_computer_picks_up_a_routine_the_runner_left_for_it() {
        let (_dir, store) = excluded_client_store();
        store.seed_builtin_routines().unwrap();
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        let at = local_millis_at(2026, 8, 3, 9, 0);
        // The runner's row, as it arrives by sync.
        store
            .insert_routine_run(&memory::NewRoutineRun {
                routine_id: brief.id,
                ran_at_unix_ms: at,
                status: memory::RunStatus::Failed,
                output_summary: LEFT_FOR_YOUR_COMPUTER.into(),
                output_json: serde_json::json!({ LEFT_FOR_COMPUTER_FIELD: "excluded_client" }).to_string(),
            })
            .unwrap();
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        // The computer's chain: a model on this computer.
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |_: &memory::Store| {
                vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "gemma-test".into(), client: Box::new(Recorder(recorder.clone())) }]
            }))
        });
        let ran = run_cloud(&store, at + 5 * 60_000, RunGate::Full, &policy(&["daily_brief"], true), RunnerRole::Device);
        let again = run_cloud(&store, at + 10 * 60_000, RunGate::Full, &policy(&["daily_brief"], true), RunnerRole::Device);
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        assert_eq!(ran.len(), 1, "a fresh runner does not stop the computer from taking it back");
        assert_eq!(ran[0].status, memory::RunStatus::Success);
        assert_eq!(sent.lock().unwrap().len(), 1);
        assert!(again.is_empty(), "once a day");
    }

    /// Fix round 1, I1: only a row left today hands the routine back.
    #[test]
    fn an_earlier_days_left_row_does_not_override_a_fresh_runner() {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        store
            .insert_routine_run(&memory::NewRoutineRun {
                routine_id: brief.id,
                ran_at_unix_ms: local_millis_at(2026, 8, 3, 9, 0),
                status: memory::RunStatus::Failed,
                output_summary: LEFT_FOR_YOUR_COMPUTER.into(),
                output_json: serde_json::json!({ LEFT_FOR_COMPUTER_FIELD: "excluded_client" }).to_string(),
            })
            .unwrap();
        let fresh = policy(&["daily_brief"], true);
        assert!(run_cloud(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full, &fresh, RunnerRole::Device).is_empty());
        assert_eq!(store.recent_routine_runs(brief.id, 10).unwrap().len(), 1);
    }

    /// Fix round 1, I2: the runner made nothing (spend cap, no provider, provider down): the computer runs
    /// it once the grace has passed.
    #[test]
    fn device_runs_a_cloud_routine_after_the_grace_when_a_fresh_runner_produced_nothing() {
        let store = memory::Store::open_in_memory().unwrap();
        let ran = run_cloud(&store, local_millis_at(2026, 8, 3, 11, 30), RunGate::Full, &policy(&["daily_brief"], true), RunnerRole::Device);
        assert_eq!(ran.len(), 1);
        assert_eq!(template_of(&store, &ran[0]), memory::RoutineTemplate::DailyBrief);
    }

    #[test]
    fn device_still_skips_a_cloud_routine_before_the_grace_while_the_runner_is_fresh() {
        let store = memory::Store::open_in_memory().unwrap();
        let fresh = policy(&["daily_brief"], true);
        for (h, m) in [(8, 30), (9, 0), (11, 29)] {
            assert!(run_cloud(&store, local_millis_at(2026, 8, 3, h, m), RunGate::Full, &fresh, RunnerRole::Device).is_empty());
        }
        assert!(store.recent_routine_runs_across_all(10).unwrap().is_empty());
    }

    #[test]
    fn a_late_runner_run_after_the_device_already_ran_does_not_run_twice() {
        let store = memory::Store::open_in_memory().unwrap();
        let cloud = policy(&["daily_brief"], true);
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 3, 11, 30), RunGate::Full, &cloud, RunnerRole::Device).len(), 1);
        // The runner comes back late the same day: the device's run (synced) counts as today's.
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 12, 0), RunGate::Full, &cloud, RunnerRole::Runner).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 3, 13, 0), RunGate::Full, &cloud, RunnerRole::Device).is_empty());
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        assert_eq!(store.recent_routine_runs(brief.id, 10).unwrap().len(), 1);
    }

    #[test]
    fn stale_runner_cloud_flagged_eod_recap_runs_on_the_device_after_the_grace() {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, r.template == memory::RoutineTemplate::EodRecap).unwrap();
        }
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |_: &memory::Store| {
                vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "gemma-test".into(), client: Box::new(Recorder(recorder.clone())) }]
            }))
        });
        let stale = policy(&["eod_recap"], false);
        // 17:30 recap: the grace ends at 20:30.
        let before = run_cloud(&store, local_millis_at(2026, 8, 3, 20, 29), RunGate::Full, &stale, RunnerRole::Device);
        let after = run_cloud(&store, local_millis_at(2026, 8, 3, 20, 30), RunGate::Full, &stale, RunnerRole::Device);
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        assert!(before.is_empty());
        assert_eq!(after.len(), 1, "{after:?}");
        assert_eq!(template_of(&store, &after[0]), memory::RoutineTemplate::EodRecap);
    }

    // ---- a missed EOD recap is made up the next morning --------------------------------------

    /// Only the EOD Recap enabled, a recording model, one capture on Aug 3 at 10:00 and, when
    /// `last_recap_day` is set, an earlier recap on that day of August.
    fn catch_up_store(last_recap_day: Option<u32>) -> (memory::Store, i64, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, r.template == memory::RoutineTemplate::EodRecap).unwrap();
        }
        let eod = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::EodRecap).unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "d".into(),
                ts_unix_ms: local_millis_at(2026, 8, 3, 10, 0),
                app_bundle_id: "com.apple.Xcode".into(),
                window_title: "Router.swift".into(),
                url: None,
                text: "Monday morning work on the router".into(),
                hash: 1,
                source: "ax".into(),
            })
            .unwrap();
        if let Some(d) = last_recap_day {
            store
                .insert_routine_run(&memory::NewRoutineRun {
                    routine_id: eod.id,
                    ran_at_unix_ms: local_millis_at(2026, 8, d, 17, 30),
                    status: memory::RunStatus::Success,
                    output_summary: "An earlier recap.".into(),
                    output_json: "{}".into(),
                })
                .unwrap();
        }
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |_: &memory::Store| {
                vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "gemma-test".into(), client: Box::new(Recorder(recorder.clone())) }]
            }))
        });
        (store, eod.id, sent)
    }

    fn done() {
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
    }

    #[test]
    fn a_recap_missed_while_the_mac_slept_is_made_up_next_morning_once_and_todays_still_runs() {
        let (store, eod, sent) = catch_up_store(Some(2));
        // Monday's 17:30 passed with the app closed. Tuesday 09:00: the app starts.
        let made = run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full);
        assert_eq!(made.len(), 1, "{made:?}");
        assert_eq!(made[0].ran_at_unix_ms, local_millis_at(2026, 8, 3, 17, 30), "dated at Monday's own time");
        {
            let prompts = sent.lock().unwrap();
            assert_eq!(prompts.len(), 1);
            assert!(prompts[0].contains("Monday, August 3, 2026"), "{}", prompts[0]);
            assert!(prompts[0].contains("Monday morning work on the router"));
        }
        // Not again, all morning.
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 1), RunGate::Full).is_empty());
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 12, 0), RunGate::Full).is_empty());
        // Tuesday's own recap still runs at Tuesday's time.
        let today = run_tick(&store, local_millis_at(2026, 8, 4, 17, 30), RunGate::Full);
        assert_eq!(today.len(), 1);
        assert_eq!(today[0].ran_at_unix_ms, local_millis_at(2026, 8, 4, 17, 30));
        assert_eq!(store.recent_routine_runs(eod, 10).unwrap().len(), 3);
        done();
    }

    #[test]
    fn a_day_that_was_recapped_is_not_made_up() {
        let (store, _, sent) = catch_up_store(Some(3));
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full).is_empty());
        assert!(sent.lock().unwrap().is_empty(), "no model call");
        done();
    }

    #[test]
    fn a_day_another_device_recapped_is_not_made_up() {
        let (store, _, sent) = catch_up_store(Some(2));
        // The desktop ran Monday's recap at 17:30 and it synced here.
        store
            .apply_synced_routine_run(
                "other-device",
                &memory::AppliedRoutineRun {
                    source_run_id: 41,
                    template: "eod_recap".into(),
                    ran_at_unix_ms: local_millis_at(2026, 8, 3, 17, 30),
                    status: memory::RunStatus::Success,
                    output_summary: "You shipped it.".into(),
                    output_json: "{}".into(),
                    routine_uid: None,
                },
            )
            .unwrap();
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full).is_empty());
        assert!(sent.lock().unwrap().is_empty());
        done();
    }

    #[test]
    fn only_the_most_recent_missed_day_is_made_up_never_an_older_one() {
        // The last recap was Saturday Aug 1; Sunday and Monday were missed. Tuesday morning: Monday only.
        let (store, eod, sent) = catch_up_store(Some(1));
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "d".into(),
                ts_unix_ms: local_millis_at(2026, 8, 2, 11, 0),
                app_bundle_id: "com.apple.Xcode".into(),
                window_title: "Sunday.swift".into(),
                url: None,
                text: "Sunday afternoon tinkering".into(),
                hash: 2,
                source: "ax".into(),
            })
            .unwrap();
        let made = run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full);
        assert_eq!(made.len(), 1);
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 5), RunGate::Full).is_empty());
        let prompts = sent.lock().unwrap();
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("Monday, August 3, 2026") && !prompts[0].contains("Sunday afternoon tinkering"));
        assert_eq!(store.recent_routine_runs(eod, 10).unwrap().len(), 2, "Saturday's and Monday's, never Sunday's");
        drop(prompts);
        done();
    }

    #[test]
    fn a_missed_day_with_nothing_on_it_is_not_made_up() {
        let (store, _, sent) = catch_up_store(Some(1));
        // Tuesday's tick for Monday finds activity; Wednesday's tick for Tuesday finds none.
        assert!(run_tick(&store, local_millis_at(2026, 8, 5, 9, 0), RunGate::Full).is_empty());
        assert!(sent.lock().unwrap().is_empty());
        done();
    }

    #[test]
    fn a_new_recap_routine_has_no_missed_day_and_the_gate_and_cloud_rules_hold() {
        // Never ran: nothing to make up.
        let (store, _, _) = catch_up_store(None);
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full).is_empty());
        done();
        // A failover or off device makes nothing up.
        let (store, _, _) = catch_up_store(Some(2));
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Failover).is_empty());
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Off).is_empty());
        // A recap the cloud runner owns is the runner's to make up, not the device's.
        assert!(run_cloud(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full, &policy(&["eod_recap"], true), RunnerRole::Device).is_empty());
        assert!(run_cloud(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full, &policy(&["eod_recap"], true), RunnerRole::Runner).is_empty());
        // The small hours wait for the morning.
        assert!(run_tick(&store, local_millis_at(2026, 8, 4, 3, 0), RunGate::Full).is_empty());
        // Control: unflagged, in the morning, it is made up.
        assert_eq!(run_cloud(&store, local_millis_at(2026, 8, 4, 9, 0), RunGate::Full, &policy(&[], true), RunnerRole::Device).len(), 1);
        done();
    }

    /// A routine pinned to a provider with a spent budget stops; one whose pinned provider
    /// has no key (so the pin isn't the chain's first link) or that isn't pinned falls through.
    #[test]
    fn routine_pinned_to_spent_provider_stops_unpinned_falls_through() {
        let store = memory::Store::open_in_memory().unwrap();
        let now = crate::util::now_unix_ms();
        store
            .log_usage(&memory::NewUsageLogEntry {
                user_id: None,
                provider: "anthropic".into(),
                model: "m".into(),
                route: Some("routine".into()),
                input_tokens: None,
                output_tokens: None,
                estimated_cost_cents: 2500,
                cache_hit: false,
                trace_id: "t".into(),
                ts_unix_ms: now,
            })
            .unwrap();
        store.set_provider_budgets(&[("anthropic".into(), 2500)]).unwrap();
        let routing = RoutingConfig { anthropic_key: Some("k".into()), openai_key: Some("k".into()), ..RoutingConfig::default() };
        let providers = |pref: &str, routing: &RoutingConfig| {
            routine_chain(&store, pref, "gemma4:12b", routing, now, None).ok().map(|c| c.iter().map(|l| l.provider).collect::<Vec<_>>())
        };
        assert_eq!(providers("anthropic/claude-haiku-4-5", &routing), None, "pinned: no fallthrough");
        let unpinned = providers("default", &routing).unwrap();
        assert!(!unpinned.is_empty() && !unpinned.contains(&llm::Provider::Anthropic), "{unpinned:?}");
        // The pinned provider has no key: the routine runs on the default chain, minus it.
        let no_key = RoutingConfig { anthropic_key: None, ..routing.clone() };
        let split = providers("anthropic/claude-haiku-4-5", &no_key).unwrap();
        assert!(!split.is_empty() && !split.contains(&llm::Provider::Anthropic), "{split:?}");
        // A pin to a provider with budget left keeps it first.
        assert_eq!(providers("openai/gpt-5-mini", &routing).unwrap()[0], llm::Provider::OpenAI);
    }

    // ---- custom routines ---------------------------------------------------------------------

    /// A model that answers `reply` and keeps the prompts.
    struct Replier(std::sync::Arc<std::sync::Mutex<Vec<String>>>, &'static str);

    impl llm::LlmClient for Replier {
        fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            self.0.lock().unwrap().push(prompt.to_string());
            Ok(llm::Completion { text: self.1.into(), token_usage: llm::TokenUsage::default() })
        }
    }

    fn with_chain<T>(reply: &'static str, f: impl FnOnce(std::sync::Arc<std::sync::Mutex<Vec<String>>>) -> T) -> (T, Vec<String>) {
        let sent = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorder = sent.clone();
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |_s: &memory::Store| {
                vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "gemma-test".into(), client: Box::new(Replier(recorder.clone(), reply)) }]
            }))
        });
        let out = f(sent.clone());
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        let prompts = sent.lock().unwrap().clone();
        (out, prompts)
    }

    fn custom_input(cadence: memory::custom_routine::CustomCadence, sources: Vec<memory::custom_routine::CustomSource>, draft: bool) -> memory::custom_routine::CustomRoutineInput {
        memory::custom_routine::CustomRoutineInput {
            name: "Mine".into(),
            instructions: "Say what I promised.".into(),
            cadence,
            schedule_hhmm: "09:00".into(),
            sources: Some(sources),
            window: memory::custom_routine::CustomWindow::LastDay,
            notify: true,
            propose_gmail_draft: draft,
            enabled: true,
        }
    }

    fn quiet_store() -> memory::Store {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, false).unwrap();
        }
        store
    }

    fn meeting_at(store: &memory::Store, start: i64, title: &str, line: &str, summary: &str) -> i64 {
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store
            .insert_transcript_segments(&[memory::NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "Speaker 1".into(), text: line.into() }])
            .unwrap();
        store.complete_meeting(id, start + 30 * 60_000, None).unwrap();
        store.update_meeting_summary(id, summary, &[], &[], &[], "p", "m").unwrap();
        id
    }

    const DRAFT_REPLY: &str = r#"{"result":"You owe Ana the deck.","draft":{"to":"ana@example.com","subject":"The deck","body":"Here it is."}}"#;

    #[test]
    fn a_custom_routine_runs_on_its_day_and_its_draft_waits_for_approval() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        let id = store.insert_custom_routine(&custom_input(CustomCadence::Weekdays { days: vec![1] }, vec![CustomSource::Meetings], true)).unwrap();
        // 2026-08-03 is a Monday; a meeting the morning of the run.
        meeting_at(&store, local_millis_at(2026, 8, 3, 7, 0), "Deck review", "I will send Ana the deck.", "You promised Ana the deck.");
        let ((), prompts) = with_chain(DRAFT_REPLY, |_| {
            assert!(run_tick(&store, local_millis_at(2026, 8, 3, 8, 59), RunGate::Full).is_empty(), "before its time");
            let ran = run_tick(&store, local_millis_at(2026, 8, 3, 9, 1), RunGate::Full);
            assert_eq!(ran.len(), 2, "{ran:?}");
            assert_eq!((ran[0].routine_id, ran[0].status), (id, memory::RunStatus::Success));
            assert_eq!(ran[0].output_summary, "You owe Ana the deck.");
            assert_eq!(ran[1].status, memory::RunStatus::PendingApproval, "the draft waits");
            assert!(ran[1].output_summary.contains("Open it in Gmail to send it yourself."));
            assert!(run_tick(&store, local_millis_at(2026, 8, 3, 9, 30), RunGate::Full).is_empty(), "once a day");
            assert!(run_tick(&store, local_millis_at(2026, 8, 4, 9, 30), RunGate::Full).is_empty(), "Tuesday is not its day");
        });
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("You promised Ana the deck.") && prompts[0].contains("Say what I promised."));
        assert!(!store.custom_routine(id).unwrap().unwrap().auto_approve_write_actions, "never auto-approved");
        let pending = store.pending_routine_runs().unwrap();
        assert_eq!(pending.len(), 1);
        let action: agent::WriteActionPayload = serde_json::from_str(&store.pending_action_for_run(pending[0].id).unwrap().unwrap()).unwrap();
        assert!(matches!(action, agent::WriteActionPayload::CreateGmailDraft { ref to, .. } if to == "ana@example.com"));
    }

    #[test]
    fn a_custom_routine_reads_only_the_sources_it_was_given() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        let at = local_millis_at(2026, 8, 3, 9, 1);
        meeting_at(&store, at - 3 * 3_600_000, "Pricing", "SECRETTRANSCRIPT line.", "SUMMARYTEXT agreed.");
        store
            .insert_capture_item(&memory::NewCaptureItem { device_id: "d".into(), ts_unix_ms: at - 60_000, app_bundle_id: "com.editor".into(), window_title: "Doc".into(), url: None, text: "SCREENTEXT in a document".into(), hash: 1, source: "ax".into() })
            .unwrap();
        store
            .upsert_calendar_event_items(&[memory::NewCalendarEventItem { device_id: "d".into(), source: "apple_calendar".into(), external_id: "e#1".into(), ts_unix_ms: at + 3_600_000, title: "CALENDARTEXT".into(), actors: vec![] }])
            .unwrap();
        store.insert_custom_routine(&custom_input(CustomCadence::Daily, vec![CustomSource::Meetings], false)).unwrap();
        let (_, prompts) = with_chain(r#"{"result":"ok"}"#, |_| run_tick(&store, at, RunGate::Full));
        assert_eq!(prompts.len(), 1);
        assert!(prompts[0].contains("SUMMARYTEXT"));
        for unread in ["SECRETTRANSCRIPT", "SCREENTEXT", "CALENDARTEXT"] {
            assert!(!prompts[0].contains(unread), "{unread} was not chosen: {}", prompts[0]);
        }
    }

    #[test]
    fn an_after_meeting_routine_runs_once_per_summarized_meeting_on_that_meeting_only() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        let id = store.insert_custom_routine(&custom_input(CustomCadence::AfterMeeting, CustomSource::ALL.to_vec(), false)).unwrap();
        let created = store.custom_routine(id).unwrap().unwrap().created_at_unix_ms;
        let first = meeting_at(&store, created + 60_000, "One", "Line one.", "FIRSTMEETING summary.");
        meeting_at(&store, created + 2 * 3_600_000, "Two", "Line two.", "SECONDMEETING summary.");
        let after = created + 3 * 3_600_000;
        let (ran, prompts) = with_chain(r#"{"result":"ok"}"#, |_| {
            let first_tick = run_tick(&store, after, RunGate::Full);
            let second_tick = run_tick(&store, after + 60_000, RunGate::Full);
            (first_tick, second_tick)
        });
        assert_eq!(ran.0.len(), 2, "both meetings, one run each");
        assert!(ran.1.is_empty(), "never twice");
        assert_eq!(prompts.len(), 2);
        assert!(prompts[0].contains("FIRSTMEETING") && !prompts[0].contains("SECONDMEETING"), "that meeting only");
        let json: serde_json::Value = serde_json::from_str(&ran.0[0].output_json).unwrap();
        assert_eq!(json["meeting_id"], first);
        assert_eq!(json["sources"], serde_json::json!(["meetings", "transcripts"]));
        // On failover, nothing.
        meeting_at(&store, after + 120_000, "Three", "Line three.", "THIRD summary.");
        let (ran, _) = with_chain(r#"{"result":"ok"}"#, |_| run_tick(&store, after + 3_600_000, RunGate::Failover));
        assert!(ran.is_empty());
    }

    #[test]
    fn a_custom_routine_never_runs_on_failover_or_on_the_cloud_runner() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        store.insert_custom_routine(&custom_input(CustomCadence::Daily, vec![CustomSource::Meetings], false)).unwrap();
        let late = local_millis_at(2026, 8, 3, 23, 0);
        let (ran, prompts) = with_chain(r#"{"result":"ok"}"#, |_| {
            let failover = run_tick(&store, late, RunGate::Failover);
            let cloud = policy(&["custom", "daily_brief"], true);
            let runner = tick_cloud(&store, late, "gemma4:12b", &RoutingConfig::default(), &[], false, None, RunGate::Full, &cloud, RunnerRole::Runner).unwrap();
            (failover, runner)
        });
        assert!(ran.0.is_empty() && ran.1.is_empty() && prompts.is_empty());
    }

    // ---- skip reasons (#1273) -----------------------------------------------------------------

    /// A model that always fails.
    struct Failer;

    impl llm::LlmClient for Failer {
        fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            Err(llm::LlmError::NotImplemented("down"))
        }
    }

    fn spend(store: &memory::Store, cents: i64, at: i64) {
        store
            .log_usage(&memory::NewUsageLogEntry {
                user_id: None,
                provider: "anthropic".into(),
                model: "claude-test".into(),
                route: Some("ask".into()),
                input_tokens: None,
                output_tokens: None,
                estimated_cost_cents: cents,
                cache_hit: false,
                trace_id: "t".into(),
                ts_unix_ms: at,
            })
            .unwrap();
    }

    fn enabled(store: &memory::Store, template: memory::RoutineTemplate) -> memory::Routine {
        let routine = store.list_routines().unwrap().into_iter().find(|r| r.template == template).unwrap();
        store.set_routine_enabled(routine.id, true).unwrap();
        routine
    }

    #[test]
    fn a_due_routine_stopped_by_the_spend_cap_is_reported_and_recorded_once_a_day() {
        let dir = tempfile::tempdir().unwrap();
        let store = memory::Store::open(&dir.path().join("m.db"), dir.path()).unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            store.set_routine_enabled(r.id, false).unwrap();
        }
        let brief = enabled(&store, memory::RoutineTemplate::DailyBrief);
        let at = local_millis_at(2026, 8, 3, 9, 0);
        spend(&store, 10_000, at);
        let capped = RoutingConfig { global_daily_cap_cents: Some(1), ..RoutingConfig::default() };
        let (reports, prompts) = with_chain(r#"{"result":"ok"}"#, |_| {
            (0..3)
                .map(|i| tick_report(&store, at + i * 60_000, "gemma4:12b", &capped, &[], false, None, RunGate::Full).unwrap())
                .collect::<Vec<_>>()
        });
        assert!(prompts.is_empty(), "nothing reached a model");
        let reset_at_unix_ms = (at.div_euclid(DAY_MS) + 1) * DAY_MS;
        for report in &reports {
            assert!(report.runs.is_empty());
            assert_eq!(report.skipped, vec![Skip { routine_id: brief.id, reason: SkipReason::SpendCap { reset_at_unix_ms } }]);
        }
        let json = serde_json::to_value(&reports[0].skipped).unwrap();
        assert_eq!(json, serde_json::json!([{ "routine_id": brief.id, "reason": "spend_cap", "reset_at_unix_ms": reset_at_unix_ms }]));
        let c = rusqlite::Connection::open(dir.path().join("m.db")).unwrap();
        let rows: i64 = c
            .query_row("SELECT COUNT(*) FROM spend_cap_event WHERE route = ?1", [format!("routine:{}", brief.id)], |r| r.get(0))
            .unwrap();
        assert_eq!(rows, 1, "three refused checks, one record for the day");
        // Other callers still record every refusal.
        for _ in 0..2 {
            assert!(llm::check_spend_cap(&store, &capped.spend_cap_config(), None, Some("ask"), at).is_err());
        }
        let asks: i64 = c.query_row("SELECT COUNT(*) FROM spend_cap_event WHERE route = 'ask'", [], |r| r.get(0)).unwrap();
        assert_eq!(asks, 2);
    }

    #[test]
    fn a_routine_pinned_to_a_spent_budget_names_the_provider() {
        let store = quiet_store();
        let now = crate::util::now_unix_ms();
        spend(&store, 2500, now);
        store.set_provider_budgets(&[("anthropic".into(), 2500)]).unwrap();
        let mut brief = enabled(&store, memory::RoutineTemplate::DailyBrief);
        brief.model_pref = "anthropic/claude-haiku-4-5".into();
        // No daily cap, so the budget is what stops it.
        let routing = RoutingConfig {
            anthropic_key: Some("k".into()),
            global_daily_cap_cents: Some(0),
            user_daily_cap_cents: Some(0),
            ..RoutingConfig::default()
        };
        assert_eq!(
            model_chain(&store, &brief, "gemma4:12b", &routing, now, None).err(),
            Some(SkipReason::BudgetSpent { provider: "anthropic".into() })
        );
    }

    #[test]
    fn a_due_routine_no_model_answered_carries_the_failures() {
        let store = quiet_store();
        let brief = enabled(&store, memory::RoutineTemplate::DailyBrief);
        let at = local_millis_at(2026, 8, 3, 9, 0);
        // Something to brief on: with no activity the brief is made without a model.
        meeting_at(&store, at - DAY_MS, "Planning", "A line.", "PLANNING summary.");
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(|_s: &memory::Store| {
                vec![llm::ChainLink { provider: llm::Provider::Ollama, model: "gemma-test".into(), client: Box::new(Failer) }]
            }))
        });
        let report = tick_report(&store, at, "gemma4:12b", &RoutingConfig::default(), &[], false, None, RunGate::Full).unwrap();
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        assert!(report.runs.is_empty());
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(report.skipped[0].routine_id, brief.id);
        match &report.skipped[0].reason {
            SkipReason::NoModelAnswered { failures } => assert!(!failures.is_empty()),
            other => panic!("{other:?}"),
        }
        let json = serde_json::to_value(&report.skipped[0]).unwrap();
        assert_eq!(json["reason"], "no_model_answered");
        assert!(json["failures"][0]["kind"].is_string(), "{json}");
    }

    #[test]
    fn the_designs_own_waits_are_not_reported() {
        let store = quiet_store();
        enabled(&store, memory::RoutineTemplate::DailyBrief); // 08:30
        let before = local_millis_at(2026, 8, 3, 7, 0);
        let (report, _) = with_chain(r#"{"result":"ok"}"#, |_| {
            tick_report(&store, before, "gemma4:12b", &RoutingConfig::default(), &[], false, None, RunGate::Full).unwrap()
        });
        assert_eq!(report, TickReport::default(), "not due yet");
        let off = tick_report(&store, local_millis_at(2026, 8, 3, 9, 0), "gemma4:12b", &RoutingConfig::default(), &[], false, None, RunGate::Off).unwrap();
        assert_eq!(off, TickReport::default(), "not this device's to run");
    }

    #[test]
    fn run_now_says_why_it_was_skipped() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        let id = store.insert_custom_routine(&custom_input(CustomCadence::Daily, vec![CustomSource::Meetings], false)).unwrap();
        let at = local_millis_at(2026, 8, 3, 9, 0);
        spend(&store, 10_000, at);
        let capped = RoutingConfig { global_daily_cap_cents: Some(1), ..RoutingConfig::default() };
        let (report, _) = with_chain(r#"{"result":"ok"}"#, |_| {
            run_now_report(&store, id, at, "gemma4:12b", &capped, &[], false, None).unwrap()
        });
        assert_eq!(report.outcome, RunNowOutcome::Ran(vec![]));
        assert_eq!(report.skipped.len(), 1);
        assert!(matches!(report.skipped[0].reason, SkipReason::SpendCap { .. }));
    }

    #[test]
    fn one_line_keeps_a_detail_short_and_on_one_line() {
        assert_eq!(one_line(&"database\n  is locked"), "database is locked");
        let long = "x".repeat(400);
        let kept = one_line(&long);
        assert_eq!(kept.chars().count(), MAX_DETAIL_CHARS + 1);
        assert!(kept.ends_with('…'));
    }

    #[test]
    fn run_now_runs_any_routine_today_again_but_keeps_the_spend_cap() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = quiet_store();
        let id = store.insert_custom_routine(&custom_input(CustomCadence::Weekly { day: 7 }, vec![CustomSource::Meetings], false)).unwrap();
        store.set_routine_enabled(id, false).unwrap();
        let at = local_millis_at(2026, 8, 3, 6, 0); // a Monday, before any time, routine off
        meeting_at(&store, at - 3_600_000, "Early", "A line.", "EARLY summary.");
        let routing = RoutingConfig::default();
        let (outcomes, prompts) = with_chain(r#"{"result":"ok"}"#, |_| {
            let a = run_now(&store, id, at, "gemma4:12b", &routing, &[], false, None).unwrap();
            let b = run_now(&store, id, at + 60_000, "gemma4:12b", &routing, &[], false, None).unwrap();
            store
                .log_usage(&memory::NewUsageLogEntry {
                    user_id: None,
                    provider: "anthropic".into(),
                    model: "claude-test".into(),
                    route: Some("ask".into()),
                    input_tokens: None,
                    output_tokens: None,
                    estimated_cost_cents: 10_000,
                    cache_hit: false,
                    trace_id: "t".into(),
                    ts_unix_ms: at,
                })
                .unwrap();
            let capped = RoutingConfig { global_daily_cap_cents: Some(1), ..RoutingConfig::default() };
            let c = run_now(&store, id, at + 120_000, "gemma4:12b", &capped, &[], false, None).unwrap();
            (a, b, c)
        });
        assert!(matches!(&outcomes.0, RunNowOutcome::Ran(r) if r.len() == 1));
        assert!(matches!(&outcomes.1, RunNowOutcome::Ran(r) if r.len() == 1), "not once a day: the person asked");
        assert_eq!(outcomes.2, RunNowOutcome::Ran(vec![]), "the spend cap still applies");
        assert_eq!(prompts.len(), 2);
        // A built-in runs on demand too (Reply Priorities needs no model).
        let reply = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::ReplyPriorities).unwrap();
        assert!(matches!(run_now(&store, reply.id, at, "gemma4:12b", &routing, &[], false, None).unwrap(), RunNowOutcome::Ran(r) if r.len() == 1));
        let prep = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::MeetingPrep).unwrap();
        assert_eq!(run_now(&store, prep.id, at, "gemma4:12b", &routing, &[], false, None).unwrap(), RunNowOutcome::NotRunnable);
        assert_eq!(run_now(&store, 9_999, at, "gemma4:12b", &routing, &[], false, None).unwrap(), RunNowOutcome::NotFound);
    }

    // ---- An answer that cannot be read (#1570) ----

    type Calls = std::sync::Arc<std::sync::Mutex<Vec<llm::Provider>>>;

    /// What a [`Scripted`] link does with every call.
    #[derive(Clone, Copy)]
    enum Says {
        Prose,
        Json,
        Offline,
        /// The client itself rejects the answer as cut off, as Ollama's and Anthropic's do.
        OllamaCutOff,
        AnthropicCutOff,
    }

    /// A link that records each call; an answer costs 1000 input and 100 output tokens.
    struct Scripted(llm::Provider, Says, Calls);

    impl llm::LlmClient for Scripted {
        fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            self.2.lock().unwrap().push(self.0);
            let text = match self.1 {
                Says::Offline => return Err(llm::LlmError::Network("connection refused".into())),
                Says::OllamaCutOff => return Err(llm::LlmError::Provider(llm::OLLAMA_CUT_OFF.into())),
                Says::AnthropicCutOff => return Err(llm::LlmError::Provider(format!("{}8192", llm::ANTHROPIC_CUT_OFF))),
                Says::Prose => "You had a busy day.",
                Says::Json => r#"{"summary": "A day.", "open_loops": []}"#,
            };
            Ok(llm::Completion { text: text.into(), token_usage: llm::TokenUsage { input_tokens: Some(1000), output_tokens: Some(100) } })
        }
    }

    /// Runs `f` with every routine of this thread walking `links`.
    fn on_links<R>(links: &[(llm::Provider, Says)], calls: &Calls, f: impl FnOnce() -> R) -> R {
        let (links, calls) = (links.to_vec(), calls.clone());
        TEST_CHAIN.with(|c| {
            *c.borrow_mut() = Some(Box::new(move |_: &memory::Store| {
                links
                    .iter()
                    .map(|&(p, says)| llm::ChainLink { provider: p, model: "m".into(), client: Box::new(Scripted(p, says, calls.clone())) })
                    .collect()
            }))
        });
        let out = f();
        TEST_CHAIN.with(|c| *c.borrow_mut() = None);
        out
    }

    /// Sunday 2026-08-02 late evening, with Daily Brief, End of day and the weekly digest all due and
    /// something captured for each to read.
    fn three_digests_due() -> (memory::Store, i64) {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        for r in store.list_routines().unwrap() {
            let digest = matches!(
                r.template,
                memory::RoutineTemplate::DailyBrief | memory::RoutineTemplate::EodRecap | memory::RoutineTemplate::WeeklyDigest
            );
            store.set_routine_enabled(r.id, digest).unwrap();
        }
        for (hash, day) in [(1, 1), (2, 2)] {
            store
                .insert_capture_item(&memory::NewCaptureItem {
                    device_id: "d".into(),
                    ts_unix_ms: local_millis_at(2026, 8, day, 11, 0),
                    app_bundle_id: "com.apple.Xcode".into(),
                    window_title: "Router.swift".into(),
                    url: None,
                    text: "Work on the router".into(),
                    hash,
                    source: "ax".into(),
                })
                .unwrap();
        }
        (store, local_millis_at(2026, 8, 2, 23, 0))
    }

    fn check(store: &memory::Store, at: i64) -> TickReport {
        tick_report(store, at, "gemma4:12b", &RoutingConfig::default(), &[], false, None, RunGate::Full).unwrap()
    }

    fn count(calls: &Calls, provider: llm::Provider) -> usize {
        calls.lock().unwrap().iter().filter(|p| **p == provider).count()
    }

    fn usage_rows(store: &memory::Store, provider: llm::Provider) -> usize {
        store.list_usage(0, i64::MAX, 100).unwrap().iter().filter(|u| u.provider == provider.as_str()).count()
    }

    use llm::Provider::{Anthropic, Ollama};

    #[test]
    fn an_unreadable_digest_is_paid_for_once_logged_and_still_reported() {
        let (store, at) = three_digests_due();
        let calls = Calls::default();
        let links = [(Ollama, Says::Prose), (Anthropic, Says::Prose)];
        let (first, second) = on_links(&links, &calls, || (check(&store, at), check(&store, at + 60_000)));

        // One call per link for each of the three routines, over both checks.
        assert_eq!((count(&calls, Ollama), count(&calls, Anthropic)), (3, 3));
        assert_eq!((usage_rows(&store, Ollama), usage_rows(&store, Anthropic)), (3, 3));
        assert!(store.list_usage(0, i64::MAX, 100).unwrap().iter().all(|u| u.input_tokens == Some(1000)));
        assert_eq!(first.skipped.len(), 3);
        assert_eq!(second.skipped, first.skipped, "the notice does not vanish while nothing is retried");
        assert!(store.recent_routine_runs_across_all(10).unwrap().is_empty(), "no run row is added");
    }

    #[test]
    fn a_link_that_is_down_is_retried_while_one_that_answered_unreadably_is_not() {
        let (store, at) = three_digests_due();
        let calls = Calls::default();
        on_links(&[(Ollama, Says::Prose), (Anthropic, Says::Offline)], &calls, || {
            check(&store, at);
            check(&store, at + 60_000);
        });
        assert_eq!((count(&calls, Ollama), count(&calls, Anthropic)), (3, 6));
        assert_eq!((usage_rows(&store, Ollama), usage_rows(&store, Anthropic)), (3, 0));

        // The server comes back: the digests are written, without asking the unreadable link again.
        let ran = on_links(&[(Ollama, Says::Prose), (Anthropic, Says::Json)], &calls, || check(&store, at + 120_000));
        assert_eq!(ran.runs.len(), 3);
        assert_eq!(count(&calls, Ollama), 3);
    }

    #[test]
    fn a_cut_off_answer_is_not_bought_again_and_keeps_its_reason() {
        let (store, at) = three_digests_due();
        let calls = Calls::default();
        let links = [(Ollama, Says::OllamaCutOff), (Anthropic, Says::AnthropicCutOff)];
        let (first, second) = on_links(&links, &calls, || (check(&store, at), check(&store, at + 60_000)));
        assert_eq!((count(&calls, Ollama), count(&calls, Anthropic)), (3, 3));
        assert_eq!(second.skipped, first.skipped);
        assert!(
            matches!(&second.skipped[0].reason, SkipReason::NoModelAnswered { failures }
                if matches!(failures[0], llm::ProviderFailureKind::OllamaCutOff { .. })),
            "{:?}",
            second.skipped[0]
        );
    }

    #[test]
    fn an_unreadable_answer_before_a_good_one_is_logged_too() {
        let (store, at) = three_digests_due();
        let calls = Calls::default();
        let ran = on_links(&[(Ollama, Says::Prose), (Anthropic, Says::Json)], &calls, || check(&store, at));
        assert_eq!(ran.runs.len(), 3);
        assert_eq!((usage_rows(&store, Ollama), usage_rows(&store, Anthropic)), (3, 3));
    }

    #[test]
    fn run_now_and_the_next_window_ask_an_unreadable_link_again() {
        let (store, at) = three_digests_due();
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap().id;
        let calls = Calls::default();
        on_links(&[(Anthropic, Says::Prose)], &calls, || {
            check(&store, at);
            run_now(&store, brief, at + 60_000, "gemma4:12b", &RoutingConfig::default(), &[], false, None).unwrap();
        });
        assert_eq!(count(&calls, Anthropic), 4);
        // Monday: the brief now reads Sunday, so it is asked once more.
        on_links(&[(Anthropic, Says::Prose)], &calls, || {
            check(&store, local_millis_at(2026, 8, 3, 9, 0));
            check(&store, local_millis_at(2026, 8, 3, 9, 1));
        });
        assert_eq!(count(&calls, Anthropic), 5);
    }
}
