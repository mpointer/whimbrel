//! FR-RTN-1..4: routine scheduling and execution. `is_due` is timezone-correct
//! (`chrono::Local`, not `chrono::Utc`) — a routine's `schedule_hhmm` is meant as the
//! user's own local wall-clock time ("8:30 daily brief"), and this crate is the one
//! place that timezone-sensitive comparison happens; every other layer (Store,
//! whimbrel_routines_tick) deals only in already-computed UTC millisecond bounds, the
//! same convention `Store::timeline_range` already uses.

use chrono::{DateTime, Datelike, Local, NaiveDate, NaiveTime, Timelike, Weekday};
use memory::{l10n, Routine};

/// `WeeklyDigest` fires on this local weekday only -- no per-routine day-of-week config
/// exists (or is planned; see this crate's existing FocusTime day-of-week deferral), so
/// this is the one fixed day, matching a Sunday "week in review" cadence.
const WEEKLY_DIGEST_WEEKDAY: Weekday = Weekday::Sun;

/// True if `routine` is enabled, its `schedule_hhmm` wall-clock time has already passed
/// for `now` (in `now`'s own local timezone), it hasn't already run on `now`'s local
/// calendar date, and -- for `WeeklyDigest` only -- `now` falls on
/// `WEEKLY_DIGEST_WEEKDAY`. `last_run_local_date` is the caller's job to compute (from
/// the routine's most recent `RoutineRun.ran_at_unix_ms`, converted to a local date) —
/// keeping this function pure and trivially testable across timezone/date-boundary
/// cases without a live clock or a `Store`.
///
/// Every check except `enabled` is skipped when the `WHIMBREL_DEBUG_FORCE_ROUTINES_DUE`
/// env var is set -- a manual-test escape hatch for firing an enabled routine on demand
/// (e.g. to see a real WeeklyDigest/EodRecap email without waiting for its real
/// schedule/weekday) that has zero effect on a normal Finder/Dock launch, which doesn't
/// inherit a Terminal's env vars.
pub fn is_due(
    routine: &Routine,
    now: DateTime<Local>,
    last_run_local_date: Option<NaiveDate>,
) -> bool {
    is_due_inner(
        routine,
        now,
        last_run_local_date,
        std::env::var_os("WHIMBREL_DEBUG_FORCE_ROUTINES_DUE").is_some(),
    )
}

fn is_due_inner(
    routine: &Routine,
    now: DateTime<Local>,
    last_run_local_date: Option<NaiveDate>,
    force_due: bool,
) -> bool {
    if !routine.enabled {
        return false;
    }
    if force_due {
        return true;
    }
    if last_run_local_date == Some(now.date_naive()) {
        return false;
    }
    if routine.template == memory::RoutineTemplate::WeeklyDigest
        && now.weekday() != WEEKLY_DIGEST_WEEKDAY
    {
        return false;
    }
    if routine.template == memory::RoutineTemplate::Custom && !custom_day_matches(routine, now) {
        return false;
    }
    let Some((hour, minute)) = parse_hhmm(&routine.schedule_hhmm) else {
        return false;
    };
    now.hour() > hour || (now.hour() == hour && now.minute() >= minute)
}

/// Whether a custom routine's cadence runs on `now`'s local weekday. An after-meeting routine is never
/// due by the clock (the tick runs it per meeting), and a custom routine without its part never runs.
fn custom_day_matches(routine: &Routine, now: DateTime<Local>) -> bool {
    use memory::custom_routine::CustomCadence;
    let today = now.weekday().number_from_monday() as u8;
    match routine.custom.as_ref().map(|c| &c.cadence) {
        Some(CustomCadence::Daily) => true,
        Some(CustomCadence::Weekdays { days }) => days.contains(&today),
        Some(CustomCadence::Weekly { day }) => *day == today,
        Some(CustomCadence::AfterMeeting) | None => false,
    }
}

/// The earliest local hour a catch-up recap for yesterday is made: a machine that wakes for a
/// background task at 03:00 does not send a recap then.
pub const EOD_CATCH_UP_EARLIEST_HOUR: u32 = 6;

/// The local day an EOD Recap should be made up for now, if any: yesterday, when this routine is
/// enabled, its scheduled time passed while no recap was made for that day (the Mac was asleep or the
/// app was not running at 17:30), and today's own time has not come yet. `None` otherwise:
///
/// * only the most recent missed day, never an older one (a recap three days late is not sent);
/// * never a day that already has a recap, from this device or another (`settled_on` answers true for
///   a day with any run of the routine dated that local day, synced runs included, and for a day
///   with nothing to recap);
/// * not when today's scheduled time has passed: today's own recap is due then and is the most
///   recent day;
/// * not for a routine that has never run (a newly enabled routine has no missed day), and not before
///   [`EOD_CATCH_UP_EARLIEST_HOUR`].
///
/// A same-day miss (the app starts at 18:10 for a 17:30 schedule) is [`is_due`]'s, not this function's.
/// Pure: the caller supplies `has_run_before` and `settled_on`.
pub fn eod_catch_up_day(
    routine: &Routine,
    now: DateTime<Local>,
    has_run_before: bool,
    settled_on: impl Fn(NaiveDate) -> bool,
) -> Option<NaiveDate> {
    if !routine.enabled || routine.template != memory::RoutineTemplate::EodRecap || !has_run_before {
        return None;
    }
    let (hour, minute) = parse_hhmm(&routine.schedule_hhmm)?;
    let today_due = now.hour() > hour || (now.hour() == hour && now.minute() >= minute);
    if today_due || now.hour() < EOD_CATCH_UP_EARLIEST_HOUR {
        return None;
    }
    let yesterday = now.date_naive().pred_opt()?;
    (!settled_on(yesterday)).then_some(yesterday)
}

/// The UTC-millisecond instant of `day` at `schedule_hhmm` local time, `None` for a malformed
/// schedule or a time that does not exist that day (a DST gap).
pub fn scheduled_start_on_day_ms(day: NaiveDate, schedule_hhmm: &str, tz: &Local) -> Option<i64> {
    use chrono::TimeZone;
    let (hour, minute) = parse_hhmm(schedule_hhmm)?;
    tz.from_local_datetime(&day.and_hms_opt(hour, minute, 0)?).earliest().map(|dt| dt.timestamp_millis())
}

/// The UTC-millisecond bounds of local calendar `day` (its midnight to the next midnight), or `None`
/// when a midnight does not exist locally (a DST gap at 00:00). A day's recap reads exactly these.
pub fn local_day_bounds_ms(day: NaiveDate, tz: &Local) -> Option<(i64, i64)> {
    use chrono::TimeZone;
    let start = tz.from_local_datetime(&day.and_hms_opt(0, 0, 0)?).earliest()?.timestamp_millis();
    let end = tz.from_local_datetime(&day.succ_opt()?.and_hms_opt(0, 0, 0)?).earliest()?.timestamp_millis();
    Some((start, end))
}

/// The UTC-millisecond instant of `now`'s own local calendar date at `schedule_hhmm`'s
/// wall-clock time -- i.e. "when this routine was scheduled to run today", which is not
/// the same as when the tick that noticed it actually fired.
///
/// Focus Time needs this because its drafted calendar block must describe the block the
/// user actually asked for ("09:00 Focus Time" -> a 09:00 block), not wherever the 60s
/// heartbeat happened to land, and certainly not wherever the clock has moved to by the
/// time the user gets around to approving the draft. Returns `None` for a malformed
/// `schedule_hhmm` (the same input `is_due` rejects) or a wall-clock time that doesn't
/// exist locally on this date, e.g. inside a DST spring-forward gap -- the caller
/// decides the fallback.
pub fn scheduled_start_unix_ms(schedule_hhmm: &str, now: DateTime<Local>) -> Option<i64> {
    use chrono::TimeZone;
    let (hour, minute) = parse_hhmm(schedule_hhmm)?;
    now.date_naive()
        .and_hms_opt(hour, minute, 0)
        .and_then(|naive| now.timezone().from_local_datetime(&naive).single())
        .map(|dt| dt.timestamp_millis())
}

/// How long past its scheduled time a routine must still be undone before a non-primary device
/// may stand in for the primary (docs/superpowers/specs/2026-10-12-routines-safety-net-design.md).
pub const FAILOVER_GRACE_MS: i64 = 3 * 60 * 60 * 1000;

/// Whether a device that is not the chosen primary may run `routine` now. Only the read-only
/// templates qualify, and only once `FAILOVER_GRACE_MS` has passed since today's scheduled time.
/// Callers have already checked `is_due`, which also keeps a routine the primary ran today
/// (a synced run) from being run again. A routine scheduled so late that scheduled time plus the
/// grace falls after midnight never qualifies: the next day is a new day.
pub fn failover_eligible(routine: &Routine, now_unix_ms: i64, now_local: DateTime<Local>) -> bool {
    matches!(
        routine.template,
        memory::RoutineTemplate::DailyBrief | memory::RoutineTemplate::ReplyPriorities
    ) && scheduled_start_unix_ms(&routine.schedule_hhmm, now_local)
        .is_some_and(|start| now_unix_ms >= start + FAILOVER_GRACE_MS)
}

/// Whether `t` may run on the cloud runner: only the read-only templates. Reply priorities ranks
/// Gmail threads (Limited Use data, and the runner has no connectors); focus time and the away
/// follow-up draft write actions.
pub fn cloud_eligible(t: &memory::RoutineTemplate) -> bool {
    matches!(
        t,
        memory::RoutineTemplate::DailyBrief
            | memory::RoutineTemplate::EodRecap
            | memory::RoutineTemplate::WeeklyDigest
            | memory::RoutineTemplate::MeetingPrep
    )
}

/// The rows every cloud routine needs to apply client exclusions on the runner: the seed topic
/// (the client's names, aliases and its exclude-from-hosted setting) and the verdicts that file an
/// item under it. Tombstones and markers are always pulled and are not listed.
const EXCLUSION_ROWS: [&str; 2] = [memory::OUTBOX_ROW_TYPE_TOPIC_SEED, memory::OUTBOX_ROW_TYPE_TOPIC_VERDICT];

/// No grant lists captures: a capture is a client's only through its screen-activity episode, and
/// episodes do not sync, so the runner could not leave an excluded client's capture out of a hosted
/// prompt. The runner pulls exactly these lists.
const DAILY_BRIEF_GRANT: &[&str] = &[
    "meeting",
    "items:calendar_event",
    "items:transcript",
    "routine_run",
    EXCLUSION_ROWS[0],
    EXCLUSION_ROWS[1],
];
/// The EOD recap and weekly digest read the same window material as the brief, without today's
/// calendar (the brief's "what's on today" line is the only reader of it).
const RECAP_GRANT: &[&str] =
    &["meeting", "items:transcript", "routine_run", EXCLUSION_ROWS[0], EXCLUSION_ROWS[1]];
/// Meeting prep: the upcoming event, the earlier meetings with its attendees and their lines
/// (`Store::gather_prep_context`), and the briefs already written.
const MEETING_PREP_GRANT: &[&str] = &[
    "meeting",
    "items:calendar_event",
    "items:transcript",
    "meeting_prep",
    "routine_run",
    EXCLUSION_ROWS[0],
    EXCLUSION_ROWS[1],
];

/// The pull allowlist (`sync_engine::PullOptions::row_type_allowlist` syntax: a row type, or
/// `items:<kind>`) the runner needs to run `t`. Empty for a template that is not
/// [`cloud_eligible`].
pub fn grant_for(t: &memory::RoutineTemplate) -> &'static [&'static str] {
    match t {
        memory::RoutineTemplate::DailyBrief => DAILY_BRIEF_GRANT,
        memory::RoutineTemplate::EodRecap | memory::RoutineTemplate::WeeklyDigest => RECAP_GRANT,
        memory::RoutineTemplate::MeetingPrep => MEETING_PREP_GRANT,
        // A custom routine never runs on the cloud runner in this version (owner decision 6).
        memory::RoutineTemplate::FocusTime
        | memory::RoutineTemplate::ReplyPriorities
        | memory::RoutineTemplate::AwayFollowUp
        | memory::RoutineTemplate::Custom => &[],
    }
}

/// A grant entry in plain words; the two client rows share one phrase.
fn grant_words(entry: &str) -> &'static str {
    match entry {
        "meeting" => "meetings",
        "items:calendar_event" => "calendar events",
        "items:transcript" => "transcripts",
        "meeting_prep" => "meeting briefs",
        "routine_run" => "past routine results",
        _ => "client settings",
    }
}

/// What `t`'s grant reads, as a plain-words list ("meetings, transcripts and client settings"), for
/// the toggle's "can read your <list>". Empty for a template that is not [`cloud_eligible`].
pub fn grant_list(t: &memory::RoutineTemplate) -> String {
    let mut words: Vec<&str> = Vec::new();
    for entry in grant_for(t) {
        let w = grant_words(entry);
        if !words.contains(&w) {
            words.push(w);
        }
    }
    let Some((last, rest)) = words.split_last() else {
        return String::new();
    };
    if rest.is_empty() {
        (*last).to_string()
    } else {
        format!("{} and {}", rest.join(", "), last)
    }
}

/// What the cloud toggle for `t` says it reads, in plain words. Empty for a template that is not
/// [`cloud_eligible`].
pub fn grant_sentence(t: &memory::RoutineTemplate) -> String {
    let list = grant_list(t);
    if list.is_empty() {
        return String::new();
    }
    let sentence = format!("Reads your {list} for this routine only, and deletes them when the run ends.");
    if grant_for(t).contains(&"items:calendar_event") {
        format!("{sentence} {GOOGLE_CALENDAR_LIMIT}")
    } else {
        sentence
    }
}

/// What [`grant_sentence`] adds for a routine that reads calendar events: the runner applies only events
/// whose source is known and is not the Google Calendar connection (Limited Use, until Google
/// verification). A Google calendar added to the computer's own Calendar app syncs as that app's events,
/// so the runner does read those, and the sentence says so.
pub const GOOGLE_CALENDAR_LIMIT: &str =
    "Events from your Google Calendar connection are not read by the cloud. Calendars added to your computer's Calendar app are.";

/// When the runner should start so a run is ready by `ready_by_hhmm` on `now_local`'s date: that
/// time minus the run's p95 duration and a safety margin (negative values count as zero). `None`
/// for a malformed time or one that does not exist locally that day.
pub fn ready_by_start_ms(ready_by_hhmm: &str, now_local: DateTime<Local>, p95_run_ms: i64, margin_ms: i64) -> Option<i64> {
    scheduled_start_unix_ms(ready_by_hhmm, now_local).map(|ready| ready - p95_run_ms.max(0) - margin_ms.max(0))
}

fn parse_hhmm(s: &str) -> Option<(u32, u32)> {
    let t = NaiveTime::parse_from_str(s, "%H:%M").ok()?;
    Some((t.hour(), t.minute()))
}

use serde::Serialize;

/// One calendar event, minimal — just enough for "what's on today" framing in the
/// brief. Swift supplies these (EventKit isn't reachable from Rust) via
/// `whimbrel_routines_tick`'s `today_events_json` parameter.
#[derive(Debug, Clone, Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CalendarEventSummary {
    /// The event's calendar id, when the shell sends it: client exclusion leaves a client's
    /// event out of the brief by it, whatever its title or start (X6 fix round 3, R9).
    #[serde(default)]
    pub id: Option<String>,
    pub title: String,
    pub start_unix_ms: i64,
}

/// The full structured payload persisted as `RoutineRun.output_json` — richer than
/// `output_summary` (which is just the short notification/inbox-preview text).
#[derive(Debug, Clone, Serialize)]
struct DailyBriefOutput {
    digest_summary: String,
    open_loops: Vec<String>,
    today_events: Vec<CalendarEventSummary>,
}

/// A `run_daily_brief` call's outcome: the row ready to persist (routine_id left as `0`
/// — see this task's test comment) plus the real token usage for the caller to log via
/// `core/ffi`'s existing `log_usage_for` (mirroring every other governed LLM call).
pub struct RoutineRunOutcome {
    pub new_run: memory::NewRoutineRun,
    pub token_usage: llm::TokenUsage,
    /// What the run was built from ([`memory::topics::exclusion::input_ref`]): the retrieved items
    /// and today's events. An event with no calendar id records an input that is never clean.
    pub input_refs: Vec<String>,
}

/// FR-RTN-2's own example: yesterday's timeline digest + today's calendar → one
/// synthesized brief. Reuses `llm::generate_daily_digest_from_context` verbatim
/// (already short-circuits to a no-LLM-call placeholder on an empty day) rather than
/// duplicating its prompt-building logic.
pub fn run_daily_brief(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    yesterday_start_unix_ms: i64,
    yesterday_end_unix_ms: i64,
    today_events: &[CalendarEventSummary],
    ran_at_unix_ms: i64,
    custom_instructions: &str,
    lang: &str,
) -> Result<RoutineRunOutcome, llm::LlmError> {
    run_daily_brief_with(store, llm_client, filter, yesterday_start_unix_ms, yesterday_end_unix_ms, today_events, ran_at_unix_ms, custom_instructions, lang, false, llm::recap_context::RECAP_MAX_BUDGET_TOKENS)
}

/// [`run_daily_brief`] with Limited Use stated: `allow_google_data` is whether `llm_client`'s link
/// may receive Gmail and Google Calendar text (`llm::limited_use`); when it may not, Gmail
/// threads are left out of the context. [`run_daily_brief`] leaves them out. `budget_tokens` is how
/// much input the brief may spend ([`llm::recap_context::recap_budget_tokens`] of the link that will
/// write it).
///
/// Yesterday is read as a whole, like the End-of-day recap: every meeting first, then a sample of the
/// screen spread over its hours ([`llm::recap_context`]), not the newest items of the window.
#[allow(clippy::too_many_arguments)]
pub fn run_daily_brief_with(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    yesterday_start_unix_ms: i64,
    yesterday_end_unix_ms: i64,
    today_events: &[CalendarEventSummary],
    ran_at_unix_ms: i64,
    custom_instructions: &str,
    lang: &str,
    allow_google_data: bool,
    budget_tokens: usize,
) -> Result<RoutineRunOutcome, llm::LlmError> {
    let plan = llm::recap_context::RecapPlan::day(yesterday_start_unix_ms, yesterday_end_unix_ms, budget_tokens);
    let items = llm::recap_context::gather_recap_context(store, &plan, filter);
    let items = llm::limited_use::filter_context_in(store, &items, allow_google_data);
    let digest = llm::generate_day_digest_from_context(
        llm_client,
        &items,
        custom_instructions,
        yesterday_start_unix_ms,
        lang,
        llm::DayLog::Yesterday,
    )?;

    let events_line = if today_events.is_empty() {
        l10n::text(lang, l10n::keys::NO_EVENTS_TODAY, &[])
    } else {
        let titles: Vec<&str> = today_events.iter().map(|e| e.title.as_str()).collect();
        l10n::text(lang, l10n::keys::TODAY_EVENTS, &[("titles", &titles.join(", "))])
    };
    let output_summary = format!("{} {}", digest.summary, events_line);

    let output = DailyBriefOutput {
        digest_summary: digest.summary,
        open_loops: digest.open_loops,
        today_events: today_events.to_vec(),
    };
    let output_json = serde_json::to_string(&output).unwrap_or_else(|_| "{}".to_string());
    let input_refs = items
        .iter()
        .map(llm::exclusion::input_ref_of)
        .chain(today_events.iter().map(|e| memory::topics::exclusion::input_ref("event", e.id.as_deref().unwrap_or_default())))
        .collect();

    Ok(RoutineRunOutcome {
        input_refs,
        new_run: memory::NewRoutineRun {
            routine_id: 0,
            ran_at_unix_ms,
            status: memory::RunStatus::Success,
            output_summary,
            output_json,
        },
        token_usage: digest.token_usage,
    })
}

/// A calendar event a custom routine may read, with whether it came from Google Calendar (Limited Use).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomEvent {
    pub id: Option<String>,
    pub title: String,
    pub start_unix_ms: i64,
    pub google: bool,
}

/// What one custom routine run reads: the person's part, the window, the calendar events (already
/// without an excluded client's), and the one meeting of an after-meeting run.
pub struct CustomRunInput<'a> {
    pub custom: &'a memory::custom_routine::CustomRoutine,
    pub window_start_unix_ms: i64,
    pub window_end_unix_ms: i64,
    pub events: &'a [CustomEvent],
    pub meeting_id: Option<i64>,
    /// The person's profile and language line ([`llm::profile::compose_instructions`] of no custom text).
    pub extra_instructions: &'a str,
}

/// A custom routine run's outcome: the row to persist (routine_id left as `0`), a proposed Gmail
/// draft as a pending write action, the token usage and what the run was built from.
pub struct CustomRunOutcome {
    pub new_run: memory::NewRoutineRun,
    pub draft: Option<memory::NewPendingRoutineRun>,
    pub token_usage: llm::TokenUsage,
    pub input_refs: Vec<String>,
}

/// The recap reader's switches for a custom routine's sources. Calendar events are passed separately.
pub fn recap_sources_for(custom: &memory::custom_routine::CustomRoutine, after_meeting: bool) -> llm::recap_context::RecapSources {
    use memory::custom_routine::CustomSource as S;
    let mut s = llm::recap_context::RecapSources {
        meetings: custom.reads(S::Meetings),
        transcripts: custom.reads(S::Transcripts),
        screen: custom.reads(S::CapturedNotes),
        threads: custom.reads(S::Gmail),
        routine_runs: custom.reads(S::RoutineResults),
    };
    if after_meeting {
        // "After each meeting" reads that meeting only.
        s.screen = false;
        s.threads = false;
        s.routine_runs = false;
    }
    s
}

/// Runs a custom routine once. Only the chosen sources are read: an unchosen one is never queried.
/// Every item passes `filter` (a chain that can reach a hosted model gets no excluded client's
/// material), and unless `allow_google_data` Gmail threads and Google Calendar events are left out
/// (`llm::limited_use`). The run's `output_json` lists the sources it used.
pub fn run_custom_with(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    input: &CustomRunInput,
    ran_at_unix_ms: i64,
    lang: &str,
    allow_google_data: bool,
    budget_tokens: usize,
) -> Result<CustomRunOutcome, llm::LlmError> {
    use memory::custom_routine::CustomSource as S;
    let custom = input.custom;
    let after_meeting = input.meeting_id.is_some();
    let mut plan = llm::recap_context::RecapPlan::day(input.window_start_unix_ms, input.window_end_unix_ms, budget_tokens);
    if input.window_end_unix_ms - input.window_start_unix_ms > 36 * 60 * 60 * 1000 {
        plan = llm::recap_context::RecapPlan::week(input.window_start_unix_ms, input.window_end_unix_ms, budget_tokens);
    }
    plan.sources = recap_sources_for(custom, after_meeting);
    plan.only_meetings = input.meeting_id.map(|id| vec![id]);
    let reads_anything = plan.sources != llm::recap_context::RecapSources::NONE;
    let items = if reads_anything { llm::recap_context::gather_recap_context(store, &plan, filter) } else { Vec::new() };
    let items = llm::limited_use::filter_context_in(store, &items, allow_google_data);
    let events: Vec<&CustomEvent> = if custom.reads(S::Calendar) && !after_meeting {
        input.events.iter().filter(|e| allow_google_data || !e.google).collect()
    } else {
        Vec::new()
    };
    let prompt_events: Vec<llm::PromptEvent> =
        events.iter().map(|e| llm::PromptEvent { title: e.title.clone(), start_unix_ms: e.start_unix_ms }).collect();
    let out = llm::generate_custom_routine(
        llm_client,
        &items,
        &prompt_events,
        &custom.instructions,
        input.extra_instructions,
        input.window_start_unix_ms,
        input.window_end_unix_ms,
        custom.propose_gmail_draft,
        lang,
    )?;
    let used: Vec<S> = custom
        .sources
        .iter()
        .copied()
        .filter(|s| !after_meeting || matches!(s, S::Meetings | S::Transcripts))
        .collect();
    let output_json = serde_json::json!({
        "result": out.text,
        "sources": used,
        "window": { "start_unix_ms": input.window_start_unix_ms, "end_unix_ms": input.window_end_unix_ms },
        "meeting_id": input.meeting_id,
    })
    .to_string();
    let draft = out.draft.map(|d| {
        let action = agent::PendingWriteAction::create_gmail_draft(&d.to, &d.subject, &d.body);
        memory::NewPendingRoutineRun {
            routine_id: 0,
            ran_at_unix_ms,
            output_summary: action.description,
            pending_action_json: action.payload_json,
        }
    });
    let input_refs = items
        .iter()
        .map(llm::exclusion::input_ref_of)
        .chain(events.iter().map(|e| memory::topics::exclusion::input_ref("event", e.id.as_deref().unwrap_or_default())))
        .collect();
    Ok(CustomRunOutcome {
        new_run: memory::NewRoutineRun {
            routine_id: 0,
            ran_at_unix_ms,
            status: memory::RunStatus::Success,
            output_summary: out.text,
            output_json,
        },
        draft,
        token_usage: out.token_usage,
        input_refs,
    })
}

/// Deterministic — no LLM call, no `Store` access. Focus Time exists specifically to
/// exercise the Calendar write path with the simplest possible real draft. Scoped to
/// a plain daily recurring block for this pass (see this plan's Global Constraints
/// for why day-of-week recurrence is deferred).
pub fn build_focus_time_draft(
    block_start_unix_ms: i64,
    block_end_unix_ms: i64,
    ran_at_unix_ms: i64,
) -> memory::NewPendingRoutineRun {
    let action = agent::PendingWriteAction::create_calendar_event(
        "Focus Time",
        block_start_unix_ms,
        block_end_unix_ms,
    );
    memory::NewPendingRoutineRun {
        routine_id: 0, // caller (core/ffi) fills in the real routine_id before persisting -- same convention as run_daily_brief's NewRoutineRun
        ran_at_unix_ms,
        output_summary: action.description,
        pending_action_json: action.payload_json,
    }
}

/// FR-RTN-4's end-of-day recap. Reuses `llm::generate_daily_digest_from_context`
/// exactly like `run_daily_brief` does, but over *today's* activity (not
/// yesterday's) -- the caller (core/ffi) computes today's own UTC-ms bounds the same way it already
/// computes yesterday's for the daily brief. When `gmail_connected` is true and a
/// `recipient_email` is supplied, additionally drafts an email delivery of the same
/// recap -- this is the write action Phase B's approval gate exists to protect;
/// notification/inbox delivery of the recap itself is unconditional and ungated,
/// matching every other routine's delivery in this app.
pub struct EodRecapOutcome {
    pub new_run: memory::NewRoutineRun,
    pub token_usage: llm::TokenUsage,
    pub email_draft: Option<memory::NewPendingRoutineRun>,
    /// What the run was built from ([`memory::topics::exclusion::input_ref`]).
    pub input_refs: Vec<String>,
}

pub fn run_eod_recap(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    today_start_unix_ms: i64,
    today_end_unix_ms: i64,
    ran_at_unix_ms: i64,
    gmail_connected: bool,
    recipient_email: Option<&str>,
    custom_instructions: &str,
    lang: &str,
) -> Result<EodRecapOutcome, llm::LlmError> {
    run_eod_recap_with(store, llm_client, filter, today_start_unix_ms, today_end_unix_ms, ran_at_unix_ms, gmail_connected, recipient_email, custom_instructions, lang, false, llm::recap_context::RECAP_MAX_BUDGET_TOKENS)
}

/// [`run_eod_recap`] with Limited Use stated: `allow_google_data` is whether `llm_client`'s link
/// may receive Gmail and Google Calendar text (`llm::limited_use`); when it may not, Gmail
/// threads are left out of the context. [`run_eod_recap`] leaves them out. `budget_tokens` is how
/// much input the recap may spend ([`llm::recap_context::recap_budget_tokens`] of the link that
/// will write it).
///
/// The context is the whole window, not the newest items: every meeting first, then a sample of
/// the screen spread over its hours ([`llm::recap_context`]).
#[allow(clippy::too_many_arguments)]
pub fn run_eod_recap_with(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    today_start_unix_ms: i64,
    today_end_unix_ms: i64,
    ran_at_unix_ms: i64,
    gmail_connected: bool,
    recipient_email: Option<&str>,
    custom_instructions: &str,
    lang: &str,
    allow_google_data: bool,
    budget_tokens: usize,
) -> Result<EodRecapOutcome, llm::LlmError> {
    let plan = llm::recap_context::RecapPlan::day(today_start_unix_ms, today_end_unix_ms, budget_tokens);
    let items = llm::recap_context::gather_recap_context(store, &plan, filter);
    let items = llm::limited_use::filter_context_in(store, &items, allow_google_data);
    let digest = llm::generate_eod_recap_from_context(
        llm_client,
        &items,
        custom_instructions,
        today_start_unix_ms,
        lang,
    )?;

    let output_json = serde_json::to_string(&digest).unwrap_or_else(|_| "{}".to_string());
    let new_run = memory::NewRoutineRun {
        routine_id: 0, // caller fills in the real routine_id before persisting
        ran_at_unix_ms,
        status: memory::RunStatus::Success,
        output_summary: digest.summary.clone(),
        output_json,
    };

    let email_draft = match (gmail_connected, recipient_email) {
        (true, Some(email)) => {
            let action = agent::PendingWriteAction::send_email(
                email,
                &eod_recap_subject(today_start_unix_ms, today_end_unix_ms, ran_at_unix_ms),
                &recap_email_body(&digest),
            );
            Some(memory::NewPendingRoutineRun {
                routine_id: 0, // caller fills in
                ran_at_unix_ms,
                output_summary: action.description,
                pending_action_json: action.payload_json,
            })
        }
        _ => None,
    };

    Ok(EodRecapOutcome {
        input_refs: items.iter().map(llm::exclusion::input_ref_of).collect(),
        new_run,
        token_usage: digest.token_usage,
        email_draft,
    })
}

/// "EOD Recap", or "EOD Recap for Thursday, November 26" when the recap is for a day that had ended
/// by the time it was made (a catch-up: the window runs to the end of its day, past `ran_at`).
fn eod_recap_subject(window_start_unix_ms: i64, window_end_unix_ms: i64, ran_at_unix_ms: i64) -> String {
    use chrono::TimeZone;
    if window_end_unix_ms - ran_at_unix_ms <= 60_000 {
        return "EOD Recap".to_string();
    }
    match Local.timestamp_millis_opt(window_start_unix_ms).single() {
        Some(day) => format!("EOD Recap for {}", day.format("%A, %B %-d")),
        None => "EOD Recap".to_string(),
    }
}

/// Appends `digest.open_loops` (dropped otherwise -- `digest.summary` alone was the
/// original, too-thin email body) as a plain-text list under the recap's own narrative.
/// Shared by `run_eod_recap` and `run_weekly_digest`.
fn recap_email_body(digest: &llm::DailyDigest) -> String {
    if digest.open_loops.is_empty() {
        digest.summary.clone()
    } else {
        let open_loops = digest
            .open_loops
            .iter()
            .map(|loop_item| format!("- {loop_item}"))
            .collect::<Vec<_>>()
            .join("\n");
        format!("{}\n\nOpen loops:\n{open_loops}", digest.summary)
    }
}

/// FR-RTN-4's weekly counterpart to `run_eod_recap` -- same shape (unconditional digest
/// persistence, gated email delivery), but over a 7-day window via
/// `llm::generate_weekly_digest_from_context`'s richer weekly-reflection prompt. Reuses
/// `EodRecapOutcome` verbatim (identical fields; naming it "Eod"-specific would only cost
/// a rename, not add anything) rather than defining a duplicate struct. `routines::is_due`
/// is what actually restricts this to firing once a week -- this function itself just
/// summarizes whatever window it's given.
pub fn run_weekly_digest(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    week_start_unix_ms: i64,
    week_end_unix_ms: i64,
    ran_at_unix_ms: i64,
    gmail_connected: bool,
    recipient_email: Option<&str>,
    custom_instructions: &str,
) -> Result<EodRecapOutcome, llm::LlmError> {
    run_weekly_digest_with(store, llm_client, filter, week_start_unix_ms, week_end_unix_ms, ran_at_unix_ms, gmail_connected, recipient_email, custom_instructions, false, llm::recap_context::RECAP_MAX_BUDGET_TOKENS)
}

/// [`run_weekly_digest`] with Limited Use stated: `allow_google_data` is whether `llm_client`'s link
/// may receive Gmail and Google Calendar text (`llm::limited_use`); when it may not, Gmail
/// threads are left out of the context. [`run_weekly_digest`] leaves them out. `budget_tokens` is as
/// for [`run_eod_recap_with`]; the week is sampled day by day, so no day is crowded out by a busier one.
#[allow(clippy::too_many_arguments)]
pub fn run_weekly_digest_with(
    store: &memory::Store,
    llm_client: &dyn llm::LlmClient,
    filter: &llm::ContextFilter,
    week_start_unix_ms: i64,
    week_end_unix_ms: i64,
    ran_at_unix_ms: i64,
    gmail_connected: bool,
    recipient_email: Option<&str>,
    custom_instructions: &str,
    allow_google_data: bool,
    budget_tokens: usize,
) -> Result<EodRecapOutcome, llm::LlmError> {
    let plan = llm::recap_context::RecapPlan::week(week_start_unix_ms, week_end_unix_ms, budget_tokens);
    let items = llm::recap_context::gather_recap_context(store, &plan, filter);
    let items = llm::limited_use::filter_context_in(store, &items, allow_google_data);
    let digest = llm::generate_weekly_digest_from_context(
        llm_client,
        &items,
        custom_instructions,
        week_start_unix_ms,
        week_end_unix_ms,
    )?;

    let output_json = serde_json::to_string(&digest).unwrap_or_else(|_| "{}".to_string());
    let new_run = memory::NewRoutineRun {
        routine_id: 0, // caller fills in the real routine_id before persisting
        ran_at_unix_ms,
        status: memory::RunStatus::Success,
        output_summary: digest.summary.clone(),
        output_json,
    };

    let email_draft = match (gmail_connected, recipient_email) {
        (true, Some(email)) => {
            let action = agent::PendingWriteAction::send_email(
                email,
                "Weekly Digest",
                &recap_email_body(&digest),
            );
            Some(memory::NewPendingRoutineRun {
                routine_id: 0, // caller fills in
                ran_at_unix_ms,
                output_summary: action.description,
                pending_action_json: action.payload_json,
            })
        }
        _ => None,
    };

    Ok(EodRecapOutcome {
        input_refs: items.iter().map(llm::exclusion::input_ref_of).collect(),
        new_run,
        token_usage: digest.token_usage,
        email_draft,
    })
}

/// How many ranked threads a Reply Priorities run lists.
const REPLY_PRIORITIES_LIMIT: usize = 10;

/// Deterministic, no model call: lists the scored threads waiting on the user, highest
/// priority first. Core cannot see the app's on/off toggle, so "off" and "nothing scored
/// yet" share one message.
pub fn run_reply_priorities(store: &memory::Store, ran_at_unix_ms: i64, lang: &str) -> memory::NewRoutineRun {
    let scored = store.scored_waiting_threads(REPLY_PRIORITIES_LIMIT).unwrap_or_default();
    let (output_summary, threads_json) = if scored.is_empty() {
        (
            l10n::text(lang, l10n::keys::NOTHING_TO_RANK, &[]),
            Vec::new(),
        )
    } else {
        let names: Vec<String> = scored
            .iter()
            .map(|(t, _)| {
                let subject = t.subject.as_deref().unwrap_or(l10n::text_static(lang, l10n::keys::NO_SUBJECT));
                format!("{subject} ({})", t.last_message_from)
            })
            .collect();
        let json = scored
            .iter()
            .map(|(t, p)| {
                serde_json::json!({
                    "thread_id": t.id,
                    "subject": t.subject,
                    "sender": t.last_message_from,
                    "priority": p,
                })
            })
            .collect();
        (
            l10n::text_plural(lang, l10n::keys::THREADS_NEED_REPLY, scored.len() as i64, &[("names", &names.join("; "))]),
            json,
        )
    };
    memory::NewRoutineRun {
        routine_id: 0,
        ran_at_unix_ms,
        status: memory::RunStatus::Success,
        output_summary,
        output_json: serde_json::json!({ "threads": threads_json }).to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    fn routine_for(template: memory::RoutineTemplate, hhmm: &str) -> Routine {
        Routine { template, ..routine(hhmm, true) }
    }

    fn local_at(h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(2026, 8, 3, h, mi, 0).unwrap()
    }

    #[test]
    fn reply_priorities_and_write_routines_are_never_cloud_eligible() {
        use memory::RoutineTemplate::*;
        for t in [ReplyPriorities, FocusTime, AwayFollowUp] {
            assert!(!cloud_eligible(&t), "{t:?} must never run in the cloud");
            assert!(grant_for(&t).is_empty(), "{t:?} is granted nothing");
            assert!(grant_sentence(&t).is_empty());
        }
        for t in [DailyBrief, EodRecap, WeeklyDigest, MeetingPrep] {
            assert!(cloud_eligible(&t), "{t:?} is read-only");
        }
    }

    #[test]
    fn grant_for_daily_brief_lists_exactly_the_needed_types_and_grant_sentence_names_them_in_plain_words() {
        let t = memory::RoutineTemplate::DailyBrief;
        let mut granted = grant_for(&t).to_vec();
        granted.sort();
        let mut want = vec![
            "meeting",
            "items:calendar_event",
            "items:transcript",
            "routine_run",
            memory::OUTBOX_ROW_TYPE_TOPIC_SEED,
            memory::OUTBOX_ROW_TYPE_TOPIC_VERDICT,
        ];
        want.sort();
        assert_eq!(granted, want);
        let sentence = grant_sentence(&t);
        for words in ["meetings", "calendar events", "transcripts", "past routine results", "client settings"] {
            assert!(sentence.contains(words), "{sentence:?} names {words}");
        }
        assert!(!sentence.contains("captures"), "{sentence:?}: the cloud never reads captures");
        for raw in ["items:", "routine_run", "topic_"] {
            assert!(!sentence.contains(raw), "{sentence:?} is plain words, not {raw}");
        }
    }

    /// The cloud never reads captures (a capture is a client's only through its episode, which does not
    /// sync), and never Google Calendar events; the sentence says the calendar limit wherever it reads
    /// calendar events.
    #[test]
    fn no_grant_reads_captures_and_calendar_grants_name_the_google_limit() {
        use memory::RoutineTemplate::*;
        for t in [DailyBrief, EodRecap, WeeklyDigest, MeetingPrep] {
            assert!(!grant_for(&t).iter().any(|e| e.contains("capture")), "{t:?}");
            let sentence = grant_sentence(&t);
            assert!(!sentence.contains("capture"), "{sentence:?}");
            let reads_calendar = grant_for(&t).contains(&"items:calendar_event");
            assert_eq!(sentence.contains(GOOGLE_CALENDAR_LIMIT), reads_calendar, "{t:?}: {sentence:?}");
        }
        assert!(grant_sentence(&DailyBrief).contains(GOOGLE_CALENDAR_LIMIT));
        assert!(grant_sentence(&MeetingPrep).contains(GOOGLE_CALENDAR_LIMIT));
        // The words themselves: true for a Google calendar added to the computer's Calendar app too.
        assert_eq!(
            GOOGLE_CALENDAR_LIMIT,
            "Events from your Google Calendar connection are not read by the cloud. Calendars added to your computer's Calendar app are."
        );
    }

    /// The toggle's "can read your <list>" takes the plain-words list on its own; the sentence is built
    /// from the same list, so the two never say different things.
    #[test]
    fn grant_list_is_the_plain_words_list_the_sentence_is_built_from() {
        use memory::RoutineTemplate::*;
        assert_eq!(grant_list(&DailyBrief), "meetings, calendar events, transcripts, past routine results and client settings");
        assert_eq!(grant_list(&EodRecap), "meetings, transcripts, past routine results and client settings");
        for t in [DailyBrief, EodRecap, WeeklyDigest, MeetingPrep] {
            assert!(grant_sentence(&t).starts_with(&format!("Reads your {} for this routine only", grant_list(&t))), "{t:?}");
        }
        for t in [ReplyPriorities, FocusTime, AwayFollowUp] {
            assert!(grant_list(&t).is_empty(), "{t:?}");
        }
    }

    #[test]
    fn every_grant_includes_the_rows_needed_for_client_exclusions() {
        use memory::RoutineTemplate::*;
        for t in [DailyBrief, EodRecap, WeeklyDigest, MeetingPrep] {
            let g = grant_for(&t);
            // The seed topic carries the client's names and its exclude-from-hosted setting; the verdict
            // carries which item is filed under it.
            assert!(g.contains(&memory::OUTBOX_ROW_TYPE_TOPIC_SEED), "{t:?}: {g:?}");
            assert!(g.contains(&memory::OUTBOX_ROW_TYPE_TOPIC_VERDICT), "{t:?}: {g:?}");
            assert!(!g.iter().any(|e| e.contains("email") || e.contains("thread")), "{t:?} is granted no mail: {g:?}");
        }
    }

    #[test]
    fn ready_by_start_subtracts_p95_and_margin_and_is_none_for_a_bad_time() {
        let now = local_at(6, 0);
        let ready = Local.with_ymd_and_hms(2026, 8, 3, 7, 30, 0).unwrap().timestamp_millis();
        let p95 = 4 * 60_000;
        let margin = 10 * 60_000;
        assert_eq!(ready_by_start_ms("07:30", now, p95, margin), Some(ready - p95 - margin));
        assert_eq!(ready_by_start_ms("7.30", now, p95, margin), None);
        assert_eq!(ready_by_start_ms("25:00", now, p95, margin), None);
        assert_eq!(ready_by_start_ms("", now, p95, margin), None);
        // A negative estimate never moves the start past the ready-by time.
        assert_eq!(ready_by_start_ms("07:30", now, -5, -5), Some(ready));
    }

    #[test]
    fn failover_waits_three_hours_past_the_scheduled_time() {
        let r = routine_for(memory::RoutineTemplate::DailyBrief, "08:30");
        let before = local_at(11, 29);
        let at = local_at(11, 30);
        assert!(!failover_eligible(&r, before.timestamp_millis(), before));
        assert!(failover_eligible(&r, at.timestamp_millis(), at));
    }

    #[test]
    fn only_the_read_only_templates_may_fail_over() {
        let now = local_at(23, 0);
        for t in [
            memory::RoutineTemplate::FocusTime,
            memory::RoutineTemplate::EodRecap,
            memory::RoutineTemplate::WeeklyDigest,
            memory::RoutineTemplate::MeetingPrep,
        ] {
            assert!(!failover_eligible(&routine_for(t.clone(), "08:30"), now.timestamp_millis(), now), "{t:?}");
        }
        assert!(failover_eligible(&routine_for(memory::RoutineTemplate::ReplyPriorities, "08:30"), now.timestamp_millis(), now));
    }

    #[test]
    fn a_malformed_schedule_never_fails_over() {
        let now = local_at(23, 0);
        assert!(!failover_eligible(&routine_for(memory::RoutineTemplate::DailyBrief, "nope"), now.timestamp_millis(), now));
    }

    #[test]
    fn a_schedule_so_late_that_the_grace_passes_midnight_never_fails_over() {
        let r = routine_for(memory::RoutineTemplate::DailyBrief, "22:30");
        let late = local_at(23, 59);
        assert!(!failover_eligible(&r, late.timestamp_millis(), late));
    }

    fn routine(schedule_hhmm: &str, enabled: bool) -> Routine {
        Routine {
            id: 1,
            name: "Daily Brief".to_string(),
            template: memory::RoutineTemplate::DailyBrief,
            schedule_hhmm: schedule_hhmm.to_string(),
            enabled,
            auto_approve_write_actions: false,
            model_pref: "default".to_string(),
            created_at_unix_ms: 0,
            custom: None,
        }
    }

    fn weekly_digest_routine(schedule_hhmm: &str, enabled: bool) -> Routine {
        Routine {
            id: 2,
            name: "Weekly Digest".to_string(),
            template: memory::RoutineTemplate::WeeklyDigest,
            schedule_hhmm: schedule_hhmm.to_string(),
            enabled,
            auto_approve_write_actions: false,
            model_pref: "default".to_string(),
            created_at_unix_ms: 0,
            custom: None,
        }
    }

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap()
    }

    /// Records the prompt it is sent.
    struct PromptRecorder(std::cell::RefCell<Vec<String>>);

    impl llm::LlmClient for PromptRecorder {
        fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            self.0.borrow_mut().push(prompt.to_string());
            Ok(llm::Completion { text: r#"{"summary":"s","open_loops":[]}"#.into(), token_usage: llm::TokenUsage::default() })
        }
    }

    /// Limited Use: a routine's digest holds Gmail threads only for a link that may receive
    /// them; the plain entry point leaves them out.
    #[test]
    fn daily_brief_holds_gmail_threads_only_when_the_link_may_receive_them() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .upsert_email_items(&[memory::NewEmailItem {
                device_id: "dev-1".into(),
                external_id: "m-1".into(),
                ts_unix_ms: 1_000,
                from: "Priya <priya@x.com>".into(),
                to: "me@x.com".into(),
                subject: "GMAILSUBJECT".into(),
                body_text: "hi".into(),
                gmail_thread_id: "t-1".into(),
                account_email: "me@x.com".into(),
                ..Default::default()
            }])
            .unwrap();
        while store.run_thread_state_sync_job(1_500).unwrap() {}
        let prompt = |allow: Option<bool>| {
            let client = PromptRecorder(Default::default());
            match allow {
                Some(allow) => run_daily_brief_with(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "", allow, llm::recap_context::RECAP_MAX_BUDGET_TOKENS).unwrap(),
                None => run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap(),
            };
            let joined = client.0.borrow().join("\n");
            joined
        };
        assert!(prompt(Some(true)).contains("GMAILSUBJECT"));
        assert!(!prompt(Some(false)).contains("GMAILSUBJECT"));
        assert!(!prompt(None).contains("GMAILSUBJECT"));
    }

    struct StubLlmClient {
        response: &'static str,
    }

    impl llm::LlmClient for StubLlmClient {
        fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            Ok(llm::Completion {
                text: self.response.to_string(),
                token_usage: llm::TokenUsage {
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                },
            })
        }
    }

    struct PromptCapturingStubLlmClient {
        response: &'static str,
        last_prompt: std::cell::RefCell<String>,
    }

    impl llm::LlmClient for PromptCapturingStubLlmClient {
        fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            *self.last_prompt.borrow_mut() = prompt.to_string();
            Ok(llm::Completion {
                text: self.response.to_string(),
                token_usage: llm::TokenUsage {
                    input_tokens: Some(10),
                    output_tokens: Some(5),
                },
            })
        }
    }

    #[test]
    fn run_daily_brief_includes_a_routine_run_from_inside_the_window() {
        let store = memory::Store::open_in_memory().unwrap();
        let routine_id = store
            .insert_routine(&memory::NewRoutine {
                name: "Build Watcher".to_string(),
                template: memory::RoutineTemplate::FocusTime,
                schedule_hhmm: "09:00".to_string(),
                enabled: true,
            })
            .unwrap();
        store
            .insert_routine_run(&memory::NewRoutineRun {
                routine_id,
                ran_at_unix_ms: 1_000,
                status: memory::RunStatus::Success,
                output_summary: "cargo build succeeded with zero errors".to_string(),
                output_json: "{}".to_string(),
            })
            .unwrap();
        let client = PromptCapturingStubLlmClient {
            response: r#"{"summary":"Build succeeded.","open_loops":[]}"#,
            last_prompt: std::cell::RefCell::new(String::new()),
        };

        run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap();

        let prompt = client.last_prompt.borrow();
        assert!(
            prompt.contains("cargo build succeeded with zero errors"),
            "expected the routine run seeded inside the window to reach the digest prompt, got: {prompt}"
        );
    }

    #[test]
    fn run_daily_brief_folds_yesterdays_digest_and_todays_events_into_one_summary() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Safari".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "shipped the routines scheduler".to_string(),
                hash: 1,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Shipped the routines scheduler.","open_loops":["Follow up on Task 5"]}"#,
        };
        let today_events = vec![CalendarEventSummary {
            id: None,
            title: "Standup".to_string(),
            start_unix_ms: 100_000,
        }];

        let outcome =
            run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &today_events, 50_000, "", "").unwrap();

        assert_eq!(outcome.new_run.routine_id, 0); // caller fills in the real routine_id before persisting -- see Task 4
        assert_eq!(outcome.new_run.ran_at_unix_ms, 50_000);
        assert_eq!(outcome.new_run.status, memory::RunStatus::Success);
        assert!(outcome
            .new_run
            .output_summary
            .contains("Shipped the routines scheduler"));
        assert!(outcome.new_run.output_summary.contains("Standup"));
        assert!(outcome.new_run.output_json.contains("Follow up on Task 5"));
        assert!(outcome.new_run.output_json.contains("Standup"));
        assert_eq!(outcome.token_usage.input_tokens, Some(10));
    }

    #[test]
    fn persisted_strings_render_english_for_empty_lang() {
        let store = memory::Store::open_in_memory().unwrap();
        let client = StubLlmClient { response: "unused" };
        let none = run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap();
        assert_eq!(none.new_run.output_summary, "No activity captured today. No events on today's calendar.");
        let events = [("Standup", 1), ("{titles}", 2)].map(|(t, s)| CalendarEventSummary { id: None, title: t.to_string(), start_unix_ms: s });
        let with = run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &events, 50_000, "", "").unwrap();
        assert_eq!(with.new_run.output_summary, "No activity captured today. Today: Standup, {titles}.");
        assert_eq!(
            run_reply_priorities(&store, 9_000, "").output_summary,
            "Nothing to rank yet. Turn on Rank email by reply priority in AI & Routing settings."
        );
        let one = store_with_scored_threads(&[("High", 0.9)]);
        assert_eq!(
            run_reply_priorities(&one, 9_000, "").output_summary,
            "1 threads look like they need a reply, most likely first: High (Ben <ben@alphasights.com>)."
        );
    }

    #[test]
    fn run_daily_brief_handles_no_events_today_and_no_activity_yesterday() {
        let store = memory::Store::open_in_memory().unwrap();
        let client = StubLlmClient { response: "unused" }; // generate_daily_digest_from_context short-circuits on empty items, never calls this
        let outcome = run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap();
        assert_eq!(outcome.new_run.status, memory::RunStatus::Success);
        assert!(outcome
            .new_run
            .output_summary
            .contains("No activity captured today."));
    }

    #[test]
    fn run_daily_brief_threads_custom_instructions_into_the_digest_prompt() {
        let store = memory::Store::open_in_memory().unwrap();
        let routine_id = store
            .insert_routine(&memory::NewRoutine {
                name: "Build Watcher".to_string(),
                template: memory::RoutineTemplate::FocusTime,
                schedule_hhmm: "09:00".to_string(),
                enabled: true,
            })
            .unwrap();
        store
            .insert_routine_run(&memory::NewRoutineRun {
                routine_id,
                ran_at_unix_ms: 1_000,
                status: memory::RunStatus::Success,
                output_summary: "cargo build succeeded with zero errors".to_string(),
                output_json: "{}".to_string(),
            })
            .unwrap();
        let client = PromptCapturingStubLlmClient {
            response: r#"{"summary":"ok","open_loops":[]}"#,
            last_prompt: std::cell::RefCell::new(String::new()),
        };

        run_daily_brief(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            2_000,
            &[],
            50_000,
            "Always answer in bullet points.",
            "",
        )
        .unwrap();

        let prompt = client.last_prompt.borrow();
        assert!(prompt.contains("Additional instructions: Always answer in bullet points.\n\n"));
    }

    /// #48: the digest prompt must name the actual day being summarized -- yesterday's
    /// window for Daily Brief -- so the model has an explicit basis for ignoring content
    /// that describes a different day (a rolling thread summary, another routine's own
    /// digest of a different window).
    #[test]
    fn run_daily_brief_names_the_summarized_day_in_the_prompt() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "dev-a".to_string(),
                ts_unix_ms: 1_500,
                app_bundle_id: "com.apple.Terminal".to_string(),
                window_title: "Terminal".to_string(),
                url: None,
                text: "cargo build".to_string(),
                hash: 1,
                source: "screen".to_string(),
            })
            .unwrap();
        let client = PromptCapturingStubLlmClient {
            response: r#"{"summary":"ok","open_loops":[]}"#,
            last_prompt: std::cell::RefCell::new(String::new()),
        };

        run_daily_brief(&store, &client, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap();

        let prompt = client.last_prompt.borrow();
        assert!(
            prompt.contains("The day being summarized is"),
            "expected the digest prompt to name the day it's actually about, got: {prompt}"
        );
    }

    #[test]
    fn not_due_before_the_scheduled_time() {
        let r = routine("08:30", true);
        assert!(!is_due(&r, local(2026, 8, 3, 8, 29), None));
    }

    #[test]
    fn due_exactly_at_the_scheduled_time() {
        let r = routine("08:30", true);
        assert!(is_due(&r, local(2026, 8, 3, 8, 30), None));
    }

    #[test]
    fn due_after_the_scheduled_time_if_not_yet_run_today() {
        let r = routine("08:30", true);
        assert!(is_due(&r, local(2026, 8, 3, 14, 0), None));
    }

    #[test]
    fn not_due_again_the_same_local_date_it_already_ran() {
        let r = routine("08:30", true);
        let today = local(2026, 8, 3, 9, 0).date_naive();
        assert!(!is_due(&r, local(2026, 8, 3, 20, 0), Some(today)));
    }

    #[test]
    fn due_again_on_a_new_local_date_even_if_it_ran_yesterday() {
        let r = routine("08:30", true);
        let yesterday = local(2026, 8, 2, 9, 0).date_naive();
        assert!(is_due(&r, local(2026, 8, 3, 8, 30), Some(yesterday)));
    }

    #[test]
    fn never_due_when_disabled() {
        let r = routine("08:30", false);
        assert!(!is_due(&r, local(2026, 8, 3, 20, 0), None));
    }

    #[test]
    fn never_due_with_a_malformed_schedule() {
        let r = routine("not-a-time", true);
        assert!(!is_due(&r, local(2026, 8, 3, 20, 0), None));
    }

    #[test]
    fn weekly_digest_is_due_on_sunday_at_or_after_its_scheduled_time() {
        let r = weekly_digest_routine("17:30", true);
        // 2026-08-02 is a Sunday.
        assert!(is_due(&r, local(2026, 8, 2, 17, 30), None));
    }

    #[test]
    fn weekly_digest_is_not_due_on_any_other_day_even_past_its_scheduled_time() {
        let r = weekly_digest_routine("17:30", true);
        // 2026-08-03 is a Monday.
        assert!(!is_due(&r, local(2026, 8, 3, 20, 0), None));
    }

    #[test]
    fn force_due_bypasses_weekday_time_and_same_day_dedup_checks() {
        // 2026-08-03 is a Monday, well before 17:30, and it "already ran today" --
        // every ordinary is_due check below would say false.
        let r = weekly_digest_routine("17:30", true);
        let today = local(2026, 8, 3, 9, 0).date_naive();
        assert!(is_due_inner(&r, local(2026, 8, 3, 9, 0), Some(today), true));
    }

    #[test]
    fn force_due_still_respects_enabled() {
        let r = weekly_digest_routine("17:30", false);
        assert!(!is_due_inner(&r, local(2026, 8, 2, 17, 30), None, true));
    }

    #[test]
    fn scheduled_start_is_the_schedules_own_wall_clock_time_not_the_tick_time() {
        // A tick that fires at 09:00:47 (or a user who approves the draft at 15:00) must
        // still produce a block that starts at the scheduled 09:00.
        let late_tick = local(2026, 8, 3, 15, 0);
        let start = scheduled_start_unix_ms("09:00", late_tick).unwrap();
        assert_eq!(start, local(2026, 8, 3, 9, 0).timestamp_millis());
    }

    #[test]
    fn scheduled_start_uses_the_local_date_of_the_tick() {
        let start = scheduled_start_unix_ms("09:30", local(2026, 12, 25, 23, 59)).unwrap();
        assert_eq!(start, local(2026, 12, 25, 9, 30).timestamp_millis());
    }

    #[test]
    fn scheduled_start_rejects_a_malformed_schedule() {
        assert!(scheduled_start_unix_ms("not-a-time", local(2026, 8, 3, 9, 0)).is_none());
        assert!(scheduled_start_unix_ms("25:00", local(2026, 8, 3, 9, 0)).is_none());
    }

    #[test]
    fn build_focus_time_draft_produces_a_pending_calendar_event_action() {
        let new_run = build_focus_time_draft(1_000, 2_000, 500);
        assert_eq!(new_run.ran_at_unix_ms, 500);
        assert!(new_run.output_summary.contains("Focus Time"));
        let payload: agent::WriteActionPayload =
            serde_json::from_str(&new_run.pending_action_json).unwrap();
        match payload {
            agent::WriteActionPayload::CreateCalendarEvent {
                title,
                start_unix_ms,
                end_unix_ms,
            } => {
                assert_eq!(title, "Focus Time");
                assert_eq!(start_unix_ms, 1_000);
                assert_eq!(end_unix_ms, 2_000);
            }
            _ => panic!("expected CreateCalendarEvent"),
        }
    }

    #[test]
    fn run_eod_recap_without_gmail_produces_no_email_draft() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Safari".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "wrapped up the eod recap template".to_string(),
                hash: 1,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Wrapped up the EOD recap template.","open_loops":[]}"#,
        };

        let outcome = run_eod_recap(&store, &client, &llm::ContextFilter::none(), 0, 2_000, 50_000, false, None, "", "").unwrap();

        assert_eq!(outcome.new_run.status, memory::RunStatus::Success);
        assert!(outcome
            .new_run
            .output_summary
            .contains("Wrapped up the EOD recap template"));
        assert!(outcome.email_draft.is_none());
    }

    #[test]
    fn run_eod_recap_with_gmail_connected_also_drafts_an_email() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Mail".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "quiet day wrapping up".to_string(),
                hash: 2,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Quiet day.","open_loops":[]}"#,
        };

        let outcome = run_eod_recap(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            2_000,
            50_000,
            true,
            Some("me@example.com"),
            "",
            "",
        )
        .unwrap();

        assert_eq!(outcome.new_run.status, memory::RunStatus::Success);
        let email_draft = outcome
            .email_draft
            .expect("gmail_connected=true with a recipient must produce a draft");
        assert!(email_draft.output_summary.contains("me@example.com"));
        let payload: agent::WriteActionPayload =
            serde_json::from_str(&email_draft.pending_action_json).unwrap();
        match payload {
            agent::WriteActionPayload::SendEmail { to, body, .. } => {
                assert_eq!(to, "me@example.com");
                assert!(body.contains("Quiet day."));
            }
            _ => panic!("expected SendEmail"),
        }
    }

    #[test]
    fn run_eod_recap_email_includes_open_loops() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Mail".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "shipped the release".to_string(),
                hash: 4,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Shipped 0.5.5.","open_loops":["waiting on notarization","decide Stripe account"]}"#,
        };

        let outcome = run_eod_recap(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            2_000,
            50_000,
            true,
            Some("me@example.com"),
            "",
            "",
        )
        .unwrap();

        let email_draft = outcome.email_draft.expect("expected an email draft");
        let payload: agent::WriteActionPayload =
            serde_json::from_str(&email_draft.pending_action_json).unwrap();
        match payload {
            agent::WriteActionPayload::SendEmail { body, .. } => {
                assert!(body.contains("Shipped 0.5.5."));
                assert!(body.contains("Open loops:"));
                assert!(body.contains("- waiting on notarization"));
                assert!(body.contains("- decide Stripe account"));
            }
            _ => panic!("expected SendEmail"),
        }
    }

    #[test]
    fn run_eod_recap_threads_custom_instructions_into_the_digest_prompt() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Safari".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "wrapped up the eod recap template".to_string(),
                hash: 3,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = PromptCapturingStubLlmClient {
            response: r#"{"summary":"ok","open_loops":[]}"#,
            last_prompt: std::cell::RefCell::new(String::new()),
        };

        run_eod_recap(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            2_000,
            50_000,
            false,
            None,
            "Always answer in bullet points.",
            "",
        )
        .unwrap();

        let prompt = client.last_prompt.borrow();
        assert!(prompt.contains("Additional instructions: Always answer in bullet points.\n\n"));
    }

    #[test]
    fn run_weekly_digest_without_gmail_produces_no_email_draft() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Safari".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "shipped several PRs this week".to_string(),
                hash: 5,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Busy week.","open_loops":[]}"#,
        };

        let outcome = run_weekly_digest(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            7 * 24 * 60 * 60 * 1000,
            50_000,
            false,
            None,
            "",
        )
        .unwrap();

        assert_eq!(outcome.new_run.status, memory::RunStatus::Success);
        assert!(outcome.new_run.output_summary.contains("Busy week."));
        assert!(outcome.email_draft.is_none());
    }

    #[test]
    fn run_weekly_digest_with_gmail_connected_drafts_an_email_with_open_loops() {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "test-device".to_string(),
                ts_unix_ms: 1_000,
                app_bundle_id: "com.apple.Mail".to_string(),
                window_title: "Some Window".to_string(),
                url: None,
                text: "shipped several PRs this week".to_string(),
                hash: 6,
                source: "ax".to_string(),
            })
            .unwrap();
        let client = StubLlmClient {
            response: r#"{"summary":"Busy week.","open_loops":["lock the demo date"]}"#,
        };

        let outcome = run_weekly_digest(
            &store,
            &client,
            &llm::ContextFilter::none(),
            0,
            7 * 24 * 60 * 60 * 1000,
            50_000,
            true,
            Some("me@example.com"),
            "",
        )
        .unwrap();

        let email_draft = outcome.email_draft.expect("expected an email draft");
        let payload: agent::WriteActionPayload =
            serde_json::from_str(&email_draft.pending_action_json).unwrap();
        match payload {
            agent::WriteActionPayload::SendEmail { to, subject, body } => {
                assert_eq!(to, "me@example.com");
                assert_eq!(subject, "Weekly Digest");
                assert!(body.contains("Busy week."));
                assert!(body.contains("- lock the demo date"));
            }
            _ => panic!("expected SendEmail"),
        }
    }

    fn store_with_scored_threads(scores: &[(&str, f64)]) -> memory::Store {
        let store = memory::Store::open_in_memory().unwrap();
        let items: Vec<memory::NewEmailItem> = scores
            .iter()
            .enumerate()
            .map(|(i, (subject, _))| memory::NewEmailItem {
                device_id: "dev-1".into(),
                external_id: format!("m{i}"),
                ts_unix_ms: 1000 + i as i64,
                from: "Ben <ben@alphasights.com>".into(),
                to: "me@example.com".into(),
                subject: subject.to_string(),
                body_text: "hi".into(),
                gmail_thread_id: format!("t{i}"),
                account_email: "me@example.com".into(),
                ..Default::default()
            })
            .collect();
        store.upsert_email_items(&items).unwrap();
        store.run_jobs_batch(10, 5_000).unwrap();
        for (i, (_, asks_reply)) in scores.iter().enumerate() {
            let thread = store
                .threads_needing_attention(50)
                .unwrap()
                .into_iter()
                .find(|t| t.external_thread_id == format!("t{i}"))
                .unwrap();
            store
                .save_thread_priority(
                    thread.id,
                    thread.message_count,
                    &memory::priority::PriorityJudgments { asks_reply: *asks_reply, urgency: 3.0, person: 0.0, bulk: 0.0, automated: 0.0 },
                    1,
                )
                .unwrap();
        }
        store
    }

    #[test]
    fn reply_priorities_lists_the_highest_scored_threads_first() {
        let store = store_with_scored_threads(&[("Low", 0.2), ("High", 0.9), ("Mid", 0.5)]);
        let run = run_reply_priorities(&store, 9_000, "");

        assert_eq!(run.status, memory::RunStatus::Success);
        assert!(run.output_summary.starts_with("3 threads"), "{}", run.output_summary);
        let high = run.output_summary.find("High").unwrap();
        let low = run.output_summary.find("Low").unwrap();
        assert!(high < low, "{}", run.output_summary);
        let json: serde_json::Value = serde_json::from_str(&run.output_json).unwrap();
        assert_eq!(json["threads"][0]["subject"], "High");
        assert!(json["threads"][0]["priority"].as_f64().unwrap() > json["threads"][2]["priority"].as_f64().unwrap());
    }

    #[test]
    fn reply_priorities_with_nothing_scored_says_how_to_turn_it_on() {
        let store = memory::Store::open_in_memory().unwrap();
        let run = run_reply_priorities(&store, 9_000, "");
        assert_eq!(run.status, memory::RunStatus::Success);
        assert!(run.output_summary.contains("Nothing to rank yet"), "{}", run.output_summary);
        assert!(run.output_summary.contains("Rank email by reply priority"));
        assert_eq!(run.output_json, "{\"threads\":[]}");
    }

    // ---- catch-up of a missed EOD Recap ----------------------------------------------------

    fn eod(hhmm: &str) -> Routine {
        routine_for(memory::RoutineTemplate::EodRecap, hhmm)
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    #[test]
    fn a_recap_missed_yesterday_is_made_up_this_morning() {
        // 17:30 on the 26th passed with the Mac asleep; it is 09:00 on the 27th and nothing recapped the 26th.
        let got = eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 9, 0), true, |_| false);
        assert_eq!(got, Some(day(26)));
    }

    #[test]
    fn a_day_that_already_has_a_recap_is_not_made_up_again() {
        // The routine's own run, or one pulled from another device, dated the 26th.
        let got = eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 9, 0), true, |d| d == day(26));
        assert_eq!(got, None);
    }

    #[test]
    fn only_yesterday_is_ever_made_up_never_an_older_day() {
        // Away since the 22nd, back on the 27th: the 23rd to the 25th are not recapped, only the 26th.
        let asked = std::cell::RefCell::new(Vec::new());
        let got = eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 9, 0), true, |d| {
            asked.borrow_mut().push(d);
            false
        });
        assert_eq!(got, Some(day(26)));
        assert_eq!(*asked.borrow(), vec![day(26)], "no older day is even looked at");
        // And when yesterday is done, an older gap does not matter.
        assert_eq!(eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 9, 0), true, |d| d == day(26)), None);
    }

    #[test]
    fn nothing_is_made_up_once_todays_own_time_has_come() {
        // Today's recap is due at 17:30 and is the most recent day; yesterday is not sent as well.
        assert_eq!(eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 17, 30), true, |_| false), None);
        assert_eq!(eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 22, 0), true, |_| false), None);
        assert_eq!(eod_catch_up_day(&eod("17:30"), local(2026, 11, 27, 17, 29), true, |_| false), Some(day(26)));
    }

    #[test]
    fn a_catch_up_waits_for_the_morning() {
        let early = local(2026, 11, 27, EOD_CATCH_UP_EARLIEST_HOUR - 1, 59);
        assert_eq!(eod_catch_up_day(&eod("17:30"), early, true, |_| false), None);
        let morning = local(2026, 11, 27, EOD_CATCH_UP_EARLIEST_HOUR, 0);
        assert_eq!(eod_catch_up_day(&eod("17:30"), morning, true, |_| false), Some(day(26)));
    }

    #[test]
    fn a_late_schedule_missed_across_midnight_is_still_yesterdays() {
        // 23:50 schedule, the Mac woke at 07:00 the next day.
        assert_eq!(eod_catch_up_day(&eod("23:50"), local(2026, 11, 27, 7, 0), true, |_| false), Some(day(26)));
    }

    #[test]
    fn no_catch_up_for_a_disabled_routine_another_template_a_bad_schedule_or_a_first_run() {
        let now = local(2026, 11, 27, 9, 0);
        let mut off = eod("17:30");
        off.enabled = false;
        assert_eq!(eod_catch_up_day(&off, now, true, |_| false), None);
        for t in [memory::RoutineTemplate::DailyBrief, memory::RoutineTemplate::WeeklyDigest, memory::RoutineTemplate::FocusTime] {
            assert_eq!(eod_catch_up_day(&routine_for(t, "17:30"), now, true, |_| false), None);
        }
        assert_eq!(eod_catch_up_day(&eod("later"), now, true, |_| false), None);
        // Just enabled: it has no history, so no day was missed.
        assert_eq!(eod_catch_up_day(&eod("17:30"), now, false, |_| false), None);
    }

    #[test]
    fn a_days_bounds_run_midnight_to_midnight_local() {
        let (start, end) = local_day_bounds_ms(day(26), &Local).unwrap();
        assert_eq!(start, local(2026, 11, 26, 0, 0).timestamp_millis());
        assert_eq!(end, local(2026, 11, 27, 0, 0).timestamp_millis());
        assert_eq!(
            scheduled_start_on_day_ms(day(26), "17:30", &Local),
            Some(local(2026, 11, 26, 17, 30).timestamp_millis())
        );
        assert_eq!(scheduled_start_on_day_ms(day(26), "nope", &Local), None);
    }

    #[test]
    fn a_catch_up_email_names_its_day_and_a_normal_one_does_not() {
        let start = local(2026, 11, 26, 0, 0).timestamp_millis();
        let end = local(2026, 11, 27, 0, 0).timestamp_millis();
        let at_schedule = local(2026, 11, 26, 17, 30).timestamp_millis();
        assert_eq!(eod_recap_subject(start, end, at_schedule), "EOD Recap for Thursday, November 26");
        let now = local(2026, 11, 26, 17, 30).timestamp_millis();
        assert_eq!(eod_recap_subject(start, now, now), "EOD Recap");
    }

    #[test]
    fn the_recap_reads_the_whole_day_not_just_its_newest_captures() {
        let store = memory::Store::open_in_memory().unwrap();
        let morning = local(2026, 11, 26, 8, 15).timestamp_millis();
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".to_string(),
                start_unix_ms: morning,
                end_unix_ms: None,
                title: "Pricing review".to_string(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store.complete_meeting(id, morning + 1_800_000, None).unwrap();
        store
            .update_meeting_summary(id, "Agreed the new pricing tiers.", &["Launch Pro tier in December".to_string()], &[], &[], "p", "m")
            .unwrap();
        for i in 0..300i64 {
            store
                .insert_capture_item(&memory::NewCaptureItem {
                    device_id: "d".to_string(),
                    ts_unix_ms: local(2026, 11, 26, 13, 0).timestamp_millis() + i * 10_000,
                    app_bundle_id: "com.todesktop.230313mzl4w4u92".to_string(),
                    window_title: "Cursor".to_string(),
                    url: None,
                    text: format!("late afternoon edit {i} {}", "word ".repeat(200)),
                    hash: i,
                    source: "ax".to_string(),
                })
                .unwrap();
        }
        let rec = PromptRecorder(std::cell::RefCell::new(Vec::new()));
        let start = local(2026, 11, 26, 0, 0).timestamp_millis();
        let at = local(2026, 11, 26, 17, 30).timestamp_millis();
        run_eod_recap_with(&store, &rec, &llm::ContextFilter::none(), start, at, at, false, None, "", "", false, 24_000).unwrap();
        let prompt = rec.0.borrow()[0].clone();
        assert!(prompt.contains("Pricing review") && prompt.contains("Agreed the new pricing tiers."), "{prompt}");
        assert!(prompt.contains("Launch Pro tier in December"));
        assert!(prompt.contains("late afternoon edit"));
        assert!(prompt.contains("second person throughout"));
        assert!(prompt.contains("Thursday, November 26, 2026"));
    }

    #[test]
    fn the_weekly_digest_reads_every_day_of_the_week() {
        let store = memory::Store::open_in_memory().unwrap();
        let start = local(2026, 11, 16, 0, 0).timestamp_millis();
        for d in 0..7i64 {
            store
                .insert_capture_item(&memory::NewCaptureItem {
                    device_id: "d".to_string(),
                    ts_unix_ms: start + d * 86_400_000 + 36_000_000,
                    app_bundle_id: "com.apple.Xcode".to_string(),
                    window_title: "App.swift".to_string(),
                    url: None,
                    text: format!("work on day {d} of the week"),
                    hash: d,
                    source: "ax".to_string(),
                })
                .unwrap();
        }
        let rec = PromptRecorder(std::cell::RefCell::new(Vec::new()));
        let end = start + 7 * 86_400_000;
        run_weekly_digest_with(&store, &rec, &llm::ContextFilter::none(), start, end, end, false, None, "", false, 24_000).unwrap();
        let prompt = rec.0.borrow()[0].clone();
        for d in 0..7 {
            assert!(prompt.contains(&format!("work on day {d} of the week")), "day {d}: {prompt}");
        }
    }

    /// Fills a day with `n` newer, long afternoon captures after an 08:15 meeting and a 09:05 capture.
    fn seed_a_morning_then_a_busy_afternoon(store: &memory::Store, day: u32) {
        let morning = local(2026, 11, day, 8, 15).timestamp_millis();
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".to_string(),
                start_unix_ms: morning,
                end_unix_ms: None,
                title: "Pricing review".to_string(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store.complete_meeting(id, morning + 1_800_000, None).unwrap();
        store
            .update_meeting_summary(id, "Agreed the new pricing tiers.", &["Launch Pro tier in December".to_string()], &[], &[], "p", "m")
            .unwrap();
        let mut put = |ts: i64, window: &str, text: String, hash: i64| {
            store
                .insert_capture_item(&memory::NewCaptureItem {
                    device_id: "d".to_string(),
                    ts_unix_ms: ts,
                    app_bundle_id: "com.apple.Xcode".to_string(),
                    window_title: window.to_string(),
                    url: None,
                    text,
                    hash,
                    source: "ax".to_string(),
                })
                .unwrap();
        };
        put(local(2026, 11, day, 9, 5).timestamp_millis(), "Router.swift", "early morning work on the Router refactor".to_string(), 9_999);
        for i in 0..300i64 {
            put(local(2026, 11, day, 15, 0).timestamp_millis() + i * 10_000, "Cursor", format!("late afternoon edit {i} {}", "word ".repeat(200)), i);
        }
    }

    /// The Daily Brief read the newest 20 items of yesterday, so a brief written the next morning
    /// saw only the evening. It reads the whole day now, meetings first.
    #[test]
    fn the_daily_brief_reads_all_of_yesterday_not_just_its_newest_captures() {
        let store = memory::Store::open_in_memory().unwrap();
        seed_a_morning_then_a_busy_afternoon(&store, 26);
        let rec = PromptRecorder(std::cell::RefCell::new(Vec::new()));
        let start = local(2026, 11, 26, 0, 0).timestamp_millis();
        let end = local(2026, 11, 27, 0, 0).timestamp_millis();
        let ran = local(2026, 11, 27, 7, 30).timestamp_millis();
        run_daily_brief(&store, &rec, &llm::ContextFilter::none(), start, end, &[], ran, "", "").unwrap();
        let prompt = rec.0.borrow()[0].clone();
        assert!(prompt.contains("Pricing review") && prompt.contains("Agreed the new pricing tiers."), "{prompt}");
        assert!(prompt.contains("Launch Pro tier in December"));
        assert!(prompt.contains("early morning work on the Router refactor"), "the 09:05 capture is in: {prompt}");
        assert!(prompt.contains("late afternoon edit"), "and so is the afternoon");
        assert!(prompt.find("Pricing review") < prompt.find("late afternoon edit"), "meetings come first");
        // One voice with the End-of-day recap: second person, framed as yesterday.
        assert!(prompt.contains("second person throughout") && prompt.contains("morning brief about yesterday"));
        assert!(prompt.contains("Thursday, November 26, 2026"));
        assert!(!prompt.contains("the user's day"));
    }

    #[test]
    fn the_daily_brief_still_short_circuits_on_an_empty_day() {
        let store = memory::Store::open_in_memory().unwrap();
        let rec = PromptRecorder(std::cell::RefCell::new(Vec::new()));
        run_daily_brief(&store, &rec, &llm::ContextFilter::none(), 0, 2_000, &[], 50_000, "", "").unwrap();
        assert!(rec.0.borrow().is_empty(), "no model call for a day with nothing in it");
    }

    // ---- custom routines -------------------------------------------------------------------

    fn custom(cadence: memory::custom_routine::CustomCadence, hhmm: &str) -> Routine {
        Routine {
            template: memory::RoutineTemplate::Custom,
            custom: Some(memory::custom_routine::CustomRoutine {
                uid: "u1".into(),
                instructions: "x".into(),
                cadence,
                sources: memory::custom_routine::default_sources(),
                window: Default::default(),
                notify: true,
                propose_gmail_draft: false,
                updated_at_unix_ms: 0,
            }),
            ..routine(hhmm, true)
        }
    }

    #[test]
    fn a_custom_routine_is_due_on_its_cadence_once_a_day() {
        use memory::custom_routine::CustomCadence;
        // 2026-11-27 is a Friday (ISO 5); 2026-11-28 a Saturday.
        let fri = local(2026, 11, 27, 16, 5);
        let sat = local(2026, 11, 28, 16, 5);
        let daily = custom(CustomCadence::Daily, "16:00");
        assert!(is_due_inner(&daily, fri, None, false) && is_due_inner(&daily, sat, None, false));
        assert!(!is_due_inner(&daily, local(2026, 11, 27, 15, 59), None, false), "before its time");
        assert!(!is_due_inner(&daily, fri, Some(fri.date_naive()), false), "once a day");
        let weekdays = custom(CustomCadence::Weekdays { days: vec![1, 3, 5] }, "16:00");
        assert!(is_due_inner(&weekdays, fri, None, false));
        assert!(!is_due_inner(&weekdays, sat, None, false));
        let weekly = custom(CustomCadence::Weekly { day: 6 }, "16:00");
        assert!(!is_due_inner(&weekly, fri, None, false));
        assert!(is_due_inner(&weekly, sat, None, false));
        let after = custom(CustomCadence::AfterMeeting, "00:00");
        assert!(!is_due_inner(&after, fri, None, false), "never by the clock");
        let missing = Routine { custom: None, ..daily.clone() };
        assert!(!is_due_inner(&missing, fri, None, false), "no part, no run");
        let off = Routine { enabled: false, ..daily };
        assert!(!is_due_inner(&off, fri, None, false));
    }

    #[test]
    fn a_custom_routine_is_not_cloud_or_failover_eligible() {
        let r = custom(memory::custom_routine::CustomCadence::Daily, "00:00");
        assert!(!cloud_eligible(&r.template));
        assert!(grant_for(&r.template).is_empty());
        let late = local(2026, 11, 27, 23, 0);
        assert!(!failover_eligible(&r, late.timestamp_millis(), late));
    }

    /// Limited Use for a custom routine: Gmail threads and Google Calendar events reach only a link
    /// that may receive them; a computer Calendar event always may. Gmail unchecked: never read.
    #[test]
    fn a_custom_routine_holds_google_data_only_when_the_link_may_receive_it() {
        use memory::custom_routine::{CustomCadence, CustomSource};
        let store = memory::Store::open_in_memory().unwrap();
        store
            .upsert_email_items(&[memory::NewEmailItem {
                device_id: "dev-1".into(),
                external_id: "m-1".into(),
                ts_unix_ms: 1_000,
                from: "Priya <priya@x.com>".into(),
                to: "me@x.com".into(),
                subject: "GMAILSUBJECT".into(),
                body_text: "hi".into(),
                gmail_thread_id: "t-1".into(),
                account_email: "me@x.com".into(),
                ..Default::default()
            }])
            .unwrap();
        while store.run_thread_state_sync_job(1_500).unwrap() {}
        let events = [
            CustomEvent { id: Some("g".into()), title: "GOOGLEEVENT".into(), start_unix_ms: 1_500, google: true },
            CustomEvent { id: Some("a".into()), title: "APPLEEVENT".into(), start_unix_ms: 1_600, google: false },
        ];
        let prompt = |sources: Vec<CustomSource>, allow: bool| {
            let mut c = custom(CustomCadence::Daily, "00:00").custom.unwrap();
            c.sources = sources;
            let client = PromptRecorder(Default::default());
            let input = CustomRunInput { custom: &c, window_start_unix_ms: 0, window_end_unix_ms: 2_000, events: &events, meeting_id: None, extra_instructions: "" };
            run_custom_with(&store, &client, &llm::ContextFilter::none(), &input, 5_000, "", allow, llm::recap_context::RECAP_MAX_BUDGET_TOKENS).unwrap();
            let joined = client.0.borrow().join("\n");
            joined
        };
        let both = vec![CustomSource::Gmail, CustomSource::Calendar];
        let allowed = prompt(both.clone(), true);
        assert!(allowed.contains("GMAILSUBJECT") && allowed.contains("GOOGLEEVENT") && allowed.contains("APPLEEVENT"));
        let held = prompt(both, false);
        assert!(!held.contains("GMAILSUBJECT") && !held.contains("GOOGLEEVENT"));
        assert!(held.contains("APPLEEVENT"), "a computer Calendar event is not Google data");
        let unchecked = prompt(vec![CustomSource::Calendar], true);
        assert!(!unchecked.contains("GMAILSUBJECT"), "Gmail not chosen: not read");
    }
}
