//! The routine write-action round trip (M3.0 part 2, Task 7), moved from the
//! claim → build tool call → finalize/release logic in apps/macos
//! `RoutineScheduler.executeWriteAction`. Three phases, per ADR 0001: [`plan`] claims
//! the run and builds the connector call (Store only), the shell makes the MCP call
//! (network, no Store), then [`settle`] finalizes or releases (Store only). The 60 s
//! timer, token resolution, the `McpHost` call and notifications stay in the shell.

use agent::WriteActionPayload;
use memory::l10n::{keys, text};
use memory::{RoutineTemplate, RunStatus, Store};

/// Stored on a custom routine's run whose drafted action is anything but an email draft. Core keeps
/// English (`memory::l10n::text` falls back to this key); the shells show it translated.
pub const CUSTOM_ACTION_REFUSED: &str = "A custom routine may only propose an email draft. Nothing was done.";
/// Stored once the person opened a proposed email draft in Gmail. Whimbrel saved and sent nothing:
/// the shell opened Gmail's compose window in the browser (Mike, 2026-11-30, "Draft in Whimbrel, Open
/// in Gmail": saving to Gmail needs `gmail.compose`, which no current sign-in asks for).
pub const DRAFT_HANDED_OFF: &str = "Opened the draft \"{subject}\" to {to} in Gmail. Whimbrel did not send it.";

/// Everything the shell needs to make one connector call, plus the strings the
/// outcome is recorded with (kept here so both shells finalize identically).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PlannedAction {
    pub run_id: i64,
    /// `"google-calendar"` or `"gmail"`: which connector script to spawn.
    pub connector: String,
    pub tool: String,
    pub args_json: String,
    /// The env var the connector process reads its OAuth access token from.
    pub token_env: String,
    /// Surfaced when the shell has no usable token for `connector`.
    pub no_token_message: String,
    pub success_summary: String,
    pub terminal_failure_summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PlanResult {
    /// Already claimed by another approval, finalized, or rejected: a benign race.
    NotClaimable,
    /// The draft was unreadable; the run has been finalized as failed.
    Undecodable,
    /// A custom routine's run held an action other than an email draft (sending email, any calendar
    /// write): nothing is called and the run has been finalized as failed.
    Refused,
    /// An email draft: the shell has opened (or is opening) Gmail's compose window with it, and the
    /// run has been finalized as done. No connector is called, no token is needed, nothing is sent.
    HandedOff,
    Planned { plan: PlannedAction },
}

/// The real outcome of the shell's connector round trip. `Success` and
/// `TerminalFailure` mean the request reached Google (finalize); `RetryableFailure`
/// (Node.js missing, spawn/handshake failure) and `NoToken` mean nothing did (release,
/// so the draft survives).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolOutcome {
    Success { result_json: String },
    /// `reason` is what the connector said, for example "Gmail API returned 403 (insufficientPermissions)". It is
    /// kept after the run's summary (`failure_summary`) so the person, and whoever helps them, can see why. Older
    /// shells send none.
    TerminalFailure {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    RetryableFailure { reason: String },
    NoToken,
}

impl ToolOutcome {
    /// The stable code and params a shell localizes `Settled::user_message` from;
    /// `None` when there is no message. `connector` is the plan's (`"gmail"`, `"google-calendar"`).
    pub fn user_code(&self, connector: &str) -> Option<(&'static str, serde_json::Value)> {
        match self {
            ToolOutcome::RetryableFailure { reason } => Some(("action_retryable", serde_json::json!({ "reason": reason }))),
            ToolOutcome::NoToken => Some(("connector_not_connected", serde_json::json!({ "connector": connector }))),
            _ => None,
        }
    }

    /// `Settled::user_message` in `lang` (a UI language tag; `""` is English): the same text
    /// `settle` returns, for a shell that shows it in the user's language. `connector` is the
    /// plan's. `None` when there is no message.
    pub fn user_message_in(&self, connector: &str, lang: &str) -> Option<String> {
        match self {
            ToolOutcome::RetryableFailure { reason } => Some(text(lang, keys::ACTION_RETRYABLE, &[("reason", reason)])),
            ToolOutcome::NoToken => Some(text(lang, not_connected_key(connector), &[])),
            _ => None,
        }
    }
}

/// The most of a connector's error kept in a run's summary.
const MAX_REASON_CHARS: usize = 300;

/// A terminal failure's summary: the localized line, then the connector's reason in parentheses when there is one.
/// The reason is technical text from the connector (Google's status and error code), kept as it is in every
/// language, on one line and at most [`MAX_REASON_CHARS`] characters.
pub fn failure_summary(summary: &str, reason: Option<&str>) -> String {
    let reason = reason.map(|r| r.split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    let reason = reason.trim_end_matches('.');
    if reason.is_empty() {
        return summary.to_string();
    }
    let mut kept: String = reason.chars().take(MAX_REASON_CHARS).collect();
    if reason.chars().count() > MAX_REASON_CHARS {
        kept.push('…');
    }
    format!("{summary} ({kept})")
}

/// The "not connected" line for `connector` (`"gmail"` or `"google-calendar"`).
fn not_connected_key(connector: &str) -> &'static str {
    if connector == "gmail" { keys::GMAIL_NOT_CONNECTED } else { keys::CALENDAR_NOT_CONNECTED }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Settled {
    pub finalized: bool,
    /// What the shell shows when the run stays pending; `None` on success, on a
    /// terminal failure (already recorded), or when nothing needs surfacing.
    pub user_message: Option<String>,
}

/// Atomically claims `run_id`'s drafted action (only one caller wins, so a
/// double-tapped Approve or an overlapping auto-approve can never send twice) and
/// builds the connector call from the payload. `lang` is the output-language tag the
/// run's stored summaries are written in ("" is English).
pub fn plan(store: &Store, run_id: i64, lang: &str) -> rusqlite::Result<PlanResult> {
    let Some(payload_json) = store.claim_pending_action(run_id)? else {
        return Ok(PlanResult::NotClaimable);
    };
    let Ok(payload) = serde_json::from_str::<WriteActionPayload>(&payload_json) else {
        store.finalize_routine_run(run_id, RunStatus::Failed, text(lang, keys::ACTION_UNDECODABLE, &[]), "{}".into())?;
        return Ok(PlanResult::Undecodable);
    };
    // A custom routine may only propose a Gmail draft: never a send, never a calendar write (design
    // decision 4), whatever its run holds.
    if store.routine_template_for_run(run_id)? == Some(RoutineTemplate::Custom)
        && !matches!(payload, WriteActionPayload::CreateGmailDraft { .. })
    {
        store.finalize_routine_run(run_id, RunStatus::Failed, text(lang, CUSTOM_ACTION_REFUSED, &[]), "{}".into())?;
        return Ok(PlanResult::Refused);
    }
    // An email draft never reaches a connector: the person takes it to Gmail themselves.
    if let WriteActionPayload::CreateGmailDraft { to, subject, .. } = &payload {
        let summary = text(lang, DRAFT_HANDED_OFF, &[("subject", subject), ("to", to)]);
        store.finalize_routine_run(run_id, RunStatus::Success, summary, "{}".into())?;
        return Ok(PlanResult::HandedOff);
    }
    Ok(PlanResult::Planned { plan: build_plan(run_id, &payload, lang) })
}

fn build_plan(run_id: i64, payload: &WriteActionPayload, lang: &str) -> PlannedAction {
    match payload {
        WriteActionPayload::CreateCalendarEvent { title, start_unix_ms, end_unix_ms } => PlannedAction {
            run_id,
            connector: "google-calendar".into(),
            tool: "create_event".into(),
            // The connector's create_event schema takes full ISO 8601 datetimes with a
            // timezone (mcp-servers/google-calendar/src/index.ts).
            args_json: serde_json::json!({ "title": title, "start_iso": iso8601(*start_unix_ms), "end_iso": iso8601(*end_unix_ms) }).to_string(),
            token_env: "GOOGLE_CALENDAR_ACCESS_TOKEN".into(),
            no_token_message: text("", keys::CALENDAR_NOT_CONNECTED, &[]),
            success_summary: text(lang, keys::CALENDAR_ADDED, &[("title", title)]),
            terminal_failure_summary: text(lang, keys::CALENDAR_REJECTED, &[]),
        },
        WriteActionPayload::SendEmail { to, subject, body } => PlannedAction {
            run_id,
            connector: "gmail".into(),
            tool: "send_email".into(),
            args_json: serde_json::json!({ "to": to, "subject": subject, "body": body }).to_string(),
            token_env: "GMAIL_ACCESS_TOKEN".into(),
            no_token_message: text("", keys::GMAIL_NOT_CONNECTED, &[]),
            success_summary: text(lang, keys::EMAIL_SENT, &[("subject", subject), ("to", to)]),
            terminal_failure_summary: text(lang, keys::EMAIL_REJECTED, &[]),
        },
        // `plan` hands an email draft off before building anything; it never reaches here.
        WriteActionPayload::CreateGmailDraft { .. } => unreachable!("an email draft is handed off, not planned"),
    }
}

fn iso8601(unix_ms: i64) -> String {
    chrono::DateTime::<chrono::Utc>::from_timestamp_millis(unix_ms)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Records the outcome: finalize on success / terminal failure, release back to
/// `PendingApproval` otherwise (claiming never clears the draft, so nothing is lost).
pub fn settle(store: &Store, plan: &PlannedAction, outcome: &ToolOutcome) -> rusqlite::Result<Settled> {
    match outcome {
        ToolOutcome::Success { result_json } => {
            store.finalize_routine_run(plan.run_id, RunStatus::Success, plan.success_summary.clone(), result_json.clone())?;
            Ok(Settled { finalized: true, user_message: None })
        }
        ToolOutcome::TerminalFailure { reason } => {
            let summary = failure_summary(&plan.terminal_failure_summary, reason.as_deref());
            store.finalize_routine_run(plan.run_id, RunStatus::Failed, summary, "{}".into())?;
            Ok(Settled { finalized: true, user_message: None })
        }
        ToolOutcome::RetryableFailure { reason } => {
            store.release_claimed_routine_run(plan.run_id)?;
            Ok(Settled {
                finalized: false,
                user_message: Some(text("", keys::ACTION_RETRYABLE, &[("reason", reason)])),
            })
        }
        ToolOutcome::NoToken => {
            store.release_claimed_routine_run(plan.run_id)?;
            Ok(Settled { finalized: false, user_message: Some(plan.no_token_message.clone()) })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use memory::{NewPendingRoutineRun, NewRoutine, RoutineTemplate};

    fn seed_pending_run(store: &Store, payload_json: &str) -> i64 {
        let routine_id = store
            .insert_routine(&NewRoutine { name: "EOD".into(), template: RoutineTemplate::EodRecap, schedule_hhmm: "17:00".into(), enabled: true })
            .unwrap();
        store
            .insert_pending_routine_run(&NewPendingRoutineRun { routine_id, ran_at_unix_ms: 1, output_summary: "draft".into(), pending_action_json: payload_json.into() })
            .unwrap()
    }

    fn fetch_run(store: &Store, run_id: i64) -> memory::RoutineRun {
        store.search_routine_runs("", 100).unwrap().into_iter().find(|r| r.id == run_id).unwrap()
    }

    fn status(store: &Store, run_id: i64) -> RunStatus {
        fetch_run(store, run_id).status
    }

    fn seed_custom_pending_run(store: &Store, payload_json: &str) -> i64 {
        let routine_id = store
            .insert_custom_routine(&memory::custom_routine::CustomRoutineInput {
                name: "Follow-ups".into(),
                instructions: "Draft a follow-up.".into(),
                cadence: memory::custom_routine::CustomCadence::AfterMeeting,
                schedule_hhmm: "00:00".into(),
                sources: None,
                window: Default::default(),
                notify: true,
                propose_gmail_draft: true,
                enabled: true,
            })
            .unwrap();
        store
            .insert_pending_routine_run(&NewPendingRoutineRun { routine_id, ran_at_unix_ms: 1, output_summary: "draft".into(), pending_action_json: payload_json.into() })
            .unwrap()
    }

    #[test]
    fn a_custom_routine_may_only_propose_an_email_draft() {
        let store = Store::open_in_memory().unwrap();
        for refused in [
            r#"{"kind":"send_email","to":"a@b.c","subject":"s","body":"b"}"#,
            r#"{"kind":"create_calendar_event","title":"t","start_unix_ms":1,"end_unix_ms":2}"#,
        ] {
            let run_id = seed_custom_pending_run(&store, refused);
            assert_eq!(plan(&store, run_id, "").unwrap(), PlanResult::Refused, "{refused}");
            assert_eq!(status(&store, run_id), RunStatus::Failed);
            assert_eq!(fetch_run(&store, run_id).output_summary, CUSTOM_ACTION_REFUSED);
        }
    }

    #[test]
    fn an_email_draft_is_handed_off_and_never_planned_as_a_connector_call() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_custom_pending_run(&store, r#"{"kind":"create_gmail_draft","to":"ana@example.com","subject":"The deck","body":"Here it is."}"#);
        assert_eq!(plan(&store, run_id, "").unwrap(), PlanResult::HandedOff);
        assert_eq!(status(&store, run_id), RunStatus::Success, "done: the person took it to Gmail");
        assert_eq!(fetch_run(&store, run_id).output_summary, "Opened the draft \"The deck\" to ana@example.com in Gmail. Whimbrel did not send it.");
        assert_eq!(plan(&store, run_id, "").unwrap(), PlanResult::NotClaimable, "a second tap does nothing");
    }

    #[test]
    fn a_built_in_routine_keeps_its_send_and_calendar_actions() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@b.c","subject":"s","body":"b"}"#);
        assert_eq!(planned(plan(&store, run_id, "").unwrap()).tool, "send_email");
    }

    fn planned(result: PlanResult) -> PlannedAction {
        match result {
            PlanResult::Planned { plan } => plan,
            other => panic!("expected planned, got {other:?}"),
        }
    }

    #[test]
    fn plan_claims_and_maps_a_calendar_payload_to_create_event() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"create_calendar_event","title":"Sync \"quotes\"","start_unix_ms":1780000000000,"end_unix_ms":1780003600000}"#);
        let plan = planned(plan(&store, run_id, "").unwrap());
        assert_eq!(status(&store, run_id), RunStatus::Executing, "claimed");
        assert_eq!(plan.connector, "google-calendar");
        assert_eq!(plan.tool, "create_event");
        assert_eq!(plan.token_env, "GOOGLE_CALENDAR_ACCESS_TOKEN");
        let args: serde_json::Value = serde_json::from_str(&plan.args_json).unwrap();
        assert_eq!(args["title"], "Sync \"quotes\"");
        assert_eq!(args["start_iso"], "2026-05-28T20:26:40Z");
        assert_eq!(args["end_iso"], "2026-05-28T21:26:40Z");
        assert_eq!(plan.success_summary, "Added \"Sync \"quotes\"\" to your calendar.");
        assert!(plan.no_token_message.starts_with("Calendar isn't connected"));
        assert!(matches!(super::plan(&store, run_id, "").unwrap(), PlanResult::NotClaimable), "second claim loses");
    }

    #[test]
    fn persisted_strings_render_english_for_empty_lang() {
        let store = Store::open_in_memory().unwrap();
        let cal = planned(plan(&store, seed_pending_run(&store, r#"{"kind":"create_calendar_event","title":"{to}","start_unix_ms":0,"end_unix_ms":1000}"#), "").unwrap());
        assert_eq!(cal.success_summary, "Added \"{to}\" to your calendar.");
        assert_eq!(cal.terminal_failure_summary, "Google rejected the calendar event request.");
        assert_eq!(cal.no_token_message, "Calendar isn't connected, or needs to be reconnected. Check Settings → Connectors, then try Approve again.");
        let mail = planned(plan(&store, seed_pending_run(&store, r#"{"kind":"send_email","to":"a@x.com","subject":"S","body":"B"}"#), "").unwrap());
        assert_eq!(mail.no_token_message, "Gmail isn't connected, or needs to be reconnected. Check Settings → Connectors, then try Approve again.");
    }

    #[test]
    fn plan_maps_an_email_payload_to_send_email() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@x.com","subject":"Hi\nthere","body":"line1\nline2"}"#);
        let plan = planned(plan(&store, run_id, "").unwrap());
        assert_eq!((plan.connector.as_str(), plan.tool.as_str(), plan.token_env.as_str()), ("gmail", "send_email", "GMAIL_ACCESS_TOKEN"));
        let args: serde_json::Value = serde_json::from_str(&plan.args_json).unwrap();
        assert_eq!(args, serde_json::json!({"to":"a@x.com","subject":"Hi\nthere","body":"line1\nline2"}));
        assert_eq!(plan.success_summary, "Sent \"Hi\nthere\" to a@x.com.");
        assert_eq!(plan.terminal_failure_summary, "Google rejected the email send request.");
    }

    #[test]
    fn plan_finalizes_an_undecodable_draft_as_failed() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"teleport"}"#);
        assert!(matches!(plan(&store, run_id, "").unwrap(), PlanResult::Undecodable));
        let run = fetch_run(&store, run_id);
        assert_eq!(run.status, RunStatus::Failed);
        assert_eq!(run.output_summary, "Couldn't read the drafted action.");
        assert!(store.pending_routine_runs().unwrap().is_empty());
    }

    #[test]
    fn settle_success_and_terminal_failure_finalize() {
        let store = Store::open_in_memory().unwrap();
        let a = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@x.com","subject":"S","body":"B"}"#);
        let plan_a = planned(plan(&store, a, "").unwrap());
        let settled = settle(&store, &plan_a, &ToolOutcome::Success { result_json: r#"{"id":"m1"}"#.into() }).unwrap();
        assert_eq!(settled, Settled { finalized: true, user_message: None });
        let run = fetch_run(&store, a);
        assert_eq!((run.status, run.output_summary.as_str(), run.output_json.as_str()), (RunStatus::Success, "Sent \"S\" to a@x.com.", r#"{"id":"m1"}"#));

        let b = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@x.com","subject":"S","body":"B"}"#);
        let plan_b = planned(plan(&store, b, "").unwrap());
        assert!(settle(&store, &plan_b, &ToolOutcome::TerminalFailure { reason: None }).unwrap().finalized);
        let run_b = fetch_run(&store, b);
        assert_eq!((run_b.status, run_b.output_summary.as_str()), (RunStatus::Failed, "Google rejected the email send request."));
    }

    #[test]
    fn settle_retryable_failure_and_no_token_release_the_draft_with_a_message() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"create_calendar_event","title":"T","start_unix_ms":0,"end_unix_ms":1000}"#);
        let plan = planned(plan(&store, run_id, "").unwrap());
        let settled = settle(&store, &plan, &ToolOutcome::RetryableFailure { reason: "Node.js isn't installed on this Mac.".into() }).unwrap();
        assert!(!settled.finalized);
        assert_eq!(settled.user_message.as_deref(), Some("Couldn't complete this action just now (Node.js isn't installed on this Mac.). It's still pending -- try Approve again in a bit."));
        assert_eq!(status(&store, run_id), RunStatus::PendingApproval);
        // Still approvable: claim again, then a missing token releases it again.
        let plan = planned(super::plan(&store, run_id, "").unwrap());
        let settled = settle(&store, &plan, &ToolOutcome::NoToken).unwrap();
        assert_eq!(settled.user_message.as_deref(), Some(plan.no_token_message.as_str()));
        assert_eq!(status(&store, run_id), RunStatus::PendingApproval);
        assert_eq!(store.pending_routine_runs().unwrap().len(), 1);
    }

    #[test]
    fn write_action_retryable_has_code_and_reason() {
        let outcome = ToolOutcome::RetryableFailure { reason: "Node.js isn't installed on this Mac.".into() };
        assert_eq!(outcome.user_code("gmail"), Some(("action_retryable", serde_json::json!({"reason": "Node.js isn't installed on this Mac."}))));
        assert_eq!(ToolOutcome::NoToken.user_code("gmail"), Some(("connector_not_connected", serde_json::json!({"connector": "gmail"}))));
        assert_eq!(ToolOutcome::TerminalFailure { reason: None }.user_code("gmail"), None);
    }

    #[test]
    fn outcome_message_in_spanish_differs_and_english_matches_settle() {
        let retry = ToolOutcome::RetryableFailure { reason: "offline".into() };
        let english = retry.user_message_in("gmail", "").unwrap();
        assert_eq!(english, text("", keys::ACTION_RETRYABLE, &[("reason", "offline")]));
        let spanish = retry.user_message_in("gmail", "es-US").unwrap();
        assert_ne!(spanish, english);
        assert!(spanish.contains("offline"), "{spanish}");
        assert_eq!(ToolOutcome::NoToken.user_message_in("gmail", ""), Some(keys::GMAIL_NOT_CONNECTED.to_string()));
        assert_eq!(ToolOutcome::NoToken.user_message_in("google-calendar", ""), Some(keys::CALENDAR_NOT_CONNECTED.to_string()));
        assert_ne!(ToolOutcome::NoToken.user_message_in("gmail", "fr-CA"), ToolOutcome::NoToken.user_message_in("gmail", ""));
        assert_eq!(ToolOutcome::TerminalFailure { reason: None }.user_message_in("gmail", "es"), None);
    }

    #[test]
    fn settle_messages_match_user_message_in_english() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@b.c","subject":"s","body":"b"}"#);
        let PlanResult::Planned { plan } = super::plan(&store, run_id, "").unwrap() else { panic!("not planned") };
        for outcome in [ToolOutcome::NoToken, ToolOutcome::RetryableFailure { reason: "r".into() }] {
            let settled = settle(&store, &plan, &outcome).unwrap();
            assert_eq!(settled.user_message, outcome.user_message_in(&plan.connector, ""));
            store.claim_pending_action(run_id).unwrap();
        }
    }

    #[test]
    fn outcome_json_shapes_match_the_header() {
        assert_eq!(serde_json::from_str::<ToolOutcome>(r#"{"kind":"success","result_json":"{}"}"#).unwrap(), ToolOutcome::Success { result_json: "{}".into() });
        assert_eq!(serde_json::from_str::<ToolOutcome>(r#"{"kind":"terminal_failure"}"#).unwrap(), ToolOutcome::TerminalFailure { reason: None });
        assert_eq!(
            serde_json::from_str::<ToolOutcome>(r#"{"kind":"terminal_failure","reason":"Gmail API returned 403"}"#).unwrap(),
            ToolOutcome::TerminalFailure { reason: Some("Gmail API returned 403".into()) }
        );
        assert_eq!(serde_json::from_str::<ToolOutcome>(r#"{"kind":"retryable_failure","reason":"r"}"#).unwrap(), ToolOutcome::RetryableFailure { reason: "r".into() });
        assert_eq!(serde_json::from_str::<ToolOutcome>(r#"{"kind":"no_token"}"#).unwrap(), ToolOutcome::NoToken);
        let json = serde_json::to_value(PlanResult::NotClaimable).unwrap();
        assert_eq!(json["status"], "not_claimable");
    }

    #[test]
    fn a_rejected_send_keeps_googles_reason_in_the_run() {
        let store = Store::open_in_memory().unwrap();
        let run_id = seed_pending_run(&store, r#"{"kind":"send_email","to":"a@b.c","subject":"s","body":"b"}"#);
        let PlanResult::Planned { plan } = super::plan(&store, run_id, "").unwrap() else { panic!("not planned") };
        let outcome = ToolOutcome::TerminalFailure { reason: Some("Gmail API returned 403 (insufficientPermissions)".into()) };
        assert!(settle(&store, &plan, &outcome).unwrap().finalized);
        let run = fetch_run(&store, run_id);
        assert_eq!(run.status, RunStatus::Failed);
        assert_eq!(run.output_summary, "Google rejected the email send request. (Gmail API returned 403 (insufficientPermissions))");
    }

    #[test]
    fn the_reason_is_one_short_line_and_none_leaves_the_summary_as_it_was() {
        let s = "Google rejected the email send request.";
        assert_eq!(failure_summary(s, None), s);
        assert_eq!(failure_summary(s, Some("  \n ")), s);
        assert_eq!(failure_summary(s, Some("fetch failed\n  at line 2.")), format!("{s} (fetch failed at line 2)"));
        let long = "x".repeat(MAX_REASON_CHARS + 50);
        let kept = failure_summary(s, Some(&long));
        assert!(kept.ends_with("…)") && kept.chars().count() == s.chars().count() + 3 + MAX_REASON_CHARS + 1, "{kept}");
    }
}
