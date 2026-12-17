//! The routine scheduler (M3.4 Task 1). The engine is `api::routine_runs::tick`: it seeds the
//! built-in routines, runs whichever are due, and parks anything that writes as a pending
//! approval. This module is the shell around it: a tick every minute on the slow lane, the inputs
//! the tick needs, and what the Automations tab may offer.
//!
//! Plan: docs/superpowers/plans/2026-10-07-m3.4-automations-windows.md.

use std::collections::{BTreeMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api::connectors::calendar::QualifyingMeeting;
use api::routine_runs::{CloudPolicy, RunGate, RunnerRole};
use chrono::{DateTime, Local, TimeZone};
use memory::RoutineTemplate;
use schemars::JsonSchema;
use serde::Serialize;

use crate::connectors::calendar::CalendarService;
use crate::connectors::write::{self, Connectors};
use crate::secrets::SecretStore;
use crate::settings::{ApiKeys, PromptSurface, SettingsFile};
use crate::store_actor::StoreHandle;
use crate::syncing::controller::DeviceView;
use crate::l10n::tr;

/// How often the scheduler looks. Core decides what is due; the Mac ticks at the same pace.
const TICK: Duration = Duration::from_secs(60);
/// The first look comes sooner, so the routines exist (a tick seeds them) shortly after launch,
/// but not before the calendar has had a moment to sync the day's events.
const FIRST_TICK: Duration = Duration::from_secs(20);

// --- what a routine may do on this PC ----------------------------------------------------------

/// What this PC can do right now, so the tab never offers a switch that would do nothing. Some of
/// it is what this build has (the approvals inbox), some is what the user has connected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capabilities {
    /// The approvals inbox exists, so a routine that writes can be approved (Task 2).
    pub approvals: bool,
    /// A Google Calendar account is connected, so an event can be added (Task 2).
    pub calendar: bool,
    /// A Gmail account is connected, so an email can be sent (Task 3).
    pub gmail_send: bool,
    /// Gmail mail is kept in memory, so there are threads to rank (Task 4).
    pub gmail_mail: bool,
}

impl Capabilities {
    /// Nothing: the base the tests build on.
    pub const NONE: Capabilities = Capabilities { approvals: false, calendar: false, gmail_send: false, gmail_mail: false };
}

/// What this PC can do right now: the approvals inbox is built in; Calendar and sending depend on
/// whether an account is connected. Reading Gmail arrives with Task 4.
pub fn capabilities(store: &memory::Store) -> Capabilities {
    let connected = |connector: &str| api::connectors::accounts::list(store, connector).map(|a| !a.emails.is_empty()).unwrap_or(false);
    Capabilities { approvals: true, calendar: connected("calendar"), gmail_send: connected("gmail"), gmail_mail: false }
}

/// The two things the email routines need besides a model: whether Gmail is connected, and whom
/// the email is for. The recipient is the user's own address, as on the Mac: the default Calendar
/// account's. A Gmail-only user has no Calendar, so their Gmail account's address stands in; that
/// is the one place this differs from the Mac, which would send nothing.
pub fn tick_inputs(store: &memory::Store) -> (bool, Option<String>) {
    let accounts = |connector: &str| api::connectors::accounts::list(store, connector).ok();
    let address = |found: Option<api::connectors::accounts::Accounts>| {
        found.and_then(|a| a.default_email.or_else(|| a.emails.first().cloned())).filter(|email| email.contains('@'))
    };
    let gmail = accounts("gmail");
    let connected = gmail.as_ref().is_some_and(|a| !a.emails.is_empty());
    let recipient = address(accounts("calendar")).or_else(|| address(gmail));
    (connected, recipient)
}

/// Whether a routine ends in something that needs approving: an event added, an email sent.
pub fn writes(template: &RoutineTemplate) -> bool {
    matches!(template, RoutineTemplate::FocusTime | RoutineTemplate::EodRecap | RoutineTemplate::WeeklyDigest)
}

/// Why `template` cannot run here yet, in words the tab can show, or `None` when it can.
pub fn unavailable(template: &RoutineTemplate, can: Capabilities) -> Option<String> {
    let why = match template {
        RoutineTemplate::DailyBrief => return None,
        // Event-driven (`prep_tick`), and with no calendar there is no meeting to prepare for.
        RoutineTemplate::MeetingPrep if !can.calendar => tr("Needs a Google Calendar account connected (Settings).", &[]),
        RoutineTemplate::FocusTime if !can.approvals => tr("Needs the approvals inbox, which Windows does not have yet.", &[]),
        RoutineTemplate::FocusTime if !can.calendar => tr("Needs a Google Calendar account connected (Settings).", &[]),
        RoutineTemplate::EodRecap | RoutineTemplate::WeeklyDigest if !can.approvals => {
            tr("Needs the approvals inbox and Gmail, which Windows does not have yet.", &[])
        }
        RoutineTemplate::EodRecap | RoutineTemplate::WeeklyDigest if !can.gmail_send => tr("Needs Gmail connected (Settings).", &[]),
        RoutineTemplate::ReplyPriorities if !can.gmail_mail => tr("Needs your Gmail mail, which Windows does not read yet.", &[]),
        _ => return None,
    };
    Some(why)
}

/// `HH:MM` on a 24-hour clock, or `None`. Returned in the canonical two-digit form core stores.
pub fn valid_schedule(text: &str) -> Option<String> {
    let text = text.trim();
    let (h, m) = text.split_once(':')?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().all(|b| b.is_ascii_digit()) || !m.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then(|| format!("{h:02}:{m:02}"))
}

// --- the tick's inputs ---------------------------------------------------------------------------

/// The events the Daily Brief is told about: those on today's calendar that are not over yet,
/// soonest first. "Today" is the local day of `now`.
pub fn todays_events(meetings: &[QualifyingMeeting], now: DateTime<Local>) -> Vec<routines::CalendarEventSummary> {
    let day_end = now
        .date_naive()
        .succ_opt()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map(|d| d.timestamp_millis())
        .unwrap_or(i64::MAX);
    let now_ms = now.timestamp_millis();
    let mut today: Vec<&QualifyingMeeting> = meetings.iter().filter(|m| m.end_unix_ms > now_ms && m.start_unix_ms < day_end).collect();
    today.sort_by_key(|m| m.start_unix_ms);
    today.into_iter().map(|m| routines::CalendarEventSummary { id: Some(m.id.clone()), title: m.title.clone(), start_unix_ms: m.start_unix_ms }).collect()
}

// --- which device runs routines ------------------------------------------------------------------------

/// The Mac's fallback id for rows from before devices had real identities; never a real device.
const LEGACY_SPIKE_DEVICE: &str = memory::LEGACY_SPIKE_DEVICE;

/// What this device may run, with the Mac's rule (`RoutineHost.gate`). `Full` unless the user chose a
/// **different** device that is approved, in which case this one is a `Failover`: it runs only the
/// read-only routines, and only once they are three hours overdue. A choice that is blank, is this
/// device, or names a device the approved list doesn't (unknown or revoked) means `Full`: a stale
/// setting can never silently stop routines. An empty list hasn't loaded yet, so it says nothing
/// about the choice: this device waits as a failover rather than doubling up on the primary.
pub fn gate(primary: &str, own: Option<&str>, approved: &HashSet<String>) -> RunGate {
    let primary = primary.trim();
    let own = own.unwrap_or("");
    if primary.is_empty() || own.is_empty() || primary == own || own == LEGACY_SPIKE_DEVICE {
        return RunGate::Full;
    }
    if approved.is_empty() || approved.contains(primary) {
        RunGate::Failover
    } else {
        RunGate::Full
    }
}

/// The public keys of the approved devices: what a choice must name to count. Whimbrel Cloud (platform
/// `cloud`) runs only the routines set to run in the cloud; it is never the device routines run on.
pub fn approved_ids(devices: &[DeviceView]) -> HashSet<String> {
    devices.iter().filter(|d| d.status == "approved" && !is_cloud_runner(d)).map(|d| d.public_key.clone()).collect()
}

/// Whether `device` is Whimbrel Cloud, the cloud routine runner.
pub fn is_cloud_runner(device: &DeviceView) -> bool {
    device.platform.as_deref() == Some("cloud")
}

/// The cloud policy Meeting Prep gets: the routines' policy when Meeting Prep is set to run in the cloud,
/// else none, so the prep is exactly as before.
pub fn prep_policy(policy: &CloudPolicy) -> Option<&CloudPolicy> {
    policy.cloud_templates.iter().any(|t| t == "meeting_prep").then_some(policy)
}

// --- the loop --------------------------------------------------------------------------------------

/// Starts the scheduler on the slow lane (a due routine holds the store across a model call).
/// It runs for the life of the process and stops when the store actor does.
/// Where the scheduler learns which devices are approved right now (the sync controller's cache).
pub type ApprovedDevices = Arc<dyn Fn() -> HashSet<String> + Send + Sync>;

/// The gate for work that follows the primary device but is not a routine (the daily profile
/// suggestions): the stored choice, this PC's identity and the cached approved devices, read now
/// so a change the user makes takes effect on the next turn.
pub fn gate_now(settings: &Mutex<SettingsFile>, own_device_id: Option<&str>, approved: &ApprovedDevices) -> RunGate {
    let primary = settings.lock().unwrap().primary_device_id();
    gate(&primary, own_device_id, &approved())
}

/// Meeting Prep for the meetings on the calendar, under the same gate as the routines. Called every
/// tick, whether or not any routine was due: prep is event-driven and core decides what is due (the
/// lead window, a brief already made here or by a peer, the Meeting Prep routine being on). `Off`
/// still shows a peer's brief under this PC's own calendar id. With `cloud` set (Meeting Prep runs in
/// the cloud), a meeting Whimbrel Cloud can prepare (one from a non-Google calendar) is left to it until
/// five minutes before its start; every other meeting is prepared here as before. `None` is the prep
/// as it always was. Meetings keep their source as the calendar gave it.
#[allow(clippy::too_many_arguments)]
pub fn prep_tick(
    store: &memory::Store,
    now_unix_ms: i64,
    lead_minutes: f64,
    ollama_model: &str,
    config: &api::RoutingConfig,
    meetings: &[QualifyingMeeting],
    gate: RunGate,
    cloud: Option<&CloudPolicy>,
) -> Result<Vec<memory::RoutineRun>, String> {
    api::meeting_prep::run_with_chain_cloud(store, meetings, now_unix_ms, lead_minutes, ollama_model, config, gate, cloud).map_err(|e| e.to_string())
}

// --- why scheduled routines didn't run (#1274) -----------------------------------------------

// Why a scheduled check could not run routines: the Mac's `RoutineTickProblem.Kind` (#1272). Plain
// comments, not doc comments, so the generated schema stays a bare string enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum TickProblemKind {
    // A client delete or expiry holds the job pause (`api::client_controls::job_ticket` said no).
    Paused,
    // The routine check, or Meeting Prep's, returned an error.
    Failed,
    // The scheduler has no database: it never opened, or it went away.
    NoStore,
}

/// Why scheduled routines could not run, and when the run of such checks began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TickProblem {
    pub kind: TickProblemKind,
    /// The first check in a row with this problem.
    pub since_unix_ms: i64,
    /// How many checks in a row had it, counted up to 2 (enough for [`TickProblem::is_shown`]).
    pub checks: u8,
}

impl TickProblem {
    /// Whether Automations shows it. A pause shows from the second check in a row, so a client
    /// delete that ends within a minute shows nothing; the other problems show at once.
    pub fn is_shown(&self) -> bool {
        self.kind != TickProblemKind::Paused || self.checks >= 2
    }

    /// The problem after one more check: cleared by a check with none, kept (with its start, one
    /// more check counted) while the same one repeats, restarted when it changes.
    pub fn next(current: Option<TickProblem>, kind: Option<TickProblemKind>, now_unix_ms: i64) -> Option<TickProblem> {
        let kind = kind?;
        match current {
            Some(mut c) if c.kind == kind => {
                c.checks = c.checks.saturating_add(1).min(2);
                Some(c)
            }
            _ => Some(TickProblem { kind, since_unix_ms: now_unix_ms, checks: 1 }),
        }
    }
}

/// The problem a finished check had: none after a check that ran, unless Meeting Prep's failed.
/// `None` from here with `waited` set means the check only waited (a meeting recording, or the
/// person's own model request) and leaves the current problem as it is, as on the Mac.
pub fn finished_check_problem(prep_failed: bool) -> Option<TickProblemKind> {
    prep_failed.then_some(TickProblemKind::Failed)
}

/// The scheduler's latest problem; the Automations tab reads it (`routines_tick_problem`).
static TICK_PROBLEM: Mutex<Option<TickProblem>> = Mutex::new(None);
/// The database's own error from the latest failed check, one line (#1273). Kept apart from
/// [`TickProblem`] so a new detail does not restart the problem's time.
static TICK_DETAIL: Mutex<Option<String>> = Mutex::new(None);

/// Moves `slot` on by one check. True when the kind changed (started, changed or cleared), which
/// is when the scheduler logs.
fn advance(slot: &mut Option<TickProblem>, kind: Option<TickProblemKind>, now_unix_ms: i64) -> bool {
    let next = TickProblem::next(*slot, kind, now_unix_ms);
    let changed = next.map(|p| p.kind) != slot.map(|p| p.kind);
    *slot = next;
    changed
}

/// Records one check's problem, or clears it after a check that ran. Logs only when the problem
/// starts, changes or ends, so a long pause does not write a line a minute. `detail` is the
/// database's error when the routine check itself failed on it; kept only with [`TickProblemKind::Failed`].
pub fn note_tick(kind: Option<TickProblemKind>, detail: Option<String>) {
    *TICK_DETAIL.lock().unwrap_or_else(|e| e.into_inner()) = detail.filter(|_| kind == Some(TickProblemKind::Failed));
    let now_unix_ms = chrono::Utc::now().timestamp_millis();
    let mut slot = TICK_PROBLEM.lock().unwrap_or_else(|e| e.into_inner());
    if advance(&mut slot, kind, now_unix_ms) {
        match kind {
            Some(TickProblemKind::Paused) => tracing::warn!(reason = "paused", "scheduled routines did not run: routines are paused (a client delete or expiry holds the pause)"),
            Some(TickProblemKind::Failed) => tracing::warn!(reason = "failed", "scheduled routines did not run: the routine check returned an error"),
            Some(TickProblemKind::NoStore) => tracing::warn!(reason = "no_store", "scheduled routines did not run: the database is not open"),
            None => tracing::info!("scheduled routines are running again"),
        }
    }
}

/// The problem Automations shows now, if any ([`TickProblem::is_shown`]).
pub fn shown_tick_problem() -> Option<TickProblem> {
    TICK_PROBLEM.lock().unwrap_or_else(|e| e.into_inner()).filter(TickProblem::is_shown)
}

/// The database's error from the latest failed check, if that is the problem now.
pub fn tick_detail() -> Option<String> {
    TICK_DETAIL.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// One line of an error, at most 300 characters, as core's C functions give it.
pub fn one_line(error: &str) -> Option<String> {
    let line = error.lines().map(str::trim).find(|l| !l.is_empty())?;
    Some(line.chars().take(300).collect())
}

// --- why a due routine was skipped (#1273) ----------------------------------------------------

/// Why scheduled checks skipped one due routine, from the first check in a row that skipped it.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipNote {
    /// The latest check's reason.
    pub reason: api::routine_runs::SkipReason,
    /// The first check in a row that skipped it.
    pub since_unix_ms: i64,
}

/// The skips after one more check. A check that ran (`Some`) keeps exactly the routines it skipped,
/// each with its first time; one that waited, failed or paused (`None`) says nothing new.
pub fn next_skips(current: &BTreeMap<i64, SkipNote>, skipped: Option<&[api::routine_runs::Skip]>, now_unix_ms: i64) -> BTreeMap<i64, SkipNote> {
    let Some(skipped) = skipped else { return current.clone() };
    skipped
        .iter()
        .map(|s| {
            let since_unix_ms = current.get(&s.routine_id).map_or(now_unix_ms, |c| c.since_unix_ms);
            (s.routine_id, SkipNote { reason: s.reason.clone(), since_unix_ms })
        })
        .collect()
}

/// The routines scheduled checks skip now; Automations shows each on its row.
static SKIPS: Mutex<BTreeMap<i64, SkipNote>> = Mutex::new(BTreeMap::new());

/// Records which due routines one check skipped. Logs a routine only when its reason starts or changes.
pub fn note_skips(skipped: Option<&[api::routine_runs::Skip]>) {
    let now_unix_ms = chrono::Utc::now().timestamp_millis();
    let mut slot = SKIPS.lock().unwrap_or_else(|e| e.into_inner());
    let next = next_skips(&slot, skipped, now_unix_ms);
    for (id, note) in &next {
        if slot.get(id).map(|c| &c.reason) != Some(&note.reason) {
            tracing::warn!(routine_id = *id, reason = ?note.reason, "scheduled routine skipped");
        }
    }
    *slot = next;
}

/// Why scheduled checks skip this routine now, if they do.
pub fn skip_for(routine_id: i64) -> Option<SkipNote> {
    SKIPS.lock().unwrap_or_else(|e| e.into_inner()).get(&routine_id).cloned()
}

/// Run now made a run of this routine, so its skip no longer holds.
pub fn clear_skip(routine_id: i64) {
    SKIPS.lock().unwrap_or_else(|e| e.into_inner()).remove(&routine_id);
}

pub fn start(
    store: StoreHandle,
    settings: Arc<Mutex<SettingsFile>>,
    secrets: Arc<dyn SecretStore>,
    calendar: Option<Arc<CalendarService>>,
    connectors: Arc<dyn Connectors>,
    own_device_id: Option<String>,
    approved: ApprovedDevices,
) {
    let spawned = std::thread::Builder::new().name("whimbrel-routines".into()).spawn(move || {
        crate::meetings::perf::background_thread();
        // A run left mid-approval by a crash goes back to waiting, as the Mac's store open does.
        if let Err(e) = store.call_blocking(|s| s.release_stale_executing_routine_runs()).and_then(|r| r.map_err(|e| crate::error::CommandError::store(e.to_string()))) {
            tracing::warn!(error = %e, "routines: could not release stale runs");
        }
        let mut delay = FIRST_TICK;
        loop {
            std::thread::sleep(delay);
            delay = TICK;
            // Skipped while a client delete runs (`api::client_controls`); held for the whole turn.
            let Some(_ticket) = api::client_controls::job_ticket() else {
                // Not silent (#1274): Automations says routines are paused, from the second check in a row.
                note_tick(Some(TickProblemKind::Paused), None);
                continue;
            };
            // One short lock; nothing below holds it.
            let (routing, instructions, primary, prep_lead, cloud) = {
                let file = settings.lock().unwrap();
                // Which routines run in the cloud, their stored ready-by times and the runner's heartbeat.
                let cloud = crate::syncing::settings::cloud_policy(&file, crate::syncing::settings::now_ms());
                (file.routing(), file.instructions(PromptSurface::DailyDigest), file.primary_device_id(), file.prep_lead_minutes(), cloud)
            };
            // Read each tick, so a change the user makes takes effect within a minute.
            let run_gate = gate(&primary, own_device_id.as_deref(), &approved());
            let keys = ApiKeys::load(&*secrets).unwrap_or_else(|e| {
                tracing::warn!(error = %e, "routines: could not read the API keys; only a local model is available this tick");
                ApiKeys::default()
            });
            let config = routing.routing_config(&keys, &instructions);
            let ollama_model = routing.ollama_model.clone();
            let now = Local::now();
            let events = calendar.as_ref().map(|c| todays_events(&c.meetings(), now)).unwrap_or_default();
            // Meeting Prep also covers meetings only another device has (#792); read on the store below.
            let prep_calendar = calendar.clone();
            // The gate: which routines this device may run (the user's choice of device). Core seeds the
            // built-in routines whatever it is.
            let hold_for_user = crate::user_model_gate::busy() && crate::jobs::local_model_may_run(&routing);
            let outcome = store.call_blocking(move |s| {
                let (gmail_connected, recipient) = tick_inputs(s);
                let now_ms = now.timestamp_millis();
                // The routines wait while a meeting records; Meeting Prep below does not (it's for the next one).
                // They also wait while the user has a model call in flight and a local model could serve them
                // (it serves one request at a time; PR 874). The tick repeats every minute.
                let waited = crate::meeting_load::background_paused() || hold_for_user;
                // The report carries the due routines it skipped and why (#1273); none when it only waited.
                let report = if waited {
                    None
                } else if cloud.cloud_templates.is_empty() {
                    Some(api::routine_runs::tick_report(s, now_ms, &ollama_model, &config, &events, gmail_connected, recipient.as_deref(), run_gate).map_err(|e| e.to_string())?)
                } else {
                    // A routine set to run in the cloud is left to Whimbrel Cloud, and runs here after the grace
                    // only if no run is dated today; the others run as above.
                    Some(api::routine_runs::tick_cloud_report(
                        s,
                        now_ms,
                        &ollama_model,
                        &config,
                        &events,
                        gmail_connected,
                        recipient.as_deref(),
                        run_gate,
                        &cloud,
                        RunnerRole::Device,
                        None,
                    )
                    .map_err(|e| e.to_string())?)
                };
                // Meeting Prep is event-driven, so it is asked every tick, after the routines have seeded.
                let upcoming = crate::connectors::calendar::shown_meetings(prep_calendar.as_deref(), s, now_ms);
                let mut prep_failed = false;
                let prepared = prep_tick(s, now_ms, prep_lead, &ollama_model, &config, &upcoming, run_gate, prep_policy(&cloud)).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "meeting prep: could not run");
                    prep_failed = true;
                    Vec::new()
                });
                Ok::<_, String>((report, prepared.len(), prep_failed, waited))
            });
            match outcome {
                Ok(Ok((report, prepared, prep_failed, waited))) => {
                    note_skips(report.as_ref().map(|r| r.skipped.as_slice()));
                    let runs = report.map(|r| r.runs).unwrap_or_default();
                    if !runs.is_empty() || prepared > 0 {
                        tracing::info!(runs = runs.len(), briefs = prepared, "routines: ran what was due")
                    }
                    let problem = finished_check_problem(prep_failed);
                    // A check that only waited leaves the note as it is; the next one decides.
                    if !waited || problem.is_some() {
                        note_tick(problem, None);
                    }
                }
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, "routines: the tick could not read the routine table");
                    note_tick(Some(TickProblemKind::Failed), one_line(&e));
                }
                Err(e) => {
                    tracing::warn!(error = %e, "routines: the store is gone; stopping");
                    note_tick(Some(TickProblemKind::NoStore), None);
                    break;
                }
            }
            // Anything waiting whose routine is on and opted in to acting without a click, including
            // a draft left from before the user turned that on. Everything else waits for Approve.
            write::auto_approve(&store, &routing.output_language, &*connectors);
        }
    });
    if let Err(e) = spawned {
        tracing::error!(error = %e, "could not start the routine scheduler");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::connectors::calendar::MeetingSource;

    fn local(h: u32, m: u32, day: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 10, day, h, m, 0).earliest().unwrap()
    }

    fn meeting(title: &str, start: DateTime<Local>, minutes: i64) -> QualifyingMeeting {
        QualifyingMeeting {
            id: title.into(),
            title: title.into(),
            start_unix_ms: start.timestamp_millis(),
            end_unix_ms: start.timestamp_millis() + minutes * 60_000,
            attendees: vec![],
            conference_link: None,
            source: MeetingSource::GoogleCalendar,
            app_bundle_id: None,
            ..Default::default()
        }
    }

    const MIN: i64 = 60_000;
    const NOW: i64 = 1_000_000_000_000;

    /// A store where the user has switched Meeting Prep on (it is off until they do).
    fn prep_store(enabled: bool) -> memory::Store {
        let store = memory::Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let id = store.list_routines().unwrap().into_iter().find(|r| r.template == RoutineTemplate::MeetingPrep).unwrap().id;
        store.set_routine_enabled(id, enabled).unwrap();
        store
    }

    fn prep_meeting(id: &str, starts_in_min: i64) -> QualifyingMeeting {
        QualifyingMeeting {
            id: id.into(),
            title: "Acme sync".into(),
            start_unix_ms: NOW + starts_in_min * MIN,
            end_unix_ms: NOW + (starts_in_min + 30) * MIN,
            attendees: vec!["ann@acme.test".into(), "bo@acme.test".into()],
            conference_link: None,
            source: MeetingSource::GoogleCalendar,
            app_bundle_id: None,
            ..Default::default()
        }
    }

    fn prep(store: &memory::Store, meetings: &[QualifyingMeeting], gate: RunGate) -> usize {
        prep_tick(store, NOW, 30.0, "no-such-model", &api::RoutingConfig::default(), meetings, gate, None).unwrap().len()
    }

    fn prep_at(store: &memory::Store, now: i64, meetings: &[QualifyingMeeting], cloud: Option<&CloudPolicy>) -> usize {
        prep_tick(store, now, 30.0, "no-such-model", &api::RoutingConfig::default(), meetings, RunGate::Full, cloud).unwrap().len()
    }

    fn flagged(templates: &[&str]) -> CloudPolicy {
        CloudPolicy { cloud_templates: templates.iter().map(|t| t.to_string()).collect(), ..CloudPolicy::default() }
    }

    #[test]
    fn meeting_prep_gets_the_cloud_policy_only_when_it_is_set_to_run_in_the_cloud() {
        let brief_only = flagged(&["daily_brief"]);
        assert_eq!(prep_policy(&brief_only), None, "the prep is exactly as before");
        assert_eq!(prep_policy(&CloudPolicy::default()), None);
        let prep = flagged(&["daily_brief", "meeting_prep"]);
        assert_eq!(prep_policy(&prep), Some(&prep));
    }

    #[test]
    fn a_cloud_flagged_prep_leaves_a_non_google_meeting_to_the_runner_until_five_minutes_before_and_keeps_google_ones_here() {
        let store = prep_store(true);
        let policy = flagged(&["meeting_prep"]);
        let mut apple = prep_meeting("apple", 20);
        apple.source = MeetingSource::Calendar;
        // Different titles: a brief with the same title and start under another id counts as a peer's
        // (alias_synced_meeting_prep) and would make the other meeting look already prepared.
        apple.title = "Apple sync".into();
        let mut google = prep_meeting("google", 20);
        google.title = "Google sync".into();
        assert_eq!(prep_at(&store, NOW, &[apple.clone(), google], prep_policy(&policy)), 1, "the Google meeting, which the runner never reads");
        assert!(store.get_meeting_prep("google").unwrap().is_some());
        assert!(store.get_meeting_prep("apple").unwrap().is_none(), "left to Whimbrel Cloud");
        assert_eq!(prep_at(&store, NOW + 16 * MIN, &[apple.clone()], prep_policy(&policy)), 1, "four minutes before, nothing synced: made here");
        assert!(store.get_meeting_prep("apple").unwrap().is_some());

        let store = prep_store(true);
        assert_eq!(prep_at(&store, NOW, &[apple], prep_policy(&flagged(&["daily_brief"]))), 1, "not flagged: prepared at lead time as before");
    }

    #[test]
    fn whimbrel_cloud_is_never_the_device_routines_run_on() {
        let mut runner = device("runner", "approved");
        runner.platform = Some("cloud".into());
        assert!(is_cloud_runner(&runner) && !is_cloud_runner(&device("mac", "approved")));
        let devices = [device("me", "approved"), runner];
        assert_eq!(approved_ids(&devices), ids(&["me"]));
        assert_eq!(gate("runner", Some("me"), &approved_ids(&devices)), RunGate::Full, "a choice naming the runner runs everything here");
    }

    #[test]
    fn the_tick_prepares_a_meeting_whose_lead_has_opened_and_not_one_that_is_further_off() {
        let store = prep_store(true);
        assert_eq!(prep(&store, &[prep_meeting("far", 60)], RunGate::Full), 0, "60 min out, lead 30");
        assert!(store.get_meeting_prep("far").unwrap().is_none());
        assert_eq!(prep(&store, &[prep_meeting("near", 20)], RunGate::Full), 1);
        assert!(store.get_meeting_prep("near").unwrap().is_some());
    }

    #[test]
    fn a_secondary_covers_only_in_the_last_ten_minutes() {
        let store = prep_store(true);
        assert_eq!(prep(&store, &[prep_meeting("e", 20)], RunGate::Failover), 0, "the primary has until 10 min before");
        assert_eq!(prep(&store, &[prep_meeting("e", 8)], RunGate::Failover), 1);
    }

    #[test]
    fn off_prepares_nothing_but_still_shows_a_brief_a_peer_made_under_this_pcs_event_id() {
        let store = prep_store(true);
        let peer = memory::prep::MeetingPrepRow {
            event_id: "peer-calendar-id".into(),
            title: "Acme sync".into(),
            start_unix_ms: NOW + 20 * MIN,
            generated_at_unix_ms: NOW - MIN,
            brief_json: "{}".into(),
            provider: "ollama".into(),
            model: "m".into(),
        };
        assert!(store.apply_synced_meeting_prep(&peer).unwrap());
        assert!(store.get_meeting_prep("local-calendar-id").unwrap().is_none());
        assert_eq!(prep(&store, &[prep_meeting("local-calendar-id", 20)], RunGate::Off), 0);
        assert_eq!(store.get_meeting_prep("local-calendar-id").unwrap().expect("aliased").provider, "ollama");
    }

    #[test]
    fn nothing_is_prepared_with_the_routine_off() {
        let store = prep_store(false);
        assert_eq!(prep(&store, &[prep_meeting("e", 20)], RunGate::Full), 0);
    }

    #[test]
    fn todays_events_are_this_local_days_that_are_not_over_soonest_first() {
        let now = local(8, 30, 8);
        let meetings = vec![
            meeting("Standup", local(9, 0, 8), 15),
            meeting("Planning", local(8, 0, 8), 120), // started, still on
            meeting("Yesterday's retro", local(8, 0, 7), 60),
            meeting("Already over", local(7, 0, 8), 30),
            meeting("Tomorrow", local(9, 0, 9), 30),
            meeting("Late", local(23, 30, 8), 20),
        ];
        let titles: Vec<String> = todays_events(&meetings, now).into_iter().map(|e| e.title).collect();
        assert_eq!(titles, ["Planning", "Standup", "Late"]);
    }

    #[test]
    fn a_meeting_that_starts_at_midnight_belongs_to_the_next_day() {
        let now = local(8, 30, 8);
        assert!(todays_events(&[meeting("Midnight", local(0, 0, 9), 30)], now).is_empty());
    }

    #[test]
    fn no_calendar_means_no_events_not_an_error() {
        assert!(todays_events(&[], local(8, 30, 8)).is_empty());
    }

    #[test]
    fn the_event_carries_its_title_and_start() {
        let start = local(9, 0, 8);
        let events = todays_events(&[meeting("Standup", start, 15)], local(8, 30, 8));
        assert_eq!((events[0].title.as_str(), events[0].start_unix_ms), ("Standup", start.timestamp_millis()));
    }

    #[test]
    fn a_schedule_is_two_digit_hours_and_minutes_on_a_24_hour_clock() {
        for (text, want) in [("08:30", "08:30"), (" 17:05 ", "17:05"), ("00:00", "00:00"), ("23:59", "23:59")] {
            assert_eq!(valid_schedule(text).as_deref(), Some(want), "{text}");
        }
        for bad in ["", "8:30", "24:00", "12:60", "12-30", "12:3", "ab:cd", "12:30:00", "+1:30", "1230"] {
            assert_eq!(valid_schedule(bad), None, "{bad:?}");
        }
    }

    #[test]
    fn the_daily_brief_runs_with_nothing_connected_and_meeting_prep_needs_a_calendar() {
        let now = Capabilities::NONE;
        assert_eq!(unavailable(&RoutineTemplate::DailyBrief, now), None);
        for t in [RoutineTemplate::FocusTime, RoutineTemplate::EodRecap, RoutineTemplate::WeeklyDigest, RoutineTemplate::ReplyPriorities, RoutineTemplate::MeetingPrep] {
            assert!(unavailable(&t, now).is_some(), "{t:?} should wait for a later task");
        }
        let everything = Capabilities { approvals: true, calendar: true, gmail_send: true, gmail_mail: true };
        assert_eq!(unavailable(&RoutineTemplate::MeetingPrep, now).as_deref(), Some("Needs a Google Calendar account connected (Settings)."));
        let calendar_only = Capabilities { calendar: true, ..Capabilities::NONE };
        assert_eq!(unavailable(&RoutineTemplate::MeetingPrep, calendar_only), None, "no approvals or Gmail needed");
        for t in [RoutineTemplate::DailyBrief, RoutineTemplate::FocusTime, RoutineTemplate::EodRecap, RoutineTemplate::WeeklyDigest, RoutineTemplate::ReplyPriorities, RoutineTemplate::MeetingPrep] {
            assert_eq!(unavailable(&t, everything), None, "{t:?}");
        }
    }

    fn store() -> memory::Store {
        memory::Store::open_in_memory().unwrap()
    }

    fn connect(store: &memory::Store, connector: &str, email: &str) {
        api::connectors::accounts::add(store, connector, email, 1).unwrap();
    }

    #[test]
    fn with_nothing_connected_the_email_routines_get_no_gmail_and_no_recipient() {
        assert_eq!(tick_inputs(&store()), (false, None));
    }

    #[test]
    fn the_recipient_is_the_default_calendar_account_as_on_the_mac() {
        let s = store();
        connect(&s, "calendar", "me@example.com");
        connect(&s, "calendar", "other@example.com");
        connect(&s, "gmail", "sender@example.com");
        assert_eq!(tick_inputs(&s), (true, Some("me@example.com".to_string())), "mail is for the user, not the account that sends it");
    }

    #[test]
    fn a_gmail_only_user_gets_the_recap_at_their_gmail_address() {
        let s = store();
        connect(&s, "gmail", "me@gmail.com");
        assert_eq!(tick_inputs(&s), (true, Some("me@gmail.com".to_string())));
    }

    #[test]
    fn calendar_without_gmail_is_not_connected_for_sending_even_though_there_is_a_recipient() {
        let s = store();
        connect(&s, "calendar", "me@example.com");
        assert_eq!(tick_inputs(&s), (false, Some("me@example.com".to_string())), "core drafts nothing unless Gmail is connected");
    }

    #[test]
    fn an_address_that_is_not_one_is_never_used_as_a_recipient() {
        let s = store();
        connect(&s, "calendar", "not-an-address");
        connect(&s, "gmail", "me@gmail.com");
        assert_eq!(tick_inputs(&s).1.as_deref(), Some("me@gmail.com"));
    }

    #[test]
    fn what_this_pc_can_do_follows_what_is_connected() {
        let s = store();
        let none = capabilities(&s);
        assert!(none.approvals && !none.calendar && !none.gmail_send && !none.gmail_mail);
        connect(&s, "gmail", "me@gmail.com");
        let sending = capabilities(&s);
        assert!(sending.gmail_send && !sending.calendar);
        assert_eq!(unavailable(&RoutineTemplate::EodRecap, sending), None, "connecting Gmail is what lets the recap routines run");
        assert!(unavailable(&RoutineTemplate::FocusTime, sending).unwrap().contains("Calendar"), "and does nothing for Focus Time");
    }

    // --- which device runs routines: the Mac's RoutineHostTests table ---------------------------------

    fn ids(list: &[&str]) -> HashSet<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn an_unset_primary_means_every_device_runs_everything() {
        for primary in ["", "  ", "\t\n"] {
            assert_eq!(gate(primary, Some("me"), &ids(&["me", "other"])), RunGate::Full, "{primary:?}");
        }
    }

    #[test]
    fn the_chosen_device_runs_everything_and_another_approved_device_stands_by() {
        assert_eq!(gate("me", Some("me"), &ids(&["me", "other"])), RunGate::Full);
        assert_eq!(gate("other", Some("me"), &ids(&["me", "other"])), RunGate::Failover);
    }

    #[test]
    fn a_revoked_or_unknown_primary_never_stops_routines() {
        assert_eq!(gate("gone", Some("me"), &ids(&["me"])), RunGate::Full, "revoked or unknown behaves as unset");
    }

    #[test]
    fn the_fallback_device_id_is_never_treated_as_another_device() {
        assert_eq!(gate("other", Some("spike-device"), &ids(&["other"])), RunGate::Full);
    }

    #[test]
    fn a_pc_with_no_identity_runs_everything_because_it_cannot_tell_who_it_is() {
        assert_eq!(gate("other", None, &ids(&["other"])), RunGate::Full);
    }

    #[test]
    fn until_the_approved_list_loads_this_pc_waits_as_a_failover() {
        assert_eq!(gate("other", Some("me"), &ids(&[])), RunGate::Failover, "no fetch yet, or an offline launch");
    }

    #[test]
    fn the_unloaded_list_does_not_hold_back_the_primary_or_an_unset_choice() {
        assert_eq!(gate("me", Some("me"), &ids(&[])), RunGate::Full);
        assert_eq!(gate("", Some("me"), &ids(&[])), RunGate::Full);
        assert_eq!(gate("other", None, &ids(&[])), RunGate::Full);
        assert_eq!(gate("other", Some("spike-device"), &ids(&[])), RunGate::Full);
    }

    #[test]
    fn the_choice_is_compared_without_surrounding_whitespace() {
        assert_eq!(gate("  other\n", Some("me"), &ids(&["me", "other"])), RunGate::Failover);
    }

    #[test]
    fn the_profile_job_reads_the_choice_each_time_it_asks() {
        let dir = std::env::temp_dir().join(format!("whimbrel-gate-now-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let settings = Mutex::new(SettingsFile::load(&dir.join("settings.json")));
        let approved: ApprovedDevices = Arc::new(|| ids(&["me", "mac"]));
        assert_eq!(gate_now(&settings, Some("me"), &approved), RunGate::Full, "no choice yet");
        settings.lock().unwrap().set_primary_device_id("mac");
        assert_eq!(gate_now(&settings, Some("me"), &approved), RunGate::Failover, "another approved device is primary");
        settings.lock().unwrap().set_primary_device_id("me");
        assert_eq!(gate_now(&settings, Some("me"), &approved), RunGate::Full, "this PC chosen");
        settings.lock().unwrap().set_primary_device_id("");
        assert_eq!(gate_now(&settings, Some("me"), &approved), RunGate::Full, "back to any device");
        settings.lock().unwrap().set_primary_device_id("mac");
        let unloaded: ApprovedDevices = Arc::new(|| ids(&[]));
        assert_eq!(gate_now(&settings, Some("me"), &unloaded), RunGate::Failover, "the list hasn't loaded");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn nothing_here_ever_turns_routines_off() {
        for (primary, own, approved) in [("", Some("me"), vec![]), ("me", Some("me"), vec!["me"]), ("other", Some("me"), vec!["other"]), ("x", None, vec![])] {
            assert_ne!(gate(primary, own, &ids(&approved)), RunGate::Off);
        }
    }

    fn device(public_key: &str, status: &str) -> DeviceView {
        DeviceView {
            id: format!("id-{public_key}"),
            public_key: public_key.into(),
            name: None,
            platform: None,
            status: status.into(),
            this_device: false,
            enrolled_at_unix_ms: 0,
            last_seen_unix_ms: None,
            comparison_code: None,
        }
    }

    #[test]
    fn only_approved_devices_count_and_they_are_identified_by_public_key() {
        let devices = [device("key-a", "approved"), device("key-b", "pending"), device("key-c", "revoked"), device("key-d", "approved")];
        assert_eq!(approved_ids(&devices), ids(&["key-a", "key-d"]));
        assert!(approved_ids(&[]).is_empty());
    }

    #[test]
    fn a_choice_naming_a_revoked_device_runs_everything_end_to_end() {
        let devices = [device("me", "approved"), device("old", "revoked")];
        assert_eq!(gate("old", Some("me"), &approved_ids(&devices)), RunGate::Full);
        let devices = [device("me", "approved"), device("mac", "approved")];
        assert_eq!(gate("mac", Some("me"), &approved_ids(&devices)), RunGate::Failover);
    }

    // --- #1274: a check that can't run routines says why ---------------------------------------

    fn check(slot: &mut Option<TickProblem>, kind: Option<TickProblemKind>, at: i64) -> bool {
        advance(slot, kind, at)
    }

    #[test]
    fn one_paused_check_shows_nothing_and_the_second_shows_the_first_checks_time() {
        let mut slot = None;
        assert!(check(&mut slot, Some(TickProblemKind::Paused), 1_000), "the pause starting is logged");
        assert!(!slot.unwrap().is_shown());
        assert!(!check(&mut slot, Some(TickProblemKind::Paused), 61_000), "the same pause is not logged again");
        let shown = slot.filter(TickProblem::is_shown).expect("the second paused check in a row shows");
        assert_eq!(shown.since_unix_ms, 1_000);
        check(&mut slot, Some(TickProblemKind::Paused), 121_000);
        assert_eq!(slot.unwrap().since_unix_ms, 1_000);
        assert_eq!(slot.unwrap().checks, 2);
    }

    #[test]
    fn a_check_that_runs_clears_the_note_and_resets_the_count() {
        let mut slot = None;
        check(&mut slot, Some(TickProblemKind::Paused), 1_000);
        assert!(check(&mut slot, None, 61_000), "running again is logged");
        assert_eq!(slot, None);
        check(&mut slot, Some(TickProblemKind::Paused), 121_000);
        assert!(!slot.unwrap().is_shown(), "a new pause starts its count again");
        assert_eq!(slot.unwrap().since_unix_ms, 121_000);
    }

    #[test]
    fn a_failed_check_and_a_missing_database_show_at_once() {
        for kind in [TickProblemKind::Failed, TickProblemKind::NoStore] {
            let mut slot = None;
            check(&mut slot, Some(kind), 5_000);
            assert!(slot.unwrap().is_shown());
            assert_eq!(slot.unwrap().since_unix_ms, 5_000);
        }
    }

    #[test]
    fn a_different_problem_restarts_the_time() {
        let mut slot = None;
        check(&mut slot, Some(TickProblemKind::Failed), 1_000);
        assert!(check(&mut slot, Some(TickProblemKind::Paused), 61_000));
        assert_eq!(slot.unwrap().since_unix_ms, 61_000);
        assert!(!slot.unwrap().is_shown());
    }

    // --- #1273: why a due routine was skipped ---------------------------------------------------

    fn skip(id: i64, reason: api::routine_runs::SkipReason) -> api::routine_runs::Skip {
        api::routine_runs::Skip { routine_id: id, reason }
    }

    #[test]
    fn skips_last_until_a_check_no_longer_skips_the_routine() {
        use api::routine_runs::SkipReason;
        let spend = SkipReason::SpendCap { reset_at_unix_ms: 9_000 };
        let first = next_skips(&BTreeMap::new(), Some(&[skip(1, spend.clone())][..]), 1_000);
        assert_eq!(first.get(&1), Some(&SkipNote { reason: spend, since_unix_ms: 1_000 }));
        let budget = SkipReason::BudgetSpent { provider: "openai".into() };
        let second = next_skips(&first, Some(&[skip(1, budget.clone())][..]), 61_000);
        assert_eq!(second.get(&1), Some(&SkipNote { reason: budget, since_unix_ms: 1_000 }), "the latest reason, since the first skip");
        assert_eq!(next_skips(&second, None, 121_000), second, "a check that waited, failed or paused says nothing new");
        assert!(next_skips(&second, Some(&[][..]), 121_000).is_empty(), "a check that no longer skips it clears it");
    }

    #[test]
    fn an_error_becomes_one_short_line() {
        assert_eq!(one_line("database is locked\nmore").as_deref(), Some("database is locked"));
        assert_eq!(one_line("  \n").as_deref(), None);
        assert_eq!(one_line(&"x".repeat(400)).map(|l| l.chars().count()), Some(300));
    }

    #[test]
    fn only_a_failed_meeting_prep_makes_a_finished_check_a_problem() {
        assert_eq!(finished_check_problem(false), None);
        assert_eq!(finished_check_problem(true), Some(TickProblemKind::Failed));
    }

    #[test]
    fn each_later_task_opens_exactly_what_it_delivers() {
        let approvals = Capabilities { approvals: true, ..Capabilities::NONE };
        assert!(unavailable(&RoutineTemplate::FocusTime, approvals).unwrap().contains("Calendar"), "approvals alone are not enough: the event needs a Calendar");
        let with_calendar = Capabilities { calendar: true, ..approvals };
        assert_eq!(unavailable(&RoutineTemplate::FocusTime, with_calendar), None);
        let approvals = with_calendar;
        assert!(unavailable(&RoutineTemplate::EodRecap, approvals).unwrap().contains("Gmail"));
        let sending = Capabilities { gmail_send: true, ..approvals };
        assert_eq!(unavailable(&RoutineTemplate::EodRecap, sending), None);
        assert_eq!(unavailable(&RoutineTemplate::WeeklyDigest, sending), None);
        assert!(unavailable(&RoutineTemplate::ReplyPriorities, sending).is_some(), "ranking needs mail, not just sending");
        assert_eq!(unavailable(&RoutineTemplate::ReplyPriorities, Capabilities { gmail_mail: true, ..sending }), None);
    }
}
