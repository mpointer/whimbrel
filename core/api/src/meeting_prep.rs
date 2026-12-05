//! Meeting Prep: prepares a brief for each calendar meeting whose lead window has opened.
//! The shell supplies the upcoming meetings; this decides, gathers, generates, validates
//! and stores. See docs/superpowers/specs/2026-10-06-meeting-prep-design.md.

use crate::connectors::calendar::QualifyingMeeting;
use crate::routine_runs::RunGate;

pub struct Completed {
    pub text: String,
    pub provider: String,
    pub model: String,
}

/// A secondary covers for the primary only in the last stretch before a meeting (or from the
/// moment its own, shorter lead opens). Lead is a per-device setting, so the delay cannot be
/// measured from this device's window; measuring from the meeting start keeps the primary first
/// whatever either lead is, and leaves time for a local model run.
pub const PREP_FAILOVER_BEFORE_START_MS: i64 = 10 * 60 * 1000;

/// Briefs for meetings that started more than this long ago are dropped.
const KEEP_BRIEFS_MS: i64 = 7 * 24 * 60 * 60 * 1000;

/// Prepares a brief for every meeting in `meetings` whose lead window has opened and that
/// has none yet, and returns the routine runs it recorded. `complete` is the model call,
/// injected so tests need no model: `None` means "no model available" (nothing is stored,
/// the next tick retries). With the `Meeting Prep` routine missing or disabled it does
/// nothing at all.
pub fn run(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    complete: &mut dyn FnMut(&str) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    run_gated(store, meetings, now_unix_ms, lead_minutes, profile, lang, RunGate::Full, complete)
}

/// [`run`] under a gate: `Off` does nothing; `Failover` (another device is the primary) acts only
/// within [`PREP_FAILOVER_BEFORE_START_MS`] of the start, and a brief that synced in meanwhile
/// counts as prepared, also when the peer's calendar id for the meeting differs from ours.
#[allow(clippy::too_many_arguments)]
pub fn run_gated(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    gate: impl Into<RunGate>,
    complete: &mut dyn FnMut(&str) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    run_gated_with(store, meetings, now_unix_ms, lead_minutes, profile, lang, gate, &mut |prompt, _local_only| complete(prompt))
}

/// [`run_gated`] with a model call told whether the brief must be written on this computer
/// (`local_only`): the meeting is an excluded client's (classify first, spec 7.1: its title or
/// attendees name the client or carry a client contact's address). Any other brief is written
/// from earlier meetings and threads without an excluded client's material. The call gets the
/// full prompt ([`PrepPrompts::full`]); [`run_gated_prompts_with`] gives it both forms.
#[allow(clippy::too_many_arguments)]
pub fn run_gated_with(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    gate: impl Into<RunGate>,
    complete: &mut dyn FnMut(&str, bool) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    run_gated_prompts_with(store, meetings, now_unix_ms, lead_minutes, profile, lang, gate, &mut |p: &PrepPrompts, local_only| {
        complete(&p.full, local_only)
    })
}

/// One meeting's brief prompt in its two Limited Use forms: `full`, and `without_google`
/// for a link that may not receive Gmail or Google Calendar text (`llm::limited_use`):
/// the email sources and the earlier meetings that may have come from Google Calendar
/// left out, or `None` when the meeting itself came from Google
/// Calendar (its title and attendees are then Google user data). Both are built from the
/// context after an excluded client's material was left out (unless the brief is local-only).
pub struct PrepPrompts {
    pub full: String,
    pub without_google: Option<String>,
}

/// [`run_gated`] with the model call choosing between [`PrepPrompts`] per link.
#[allow(clippy::too_many_arguments)]
#[cfg(test)]
pub fn run_gated_prompts(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    gate: impl Into<RunGate>,
    complete: &mut dyn FnMut(&PrepPrompts) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    run_gated_prompts_with(store, meetings, now_unix_ms, lead_minutes, profile, lang, gate, &mut |p: &PrepPrompts, _local_only| complete(p))
}

/// Both gates in one walk: the model call gets both Limited Use forms of the prompt
/// ([`PrepPrompts`]) and whether the brief must be written on this computer (see
/// [`run_gated_with`]).
#[allow(clippy::too_many_arguments)]
pub fn run_gated_prompts_with(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    gate: impl Into<RunGate>,
    complete: &mut dyn FnMut(&PrepPrompts, bool) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    run_gated_prompts_cloud(store, meetings, now_unix_ms, lead_minutes, profile, lang, gate, None, complete)
}

/// How close to its start a device prepares a meeting itself when Meeting Prep runs in the cloud and
/// no brief has synced in for it.
pub const PREP_CLOUD_DEVICE_BEFORE_START_MS: i64 = 5 * 60 * 1000;

/// Whether the cloud runner can prepare `meeting`: only a meeting from a calendar that is not
/// Google's. The runner pulls only calendar events with a known, non-Google source
/// (`PullOptions::non_google_calendar_only`); a Google Calendar meeting, and one with no calendar
/// source (detected from a meeting app), never reach it. A synced event with an unknown source never
/// becomes a meeting here (`connectors::calendar::synced_event_meeting`).
fn runner_can_prepare(meeting: &QualifyingMeeting) -> bool {
    meeting.source == crate::connectors::calendar::MeetingSource::Calendar
}

/// [`run_gated_prompts_with`] on a device of an account with the cloud runner: with Meeting Prep
/// flagged in `cloud`, a meeting the runner can prepare ([`runner_can_prepare`]) is left to it until
/// [`PREP_CLOUD_DEVICE_BEFORE_START_MS`] before it starts; a brief that synced in meanwhile counts as
/// prepared (as for failover). Any other meeting is prepared here at lead time as before. `None`, or
/// a policy that does not flag Meeting Prep, changes nothing.
#[allow(clippy::too_many_arguments)]
fn run_gated_prompts_cloud(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    profile: &str,
    lang: &str,
    gate: impl Into<RunGate>,
    cloud: Option<&crate::routine_runs::CloudPolicy>,
    complete: &mut dyn FnMut(&PrepPrompts, bool) -> Option<Completed>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    let gate = gate.into();
    let left_to_runner = cloud.is_some_and(|c| c.flags(&memory::RoutineTemplate::MeetingPrep));
    // Show a peer's brief under our own calendar id even when this device will not generate.
    for m in meetings {
        store.alias_synced_meeting_prep(&memory::prep::prep_key(&m.id, m.start_unix_ms), m.start_unix_ms, &m.title)?;
    }
    if gate == RunGate::Off {
        return Ok(Vec::new());
    }
    let Some(routine) = store
        .list_routines()?
        .into_iter()
        .find(|r| r.template == memory::RoutineTemplate::MeetingPrep && r.enabled)
    else {
        return Ok(Vec::new());
    };
    store.prune_meeting_prep(now_unix_ms - KEEP_BRIEFS_MS)?;

    let prepared = store.prepared_event_ids()?;
    let mut runs = Vec::new();
    let lead_ms = (lead_minutes * 60_000.0).round() as i64;
    let due = crate::meetings::prep::due(meetings, &prepared, now_unix_ms, lead_minutes)
        .into_iter()
        .filter(|m| gate != RunGate::Failover || now_unix_ms >= m.start_unix_ms - lead_ms.min(PREP_FAILOVER_BEFORE_START_MS))
        .filter(|m| {
            !(left_to_runner && runner_can_prepare(m)) || now_unix_ms >= m.start_unix_ms - lead_ms.min(PREP_CLOUD_DEVICE_BEFORE_START_MS)
        });
    for meeting in due {
        // Read again for each meeting (cached until anything changes): a client excluded during
        // the batch is prepared locally for the rest of it (fix round 3).
        let filter = crate::exclusion::context_filter(store);
        // Classify first, by the shared predicate: the title or attendees name the client, an
        // attendee address (from the attendee details) is a client contact's, or the calendar
        // event is filed under the client.
        let mut attendees = meeting.attendees.clone();
        attendees.extend(meeting.attendee_details.iter().filter_map(|a| a.email.clone()));
        let local_only = crate::exclusion::classify_with(&filter, &meeting.title, &attendees)
            || filter.excludes_event(&meeting.id, &meeting.title, meeting.start_unix_ms);
        let mut context = store.gather_prep_context(&meeting.attendees)?;
        if !local_only {
            leave_out_excluded(&filter, &mut context);
        }
        // What the brief is built from (fix round 4, S2): the event and each earlier meeting or
        // thread. A source with neither records an input that is never clean.
        let inputs: Vec<String> = std::iter::once(memory::topics::exclusion::input_ref("event", &meeting.id))
            .chain(context.sources.iter().map(|s| match (s.meeting_id, s.thread_id) {
                (Some(id), _) => memory::topics::exclusion::input_ref("meeting", id),
                (None, Some(id)) => memory::topics::exclusion::input_ref("thread", id),
                (None, None) => memory::topics::exclusion::input_ref("event", ""),
            }))
            .collect();
        let (brief, provider, model) = if context.sources.is_empty() {
            (llm::meeting_prep::deterministic_brief(&meeting.attendees, &context), "none".to_string(), String::new())
        } else {
            let prompts = prep_prompts(store, &meeting, &context, profile, lang);
            let Some(answer) = complete(&prompts, local_only) else {
                let reason = "no model was available to write the brief";
                store.record_summarize_error("meeting_prep", reason, now_unix_ms);
                // Only a record: a write that fails here must not stop prep for the other meetings.
                let _ = record_failure_once(store, routine.id, &meeting, reason, reason, now_unix_ms);
                continue;
            };
            match llm::meeting_prep::parse_brief(&answer.text, &meeting.title, &meeting.attendees, &context) {
                Ok(brief) => (brief, answer.provider, answer.model),
                Err(e) => {
                    let detail = e.to_string();
                    store.record_summarize_error("meeting_prep", &detail, now_unix_ms);
                    // Only a record: a write that fails here must not stop prep for the other meetings.
                    // The run's line shows a plain reason; the model's error stays in its JSON.
                    let _ = record_failure_once(store, routine.id, &meeting, UNREADABLE_ANSWER, &detail, now_unix_ms);
                    continue;
                }
            }
        };

        let Ok(brief_json) = serde_json::to_string(&brief) else { continue };
        store.save_meeting_prep(&memory::prep::MeetingPrepRow {
            event_id: memory::prep::prep_key(&meeting.id, meeting.start_unix_ms),
            title: meeting.title.clone(),
            start_unix_ms: meeting.start_unix_ms,
            generated_at_unix_ms: now_unix_ms,
            brief_json,
            provider,
            model,
        })?;
        let new_run = memory::NewRoutineRun {
            routine_id: routine.id,
            ran_at_unix_ms: now_unix_ms,
            status: memory::RunStatus::Success,
            output_summary: format!("Prep ready for {}", meeting.title),
            output_json: serde_json::json!({
                "event_id": meeting.id,
                "title": meeting.title,
                "start_unix_ms": meeting.start_unix_ms,
            })
            .to_string(),
        };
        let run_id = store.insert_routine_run(&new_run)?;
        // The run names the meeting: clean only when the brief was built from filtered material.
        let provenance = if local_only {
            memory::topics::exclusion::UNFILTERED_PROVENANCE.to_string()
        } else {
            crate::exclusion::provenance_for(store, &filter, inputs)
        };
        store.set_routine_run_provenance(run_id, &provenance)?;
        runs.push(memory::RoutineRun {
            id: run_id,
            routine_id: routine.id,
            ran_at_unix_ms: new_run.ran_at_unix_ms,
            status: new_run.status,
            output_summary: new_run.output_summary,
            output_json: new_run.output_json,
        });
    }
    Ok(runs)
}

/// Removes the earlier meetings and threads of an excluded client from a brief's context.
fn leave_out_excluded(filter: &llm::ContextFilter, context: &mut memory::prep::PrepContext) {
    if !filter.is_active() {
        return;
    }
    let material = filter.material();
    context.sources.retain(|s| {
        let filed = match material {
            None => true,
            Some(m) => {
                s.meeting_id.is_some_and(|id| m.meetings.contains(&id)) || s.thread_id.is_some_and(|id| m.threads.contains(&id))
            }
        };
        !(filed || filter.names_client(&format!("{}\n{}\n{}", s.title, s.attendee, s.text)))
    });
}

/// Both forms of one meeting's prompt (see [`PrepPrompts`]).
fn prep_prompts(
    store: &memory::Store,
    meeting: &QualifyingMeeting,
    context: &memory::prep::PrepContext,
    profile: &str,
    lang: &str,
) -> PrepPrompts {
    let full = llm::meeting_prep::build_prompt(&meeting.title, &meeting.attendees, context, profile, lang);
    let from_google_calendar = meeting.source == crate::connectors::calendar::MeetingSource::GoogleCalendar;
    let without_google = (!from_google_calendar).then(|| {
        let sources: Vec<memory::prep::PrepSource> = context
            .sources
            .iter()
            .filter(|s| match s.kind {
                memory::prep::PrepSourceKind::Email => false,
                // An earlier meeting may have been scheduled from Google Calendar (its title
                // and attendees are then Google user data); one with no recorded source
                // counts as that too.
                memory::prep::PrepSourceKind::Meeting => {
                    s.meeting_id.is_some_and(|id| !store.meeting_may_hold_google_calendar_data(id))
                }
            })
            .cloned()
            .collect();
        // "Last spoke" may come from an email; without them it is the latest kept meeting.
        let last_interaction = context
            .last_interaction
            .iter()
            .map(|l| memory::prep::LastInteraction {
                attendee: l.attendee.clone(),
                ts_unix_ms: sources.iter().filter(|s| s.attendee == l.attendee).map(|s| s.ts_unix_ms).max(),
            })
            .collect();
        let kept = memory::prep::PrepContext { sources, last_interaction };
        llm::meeting_prep::build_prompt(&meeting.title, &meeting.attendees, &kept, profile, lang)
    });
    PrepPrompts { full, without_google }
}

/// What a failed run says when the model answered but its brief could not be read (cut off, or not
/// the JSON asked for). The technical error is kept in the run's `error` field, not shown. Shown in
/// Automations as "Prep failed for <title>: <this>".
pub(crate) const UNREADABLE_ANSWER: &str = "the model's answer could not be read. Whimbrel will try again.";

/// How many of the routine's newest runs are searched for an earlier failure of the same meeting.
const FAILURE_LOOKBACK_RUNS: usize = 200;

/// Records a `failed` Meeting Prep run for `meeting`, once: the tick retries every minute until
/// the meeting starts, and a run per retry would bury the list. The run is not returned to the
/// shell, so no "Prep ready" notification is posted for it; it shows in Routines with `reason`.
fn record_failure_once(
    store: &memory::Store,
    routine_id: i64,
    meeting: &QualifyingMeeting,
    reason: &str,
    detail: &str,
    now_unix_ms: i64,
) -> rusqlite::Result<()> {
    let already = store.recent_routine_runs(routine_id, FAILURE_LOOKBACK_RUNS)?.into_iter().any(|r| {
        r.status == memory::RunStatus::Failed
            && serde_json::from_str::<serde_json::Value>(&r.output_json).is_ok_and(|j| {
                j["event_id"] == meeting.id.as_str() && j["start_unix_ms"] == meeting.start_unix_ms
            })
    });
    if already {
        return Ok(());
    }
    store.insert_routine_run(&memory::NewRoutineRun {
        routine_id,
        ran_at_unix_ms: now_unix_ms,
        status: memory::RunStatus::Failed,
        output_summary: format!("Prep failed for {}: {}", meeting.title, reason),
        output_json: serde_json::json!({
            "event_id": meeting.id,
            "title": meeting.title,
            "start_unix_ms": meeting.start_unix_ms,
            "error": detail,
        })
        .to_string(),
    })?;
    Ok(())
}

/// [`run`] with the user's real model chain: the spend caps and Local-only mode are
/// whatever `build_chain` and `check_spend_cap` already enforce for the other routines.
pub fn run_with_chain(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    ollama_model: &str,
    routing: &crate::routing::RoutingConfig,
    gate: impl Into<RunGate>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    prep_on_chain(store, meetings, now_unix_ms, lead_minutes, ollama_model, routing, gate.into(), None, None)
}

/// [`run_with_chain`] on a device of an account with the cloud runner: with Meeting Prep flagged in
/// `cloud`, this device prepares a meeting the runner can prepare (one from a calendar that is not
/// Google's) only from [`PREP_CLOUD_DEVICE_BEFORE_START_MS`] before it starts and only when no brief
/// has synced in for it; a Google Calendar or detected meeting is prepared at lead time as before.
/// `None` is [`run_with_chain`].
#[allow(clippy::too_many_arguments)]
pub fn run_with_chain_cloud(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    ollama_model: &str,
    routing: &crate::routing::RoutingConfig,
    gate: impl Into<RunGate>,
    cloud: Option<&crate::routine_runs::CloudPolicy>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    prep_on_chain(store, meetings, now_unix_ms, lead_minutes, ollama_model, routing, gate.into(), None, cloud)
}

/// The cloud runner's entry: [`run_with_chain`] with each chain link's client made by `transport`
/// when it is set ([`crate::routing::with_transport`]); the chain, the spend cap, the budgets and the
/// exclusion gate are the same. `None` is [`run_with_chain`].
#[allow(clippy::too_many_arguments)]
pub fn run_with_chain_transport(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    ollama_model: &str,
    routing: &crate::routing::RoutingConfig,
    gate: impl Into<RunGate>,
    transport: Option<&crate::routing::Transport>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    prep_on_chain(store, meetings, now_unix_ms, lead_minutes, ollama_model, routing, gate.into(), transport, None)
}

#[allow(clippy::too_many_arguments)]
fn prep_on_chain(
    store: &memory::Store,
    meetings: &[QualifyingMeeting],
    now_unix_ms: i64,
    lead_minutes: f64,
    ollama_model: &str,
    routing: &crate::routing::RoutingConfig,
    gate: RunGate,
    transport: Option<&crate::routing::Transport>,
    cloud: Option<&crate::routine_runs::CloudPolicy>,
) -> rusqlite::Result<Vec<memory::RoutineRun>> {
    let cap_config = routing.spend_cap_config();
    let policy = routing.google_data_policy();
    let mut complete = |prompts: &PrepPrompts, local_only: bool| -> Option<Completed> {
        if llm::check_spend_cap(store, &cap_config, None, Some("routine"), now_unix_ms).is_err() {
            return None;
        }
        // Built per meeting: spend from the previous one can put a provider over budget. An
        // excluded client's meeting gets on-device links only (none: no brief is written).
        let chain = if local_only {
            crate::routing::build_local_chain(ollama_model, routing)
        } else {
            crate::routing::build_chain_for(llm::TaskKind::MeetingPrep, ollama_model, routing, &crate::exclusion::current_gate(store))
        };
        let chain = match transport {
            Some(t) => crate::routing::with_transport(store, chain, t),
            None => chain,
        };
        let chain = crate::budget::apply_budgets(store, chain, false, now_unix_ms).ok()?;
        let (completion, link) = llm::try_chain(&chain, |link| {
            // Limited Use: each link gets the prompt it may receive.
            if llm::limited_use::link_may_receive_google_data(link, policy) {
                link.client.complete(&prompts.full)
            } else {
                match &prompts.without_google {
                    Some(prompt) => link.client.complete(prompt),
                    None => Err(llm::limited_use::withheld_from_link()),
                }
            }
        })?;
        crate::util::log_link_usage(store, link, "routine", completion.token_usage);
        Some(Completed { text: completion.text, provider: link.provider.as_str().to_string(), model: link.model.clone() })
    };
    run_gated_prompts_cloud(store, meetings, now_unix_ms, lead_minutes, &routing.profile, &routing.output_language, gate, cloud, &mut complete)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connectors::calendar::MeetingSource;
    use memory::{MeetingStatus, MeetingTrigger, NewMeeting, NewRoutine, RoutineTemplate};

    const MIN: i64 = 60_000;

    fn upcoming(id: &str, start: i64, attendees: &[&str]) -> QualifyingMeeting {
        QualifyingMeeting {
            id: id.into(),
            title: format!("{id} sync"),
            start_unix_ms: start,
            end_unix_ms: start + 30 * MIN,
            attendees: attendees.iter().map(|s| s.to_string()).collect(),
            attendee_details: Vec::new(),
            conference_link: None,
            source: MeetingSource::GoogleCalendar,
            app_bundle_id: None,
            organizer_email: None,
            organizer_name: None,
            self_is_organizer: false,
            self_response: None,
        }
    }

    /// A store with the Meeting Prep routine present, enabled or not.
    fn store(enabled: bool) -> memory::Store {
        let store = memory::Store::open_in_memory().unwrap();
        store
            .insert_routine(&NewRoutine {
                name: "Meeting Prep".into(),
                template: RoutineTemplate::MeetingPrep,
                schedule_hhmm: "00:00".into(),
                enabled,
            })
            .unwrap();
        store
    }

    fn earlier_meeting_with(store: &memory::Store, who: &str) {
        let id = store
            .insert_meeting(&NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 1_000,
                end_unix_ms: Some(2_000),
                title: "Acme kickoff".into(),
                attendees: vec![who.into()],
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        store.update_meeting_summary(id, "Kicked off", &[], &[], &[], "ollama", "m").unwrap();
    }

    fn good_answer() -> Completed {
        Completed {
            text: r#"{"summary":{"text":"Follow up.","sources":["M1"]},"attendees":[],"open_items":[],"open_questions":[]}"#.into(),
            provider: "ollama".into(),
            model: "gemma4:12b".into(),
        }
    }

    fn prep_source(id: &str, kind: memory::prep::PrepSourceKind, text: &str, ts: i64) -> memory::prep::PrepSource {
        memory::prep::PrepSource {
            id: id.into(),
            kind,
            title: id.into(),
            ts_unix_ms: ts,
            attendee: "Ben Lawrick".into(),
            text: text.into(),
            meeting_id: None,
            thread_id: None,
        }
    }

    /// Limited Use: a link that may not receive Google user data gets the brief without the
    /// Gmail sources, and nothing at all for a meeting that came from Google Calendar.
    #[test]
    fn the_prompt_without_google_drops_email_sources_and_google_calendar_meetings() {
        use memory::prep::{LastInteraction, PrepContext, PrepSourceKind};
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let earlier = store.recent_meetings(10).unwrap()[0].id;
        assert!(store.set_meeting_calendar_source(earlier, memory::limited_use::CALENDAR_SOURCE_OTHER).unwrap());
        let mut meeting_source = prep_source("M1", PrepSourceKind::Meeting, "MEETINGTEXT kickoff", 1_000);
        meeting_source.meeting_id = Some(earlier);
        let context = PrepContext {
            sources: vec![
                meeting_source,
                prep_source("E1", PrepSourceKind::Email, "GMAILTEXT pricing", 9_000),
            ],
            last_interaction: vec![LastInteraction { attendee: "Ben Lawrick".into(), ts_unix_ms: Some(9_000) }],
        };
        let mut apple = upcoming("evt-1", 100 * MIN, &["Ben Lawrick"]);
        apple.source = MeetingSource::Calendar;
        let p = prep_prompts(&store, &apple, &context, "", "");
        assert!(p.full.contains("GMAILTEXT") && p.full.contains("MEETINGTEXT"));
        let without = p.without_google.unwrap();
        assert!(!without.contains("GMAILTEXT") && without.contains("MEETINGTEXT"), "{without}");

        let google = upcoming("evt-2", 100 * MIN, &["Ben Lawrick"]);
        assert!(prep_prompts(&store, &google, &context, "", "").without_google.is_none());
    }

    /// Limited Use: an earlier meeting that came from Google Calendar (or whose calendar is
    /// unknown) is left out of the prompt for a link that may not receive Google data; one
    /// from another calendar stays.
    #[test]
    fn the_prompt_without_google_drops_earlier_meetings_from_google_calendar() {
        use memory::limited_use::{CALENDAR_SOURCE_GOOGLE, CALENDAR_SOURCE_OTHER};
        let without_google = |source: Option<&str>| {
            let store = store(true);
            earlier_meeting_with(&store, "Ben Lawrick");
            if let Some(source) = source {
                let id = store.recent_meetings(10).unwrap()[0].id;
                assert!(store.set_meeting_calendar_source(id, source).unwrap());
            }
            let mut apple = upcoming("evt-1", 100 * MIN, &["Ben Lawrick"]);
            apple.source = MeetingSource::Calendar;
            let seen = std::cell::RefCell::new(None);
            run_gated_prompts(&store, &[apple], 99 * MIN, 5.0, "", "", RunGate::Full, &mut |p: &PrepPrompts| {
                *seen.borrow_mut() = p.without_google.clone();
                Some(good_answer())
            })
            .unwrap();
            let prompt = seen.into_inner();
            prompt.expect("an Apple Calendar meeting has a prompt without Google data")
        };
        assert!(without_google(Some(CALENDAR_SOURCE_OTHER)).contains("Acme kickoff"));
        assert!(!without_google(Some(CALENDAR_SOURCE_GOOGLE)).contains("Acme kickoff"));
        // Created with no calendar event to match: the source is unknown, so it is held.
        assert!(!without_google(None).contains("Acme kickoff"));
    }

    fn never(_: &str) -> Option<Completed> {
        panic!("the model must not be called")
    }

    #[test]
    fn a_due_meeting_gets_a_brief_stored_once_and_a_run_recorded() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-1", 100 * MIN, &["Ben Lawrick"])];
        let mut calls = 0;
        let mut model = |_: &str| {
            calls += 1;
            Some(good_answer())
        };

        let runs = run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut model).unwrap();

        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].output_summary, "Prep ready for evt-1 sync");
        let json: serde_json::Value = serde_json::from_str(&runs[0].output_json).unwrap();
        assert_eq!(json["event_id"], "evt-1");
        let stored = store.get_meeting_prep(&memory::prep::prep_key("evt-1", 100 * MIN)).unwrap().expect("stored per occurrence");
        assert_eq!(stored.event_id, "evt-1@6000000");
        assert_eq!((stored.provider.as_str(), stored.model.as_str()), ("ollama", "gemma4:12b"));
        assert!(stored.brief_json.contains("Follow up."));

        // The next tick finds it prepared: no second brief, no model call, no run.
        let again = run(&store, &meetings, 85 * MIN, 30.0, "", "", &mut never).unwrap();
        assert!(again.is_empty());
        assert_eq!(calls, 1);
    }

    #[test]
    fn the_profile_reaches_the_prep_prompt_only_when_set() {
        for (profile, expect) in [("Role: CFO", true), ("", false)] {
            let store = store(true);
            earlier_meeting_with(&store, "Ben Lawrick");
            let meetings = [upcoming("evt-p", 100 * MIN, &["Ben Lawrick"])];
            let mut seen = String::new();
            let mut model = |prompt: &str| {
                seen = prompt.to_string();
                Some(good_answer())
            };
            run(&store, &meetings, 80 * MIN, 30.0, profile, "", &mut model).unwrap();
            assert_eq!(seen.contains("About the user") && seen.contains("Role: CFO"), expect, "{seen}");
            assert_eq!(seen.contains("About the user"), expect);
        }
    }

    #[test]
    fn with_no_history_no_model_is_called_and_the_brief_says_so() {
        let store = store(true);
        let meetings = [upcoming("evt-2", 100 * MIN, &["Stranger"])];

        let runs = run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut never).unwrap();

        assert_eq!(runs.len(), 1);
        let stored = store.get_meeting_prep(&memory::prep::prep_key("evt-2", 100 * MIN)).unwrap().unwrap();
        assert!(stored.brief_json.contains("No earlier meetings or email with these people."));
        assert_eq!(stored.provider, "none");
    }

    #[test]
    fn with_the_routine_disabled_nothing_happens() {
        let store = store(false);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-3", 100 * MIN, &["Ben Lawrick"])];

        let runs = run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut never).unwrap();

        assert!(runs.is_empty());
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-3", 100 * MIN)).unwrap().is_none());
    }

    #[test]
    fn with_no_routine_row_at_all_nothing_happens() {
        let store = memory::Store::open_in_memory().unwrap();
        let meetings = [upcoming("evt-4", 100 * MIN, &["Ben"])];
        assert!(run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut never).unwrap().is_empty());
    }

    #[test]
    fn a_missing_model_stores_nothing_records_why_and_retries_next_tick() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-5", 100 * MIN, &["Ben Lawrick"])];

        let mut none = |_: &str| -> Option<Completed> { None };
        assert!(run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut none).unwrap().is_empty());
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-5", 100 * MIN)).unwrap().is_none(), "nothing stored: it will retry");

        let mut ok = |_: &str| Some(good_answer());
        assert_eq!(run(&store, &meetings, 81 * MIN, 30.0, "", "", &mut ok).unwrap().len(), 1, "prepared on the next tick");
    }

    #[test]
    fn a_failed_prep_is_recorded_once_per_meeting_as_a_failed_run_with_its_reason() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let routine_id = store.list_routines().unwrap()[0].id;
        let meetings = [upcoming("evt-9", 100 * MIN, &["Ben Lawrick"])];
        let failed = |store: &memory::Store| {
            store
                .recent_routine_runs(routine_id, 50)
                .unwrap()
                .into_iter()
                .filter(|r| r.status == memory::RunStatus::Failed)
                .collect::<Vec<_>>()
        };

        let mut none = |_: &str| -> Option<Completed> { None };
        assert!(run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut none).unwrap().is_empty(), "a failure is not handed to the shell");
        let runs = failed(&store);
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].output_summary, "Prep failed for evt-9 sync: no model was available to write the brief");
        let json: serde_json::Value = serde_json::from_str(&runs[0].output_json).unwrap();
        assert_eq!((json["event_id"].as_str(), json["start_unix_ms"].as_i64()), (Some("evt-9"), Some(100 * MIN)));

        // The retry a minute later fails again, with a different reason: still one failed run.
        let mut garbled = |_: &str| Some(Completed { text: "sorry".into(), provider: "ollama".into(), model: "m".into() });
        run(&store, &meetings, 81 * MIN, 30.0, "", "", &mut garbled).unwrap();
        assert_eq!(failed(&store).len(), 1);

        // Another meeting's failure is its own run.
        let other = [upcoming("evt-10", 100 * MIN, &["Ben Lawrick"])];
        run(&store, &other, 82 * MIN, 30.0, "", "", &mut garbled).unwrap();
        assert_eq!(failed(&store).len(), 2);
        assert_eq!(
            failed(&store)[0].output_summary,
            format!("Prep failed for evt-10 sync: {UNREADABLE_ANSWER}"),
            "no model error text in the line people read"
        );
        let json: serde_json::Value = serde_json::from_str(&failed(&store)[0].output_json).unwrap();
        assert!(json["error"].as_str().unwrap().contains("no JSON object"), "the detail is kept for diagnosis");

        // It shows in the Routines list, and a later success still lands.
        assert!(store.recent_routine_runs_across_all(50).unwrap().iter().any(|r| r.status == memory::RunStatus::Failed));
        let mut ok = |_: &str| Some(good_answer());
        assert_eq!(run(&store, &meetings, 83 * MIN, 30.0, "", "", &mut ok).unwrap().len(), 1);
    }

    #[test]
    fn an_unparseable_answer_stores_nothing() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-6", 100 * MIN, &["Ben Lawrick"])];
        let mut garbled = |_: &str| Some(Completed { text: "sorry".into(), provider: "ollama".into(), model: "m".into() });

        assert!(run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut garbled).unwrap().is_empty());
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-6", 100 * MIN)).unwrap().is_none());
    }

    #[test]
    fn briefs_for_long_past_meetings_are_pruned() {
        let store = store(true);
        store
            .save_meeting_prep(&memory::prep::MeetingPrepRow {
                event_id: "old".into(),
                title: "Old".into(),
                start_unix_ms: 1_000,
                generated_at_unix_ms: 1_000,
                brief_json: "{}".into(),
                provider: "none".into(),
                model: String::new(),
            })
            .unwrap();
        let now = 30 * 24 * 60 * MIN;
        run(&store, &[], now, 30.0, "", "", &mut never).unwrap();
        assert!(store.get_meeting_prep("old").unwrap().is_none());
    }

    #[test]
    fn failover_acts_only_in_the_last_ten_minutes_before_the_meeting() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-f", 100 * MIN, &["Ben Lawrick"])];
        let mut model = |_: &str| Some(good_answer());
        // Window opens at 70; a secondary with the same lead still waits for the primary.
        assert!(run_gated(&store, &meetings, 89 * MIN, 30.0, "", "", RunGate::Failover, &mut model).unwrap().is_empty());
        assert_eq!(run_gated(&store, &meetings, 90 * MIN, 30.0, "", "", RunGate::Failover, &mut model).unwrap().len(), 1);
    }

    #[test]
    fn failover_ignores_a_longer_lead_on_this_device_and_a_short_lead_still_applies() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-l", 100 * MIN, &["Ben Lawrick"])];
        let mut model = |_: &str| Some(good_answer());
        // This device's lead is 60 (window open since 40): still not before minute 90.
        assert!(run_gated(&store, &meetings, 50 * MIN, 60.0, "", "", RunGate::Failover, &mut model).unwrap().is_empty());
        // A 5-minute lead opens at 95 and bounds it from below.
        assert!(run_gated(&store, &meetings, 94 * MIN, 5.0, "", "", RunGate::Failover, &mut model).unwrap().is_empty());
        assert_eq!(run_gated(&store, &meetings, 95 * MIN, 5.0, "", "", RunGate::Failover, &mut model).unwrap().len(), 1);
    }

    #[test]
    fn a_peer_brief_under_another_calendar_id_counts_as_prepared_and_is_aliased() {
        let store = store(true);
        store.set_own_device_id("dev-a");
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-i", 100 * MIN, &["Ben Lawrick"])];
        store
            .apply_synced_meeting_prep(&memory::prep::MeetingPrepRow {
                event_id: "google-id".into(), title: "evt-i sync".into(), start_unix_ms: 100 * MIN, generated_at_unix_ms: 71 * MIN,
                brief_json: "{}".into(), provider: "p".into(), model: "m".into(),
            })
            .unwrap();
        for gate in [RunGate::Full, RunGate::Failover] {
            assert!(run_gated(&store, &meetings, 95 * MIN, 30.0, "", "", gate, &mut never).unwrap().is_empty());
        }
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-i", 100 * MIN)).unwrap().is_some(), "Today looks the brief up by the local id");
        assert!(store.list_outbox_operations().unwrap().is_empty());
    }

    #[test]
    fn a_recurring_meeting_gets_a_fresh_brief_for_each_occurrence() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let week = 7 * 24 * 60 * MIN;
        let mut model = |_: &str| Some(good_answer());
        let first = [upcoming("series", 100 * MIN, &["Ben Lawrick"])];
        assert_eq!(run(&store, &first, 80 * MIN, 30.0, "", "", &mut model).unwrap().len(), 1);
        // Same calendar id a week later (EventKit shares it across a series).
        let next = [upcoming("series", 100 * MIN + week, &["Ben Lawrick"])];
        assert_eq!(run(&store, &next, 80 * MIN + week, 30.0, "", "", &mut model).unwrap().len(), 1, "not skipped as prepared");
        let row = store.get_meeting_prep(&memory::prep::prep_key("series", 100 * MIN + week)).unwrap().unwrap();
        assert_eq!(row.start_unix_ms, 100 * MIN + week, "not last week's brief");
        assert_eq!(store.get_meeting_prep("series").unwrap().unwrap().start_unix_ms, 100 * MIN + week, "bare id: newest occurrence");
    }

    #[test]
    fn a_brief_stored_under_the_bare_event_id_still_counts_and_is_found_by_key() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        store
            .save_meeting_prep(&memory::prep::MeetingPrepRow {
                event_id: "legacy".into(), title: "legacy sync".into(), start_unix_ms: 100 * MIN, generated_at_unix_ms: 75 * MIN,
                brief_json: "{}".into(), provider: "p".into(), model: "m".into(),
            })
            .unwrap();
        let meetings = [upcoming("legacy", 100 * MIN, &["Ben Lawrick"])];
        assert!(run(&store, &meetings, 80 * MIN, 30.0, "", "", &mut never).unwrap().is_empty());
        assert_eq!(store.get_meeting_prep(&memory::prep::prep_key("legacy", 100 * MIN)).unwrap().unwrap().event_id, "legacy");
        assert!(store.get_meeting_prep(&memory::prep::prep_key("legacy", 200 * MIN)).unwrap().is_none(), "another occurrence");
    }

    #[test]
    fn full_runs_at_once_and_off_never_runs() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-g", 100 * MIN, &["Ben Lawrick"])];
        assert!(run_gated(&store, &meetings, 71 * MIN, 30.0, "", "", RunGate::Off, &mut never).unwrap().is_empty());
        let mut model = |_: &str| Some(good_answer());
        assert_eq!(run_gated(&store, &meetings, 71 * MIN, 30.0, "", "", RunGate::Full, &mut model).unwrap().len(), 1);
    }

    #[test]
    fn a_synced_brief_suppresses_failover() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [upcoming("evt-h", 100 * MIN, &["Ben Lawrick"])];
        store
            .apply_synced_meeting_prep(&memory::prep::MeetingPrepRow {
                event_id: "evt-h".into(), title: "evt-h sync".into(), start_unix_ms: 100 * MIN, generated_at_unix_ms: 71 * MIN,
                brief_json: "{}".into(), provider: "p".into(), model: "m".into(),
            })
            .unwrap();
        assert!(run_gated(&store, &meetings, 95 * MIN, 30.0, "", "", RunGate::Failover, &mut never).unwrap().is_empty());
    }

    fn cloud(templates: &[&str]) -> crate::routine_runs::CloudPolicy {
        crate::routine_runs::CloudPolicy { cloud_templates: templates.iter().map(|t| t.to_string()).collect(), ..Default::default() }
    }

    /// [`run_gated`] on a device with `policy`.
    fn run_on_device(
        store: &memory::Store,
        meetings: &[QualifyingMeeting],
        now: i64,
        policy: Option<&crate::routine_runs::CloudPolicy>,
        complete: &mut dyn FnMut(&str) -> Option<Completed>,
    ) -> Vec<memory::RoutineRun> {
        run_gated_prompts_cloud(store, meetings, now, 30.0, "", "", RunGate::Full, policy, &mut |p: &PrepPrompts, _| complete(&p.full)).unwrap()
    }

    /// An upcoming meeting from `source` (the shared fixture's is Google Calendar).
    fn from(source: MeetingSource, id: &str, start: i64) -> QualifyingMeeting {
        QualifyingMeeting { source, ..upcoming(id, start, &["Ben Lawrick"]) }
    }

    /// A meeting the runner can prepare: from a calendar that is not Google's (it syncs as an
    /// `apple_calendar` event, which the runner pulls).
    fn non_google(id: &str, start: i64) -> QualifyingMeeting {
        from(MeetingSource::Calendar, id, start)
    }

    #[test]
    fn a_cloud_flagged_meeting_prep_is_skipped_on_the_device_when_the_runner_is_working() {
        let store = store(true);
        store.set_own_device_id("dev-a");
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [non_google("evt-c", 100 * MIN)];
        let flagged = cloud(&["meeting_prep"]);
        // The lead window is open from minute 70, but the runner prepares it.
        assert!(run_on_device(&store, &meetings, 71 * MIN, Some(&flagged), &mut never).is_empty());
        assert!(run_on_device(&store, &meetings, 94 * MIN, Some(&flagged), &mut never).is_empty());
        // The runner's brief syncs in under its own calendar id: the device never makes a second one.
        store
            .apply_synced_meeting_prep(&memory::prep::MeetingPrepRow {
                event_id: "runner-id".into(), title: "evt-c sync".into(), start_unix_ms: 100 * MIN, generated_at_unix_ms: 72 * MIN,
                brief_json: "{}".into(), provider: "p".into(), model: "m".into(),
            })
            .unwrap();
        assert!(run_on_device(&store, &meetings, 96 * MIN, Some(&flagged), &mut never).is_empty());
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-c", 100 * MIN)).unwrap().is_some(), "the runner's brief shows here");
    }

    #[test]
    fn the_device_prepares_a_flagged_meeting_that_starts_in_five_minutes_with_no_synced_prep() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [non_google("evt-d", 100 * MIN)];
        let flagged = cloud(&["meeting_prep"]);
        let mut model = |_: &str| Some(good_answer());
        assert!(run_on_device(&store, &meetings, 94 * MIN, Some(&flagged), &mut model).is_empty());
        assert_eq!(run_on_device(&store, &meetings, 95 * MIN, Some(&flagged), &mut model).len(), 1);
        assert!(run_on_device(&store, &meetings, 96 * MIN, Some(&flagged), &mut model).is_empty(), "once");
        // The device entry the apps call: with no history no model is needed.
        let store = self::store(true);
        let meetings = [non_google("evt-e", 100 * MIN)];
        let routing = crate::routing::RoutingConfig::default();
        assert!(run_with_chain_cloud(&store, &meetings, 71 * MIN, 30.0, "", &routing, RunGate::Full, Some(&flagged)).unwrap().is_empty());
        assert_eq!(run_with_chain_cloud(&store, &meetings, 95 * MIN, 30.0, "", &routing, RunGate::Full, Some(&flagged)).unwrap().len(), 1);
    }

    #[test]
    fn a_non_flagged_prep_is_unchanged() {
        let mut model = |_: &str| Some(good_answer());
        for meetings in [[non_google("evt-n", 100 * MIN)], [upcoming("evt-n", 100 * MIN, &["Ben Lawrick"])]] {
            for policy in [None, Some(cloud(&[])), Some(cloud(&["daily_brief", "eod_recap"]))] {
                let store = store(true);
                earlier_meeting_with(&store, "Ben Lawrick");
                assert_eq!(run_on_device(&store, &meetings, 71 * MIN, policy.as_ref(), &mut model).len(), 1, "{policy:?}");
            }
            // The device entry with no policy is `run_with_chain`.
            let routing = crate::routing::RoutingConfig::default();
            for policy in [None, Some(cloud(&["daily_brief"]))] {
                let store = store(true);
                assert_eq!(run_with_chain_cloud(&store, &meetings, 71 * MIN, 30.0, "", &routing, RunGate::Full, policy.as_ref()).unwrap().len(), 1);
            }
        }
    }

    /// The runner never pulls a Google Calendar event, so it can never prepare this meeting.
    #[test]
    fn a_google_calendar_meeting_is_prepared_on_the_device_at_lead_time_even_when_meeting_prep_is_cloud_flagged() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [from(MeetingSource::GoogleCalendar, "evt-g", 100 * MIN)];
        let flagged = cloud(&["meeting_prep"]);
        let mut model = |_: &str| Some(good_answer());
        assert!(run_on_device(&store, &meetings, 69 * MIN, Some(&flagged), &mut model).is_empty(), "lead not open yet");
        assert_eq!(run_on_device(&store, &meetings, 71 * MIN, Some(&flagged), &mut model).len(), 1);
        // Through the device entry too.
        let store = self::store(true);
        let routing = crate::routing::RoutingConfig::default();
        assert_eq!(run_with_chain_cloud(&store, &meetings, 71 * MIN, 30.0, "", &routing, RunGate::Full, Some(&flagged)).unwrap().len(), 1);
    }

    /// A meeting with no calendar source (one detected from a meeting app) never syncs as a calendar
    /// event, so the runner cannot prepare it either.
    #[test]
    fn a_sourceless_meeting_is_prepared_on_the_device_as_before() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        let meetings = [from(MeetingSource::Detected, "evt-s", 100 * MIN)];
        let mut model = |_: &str| Some(good_answer());
        assert_eq!(run_on_device(&store, &meetings, 71 * MIN, Some(&cloud(&["meeting_prep"])), &mut model).len(), 1);
    }

    #[test]
    fn a_non_google_meeting_is_skipped_on_the_device_while_the_runner_can_do_it() {
        let store = store(true);
        earlier_meeting_with(&store, "Ben Lawrick");
        // In one batch: the Google meeting is prepared at lead time, the non-Google one is left to the runner.
        let meetings = [from(MeetingSource::GoogleCalendar, "evt-g2", 100 * MIN), non_google("evt-a2", 100 * MIN + 1_000)];
        let flagged = cloud(&["meeting_prep"]);
        let mut model = |_: &str| Some(good_answer());
        let ran = run_on_device(&store, &meetings, 71 * MIN, Some(&flagged), &mut model);
        assert_eq!(ran.len(), 1);
        assert!(ran[0].output_json.contains("evt-g2"), "{ran:?}");
        assert!(store.get_meeting_prep(&memory::prep::prep_key("evt-a2", 100 * MIN + 1_000)).unwrap().is_none());
        assert!(run_on_device(&store, &meetings, 94 * MIN, Some(&flagged), &mut model).is_empty());
    }
}
