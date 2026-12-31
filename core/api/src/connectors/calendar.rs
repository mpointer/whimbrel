//! Google Calendar: decoding the connector's `sync_events` result (Google's raw
//! Events-resource JSON, passed through unmodified by mcp-servers/google-calendar),
//! folding it into an account's known meetings, merging with EventKit, mapping to
//! `items`, and the conference-link detector both sources share.

use std::sync::OnceLock;

use memory::calendar_presence::{MarkOutcome, PresentEvent};
use memory::{NewCalendarEventItem, Store};

use super::ToolCall;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeetingProvider {
    Zoom,
    GoogleMeet,
    Teams,
    Webex,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ConferenceLink {
    pub provider: MeetingProvider,
    pub url: String,
}

/// Where a qualifying meeting came from: EventKit, the Google OAuth connector, or a
/// heuristic detection (a known meeting app with sustained audio).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MeetingSource {
    #[default]
    Calendar,
    GoogleCalendar,
    Detected,
}

/// A meeting that qualifies for a recording prompt (FR-MTG-1/2). JSON field names are
/// what the shells' mirrors use.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct QualifyingMeeting {
    pub id: String,
    pub title: String,
    pub start_unix_ms: i64,
    pub end_unix_ms: i64,
    pub attendees: Vec<String>,
    /// The same invitees with their emails, when the source has them (speaker names).
    #[serde(default)]
    pub attendee_details: Vec<memory::speaker_names::Attendee>,
    pub conference_link: Option<ConferenceLink>,
    pub source: MeetingSource,
    pub app_bundle_id: Option<String>,
    /// The organizer's address and display name, when the source knows them.
    #[serde(default)]
    pub organizer_email: Option<String>,
    #[serde(default)]
    pub organizer_name: Option<String>,
    /// True when the user organized the meeting.
    #[serde(default)]
    pub self_is_organizer: bool,
    /// The user's own RSVP, when they appear in the attendee list.
    #[serde(default)]
    pub self_response: Option<SelfResponse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfResponse {
    Accepted,
    Tentative,
    NeedsAction,
    Declined,
}

/// Ordered so a more specific pattern (teams.live.com) isn't shadowed by a broader
/// one; each regex requires a scheme and stops at the first whitespace or angle bracket.
fn link_patterns() -> &'static [(MeetingProvider, regex::Regex)] {
    static PATTERNS: OnceLock<Vec<(MeetingProvider, regex::Regex)>> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        [
            (MeetingProvider::Zoom, r"https?://[a-zA-Z0-9.-]*zoom\.us/j/[^\s<>]+"),
            (MeetingProvider::GoogleMeet, r"https?://meet\.google\.com/[^\s<>]+"),
            (MeetingProvider::Teams, r"https?://teams\.(?:microsoft|live)\.com/[^\s<>]+"),
            (MeetingProvider::Webex, r"https?://[a-zA-Z0-9.-]*webex\.com/[^\s<>]+"),
        ]
        .into_iter()
        .map(|(p, re)| (p, regex::Regex::new(re).expect("static pattern")))
        .collect()
    })
}

/// The first recognized conferencing link in `text`. `[^\s<>]+` happily swallows a
/// trailing `)`, `.` or `,` from surrounding prose, so those are trimmed off the match.
pub fn detect_conference_link(text: &str) -> Option<ConferenceLink> {
    for (provider, re) in link_patterns() {
        if let Some(m) = re.find(text) {
            let url = m.as_str().trim_end_matches([')', '.', ',', ';', ':', '!', '?']);
            if url.is_empty() {
                continue;
            }
            return Some(ConferenceLink { provider: *provider, url: url.to_string() });
        }
    }
    None
}

/// Whether `url` is, as a whole, a conferencing link a shell may hand to the browser. Stricter than
/// [`detect_conference_link`], which finds a link inside other text and whose Zoom and Webex patterns
/// also match look-alike hosts.
pub fn is_conference_link(url: &str) -> bool {
    let Some(link) = detect_conference_link(url).filter(|l| l.url == url) else {
        return false;
    };
    let host = url.split("://").nth(1).and_then(|rest| rest.split('/').next()).unwrap_or_default();
    let within = |domain: &str| host == domain || host.strip_suffix(domain).is_some_and(|sub| sub.ends_with('.'));
    match link.provider {
        MeetingProvider::Zoom => within("zoom.us"),
        MeetingProvider::Webex => within("webex.com"),
        // Their patterns name the whole host.
        MeetingProvider::GoogleMeet | MeetingProvider::Teams => true,
    }
}

/// Location first, then notes, then the event's own URL (organizers most often put
/// the join link in Location).
pub fn detect_link(location: Option<&str>, notes: Option<&str>, url: Option<&str>) -> Option<ConferenceLink> {
    [location, notes, url].into_iter().flatten().find_map(detect_conference_link)
}

#[derive(Debug, serde::Deserialize)]
struct Event {
    id: Option<String>,
    summary: Option<String>,
    start: Option<EventDateTime>,
    end: Option<EventDateTime>,
    attendees: Option<Vec<Attendee>>,
    #[serde(rename = "hangoutLink")]
    hangout_link: Option<String>,
    location: Option<String>,
    description: Option<String>,
    status: Option<String>,
    organizer: Option<Organizer>,
    #[serde(rename = "eventType")]
    event_type: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct Organizer {
    email: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "self")]
    is_self: Option<bool>,
}

#[derive(Debug, serde::Deserialize)]
struct EventDateTime {
    #[serde(rename = "dateTime")]
    date_time: Option<String>,
    /// An all-day event has a `date` (YYYY-MM-DD) and no `dateTime`.
    date: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct Attendee {
    email: Option<String>,
    #[serde(rename = "displayName")]
    display_name: Option<String>,
    #[serde(rename = "self")]
    is_self: Option<bool>,
    #[serde(rename = "responseStatus")]
    response_status: Option<String>,
}

#[derive(Debug, serde::Deserialize)]
struct SyncEventsResponse {
    items: Option<Vec<Event>>,
    #[serde(rename = "nextSyncToken")]
    next_sync_token: Option<String>,
    #[serde(rename = "needsFullResync")]
    needs_full_resync: Option<bool>,
}

/// FR-MTG-1 for OAuth-sourced events: a conferencing link (Google's own `hangoutLink`
/// or one found in location/description) OR at least one non-self attendee. All-day
/// events (no `dateTime`) are skipped.
fn qualify(event: &Event) -> Option<QualifyingMeeting> {
    let id = event.id.clone()?;
    let start = parse_rfc3339_ms(event.start.as_ref()?.date_time.as_deref()?)?;
    let end = parse_rfc3339_ms(event.end.as_ref()?.date_time.as_deref()?)?;
    let link = event
        .hangout_link
        .as_deref()
        .filter(|u| !u.is_empty())
        .map(|u| ConferenceLink { provider: MeetingProvider::GoogleMeet, url: u.to_string() })
        .or_else(|| detect_link(event.location.as_deref(), event.description.as_deref(), None));
    let others: Vec<&Attendee> = event.attendees.iter().flatten().filter(|a| !a.is_self.unwrap_or(false)).collect();
    if link.is_none() && others.is_empty() {
        return None;
    }
    Some(QualifyingMeeting {
        id,
        title: event.summary.as_deref().filter(|s| !s.is_empty()).unwrap_or("Untitled meeting").to_string(),
        start_unix_ms: start,
        end_unix_ms: end,
        attendees: others.iter().filter_map(|a| a.display_name.clone().or_else(|| a.email.clone())).collect(),
        attendee_details: others
            .iter()
            .filter_map(|a| {
                let name = a.display_name.clone().or_else(|| a.email.clone())?;
                Some(memory::speaker_names::Attendee { name, email: a.email.clone() })
            })
            .collect(),
        conference_link: link,
        source: MeetingSource::GoogleCalendar,
        app_bundle_id: None,
        organizer_email: event.organizer.as_ref().and_then(|o| o.email.clone()),
        organizer_name: event.organizer.as_ref().and_then(|o| o.display_name.clone()),
        self_is_organizer: event.organizer.as_ref().and_then(|o| o.is_self).unwrap_or(false),
        self_response: event.attendees.iter().flatten().find(|a| a.is_self.unwrap_or(false)).and_then(|a| self_response_of(a.response_status.as_deref()?)),
    })
}

/// One event on the user's Google calendar for Ask's schedule answers: every event, with or without a
/// link or other people, all-day ones too. `qualify` still decides what may prompt for a recording;
/// this list is only read to answer "what do I have tomorrow?".
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ScheduleEvent {
    pub id: String,
    pub title: String,
    pub start_unix_ms: i64,
    pub end_unix_ms: i64,
    pub all_day: bool,
    /// The invitees other than the user.
    pub attendees: Vec<String>,
    pub link: String,
    pub location: String,
    /// The user's own RSVP, when they appear in the attendee list.
    #[serde(default)]
    pub self_response: Option<SelfResponse>,
}

/// Local midnight at the start of a Google all-day `date` ("2026-11-30").
fn local_midnight_ms(date: &str) -> Option<i64> {
    use chrono::TimeZone;
    let d = chrono::NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    chrono::Local.from_local_datetime(&d.and_hms_opt(0, 0, 0)?).earliest().map(|t| t.timestamp_millis())
}

/// The schedule entry for a non-cancelled Google event; `None` for one with no readable start, and for
/// the calendar's own bookkeeping events (working location), which are not on a person's schedule.
fn schedule_event(event: &Event) -> Option<ScheduleEvent> {
    if event.event_type.as_deref() == Some("workingLocation") {
        return None;
    }
    let id = event.id.clone()?;
    let (start, end, all_day) = {
        let (s, e) = (event.start.as_ref()?, event.end.as_ref());
        match s.date_time.as_deref() {
            Some(dt) => {
                let start = parse_rfc3339_ms(dt)?;
                let end = e.and_then(|e| e.date_time.as_deref()).and_then(parse_rfc3339_ms).unwrap_or(start);
                (start, end, false)
            }
            None => {
                let start = local_midnight_ms(s.date.as_deref()?)?;
                let end = e.and_then(|e| e.date.as_deref()).and_then(local_midnight_ms).unwrap_or(start);
                (start, end, true)
            }
        }
    };
    let link = event
        .hangout_link
        .as_deref()
        .filter(|u| !u.is_empty())
        .map(str::to_string)
        .or_else(|| detect_link(event.location.as_deref(), event.description.as_deref(), None).map(|l| l.url))
        .unwrap_or_default();
    Some(ScheduleEvent {
        id,
        title: event.summary.as_deref().filter(|s| !s.is_empty()).unwrap_or("Untitled event").to_string(),
        start_unix_ms: start,
        end_unix_ms: end,
        all_day,
        attendees: event
            .attendees
            .iter()
            .flatten()
            .filter(|a| !a.is_self.unwrap_or(false))
            .filter_map(|a| a.display_name.clone().or_else(|| a.email.clone()))
            .collect(),
        link,
        location: event.location.clone().unwrap_or_default(),
        self_response: event.attendees.iter().flatten().find(|a| a.is_self.unwrap_or(false)).and_then(|a| self_response_of(a.response_status.as_deref()?)),
    })
}

fn self_response_of(status: &str) -> Option<SelfResponse> {
    // A status Google adds later must not fail the whole poll, so match on the string.
    match status {
        "accepted" => Some(SelfResponse::Accepted),
        "tentative" => Some(SelfResponse::Tentative),
        "needsAction" => Some(SelfResponse::NeedsAction),
        "declined" => Some(SelfResponse::Declined),
        _ => None,
    }
}

/// Google returns RFC 3339 timestamps, sometimes with fractional seconds.
fn parse_rfc3339_ms(s: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(s).ok().map(|d| d.timestamp_millis())
}

/// Decodes a `list_events` response (Google's Events resource). Malformed JSON or a
/// missing `items` array degrade to an empty list: this feeds a background poll.
pub fn qualifying_meetings_from_list_events(json: &str) -> Vec<QualifyingMeeting> {
    serde_json::from_str::<SyncEventsResponse>(json)
        .map(|r| r.items.unwrap_or_default().iter().filter_map(qualify).collect())
        .unwrap_or_default()
}

/// The result of one `sync_events` call.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Default)]
pub struct SyncResult {
    pub active_meetings: Vec<QualifyingMeeting>,
    /// Every non-cancelled event of the result, meeting or not (Ask's schedule answers read these).
    #[serde(default)]
    pub schedule_events: Vec<ScheduleEvent>,
    /// Raw ids of events that are no longer on the schedule: cancelled, or no longer an event we list.
    #[serde(default)]
    pub unscheduled_ids: Vec<String>,
    pub cancelled_external_ids: Vec<String>,
    /// Raw Google event ids of non-cancelled events that are no longer meetings for
    /// this user: `qualify` rejects them, or the user's own response is declined.
    #[serde(default)]
    pub dropped_event_ids: Vec<String>,
    pub next_sync_token: Option<String>,
    pub needs_full_resync: bool,
}

/// Decodes `sync_events`'s raw response. A cancelled event is routed to
/// `cancelled_external_ids` before `qualify` (which only checks link/attendees, which a
/// cancelled event can still have). Malformed JSON degrades to an empty, non-resync
/// result.
pub fn sync_result_from_json(json: &str) -> SyncResult {
    let Ok(response) = serde_json::from_str::<SyncEventsResponse>(json) else {
        return SyncResult::default();
    };
    if response.needs_full_resync == Some(true) {
        return SyncResult { needs_full_resync: true, ..Default::default() };
    }
    let events = response.items.unwrap_or_default();
    let is_cancelled = |e: &Event| e.status.as_deref() == Some("cancelled");
    SyncResult {
        cancelled_external_ids: events.iter().filter(|e| is_cancelled(e)).filter_map(|e| e.id.clone()).collect(),
        active_meetings: events.iter().filter(|e| !is_cancelled(e)).filter_map(qualify).collect(),
        schedule_events: events.iter().filter(|e| !is_cancelled(e)).filter_map(|e| schedule_event(e)).collect(),
        unscheduled_ids: events
            .iter()
            .filter(|e| is_cancelled(e) || schedule_event(e).is_none())
            .filter_map(|e| e.id.clone())
            .collect(),
        dropped_event_ids: events
            .iter()
            .filter(|e| !is_cancelled(e))
            .filter(|e| qualify(e).is_none_or(|m| m.self_response == Some(SelfResponse::Declined)))
            .filter_map(|e| e.id.clone())
            .collect(),
        next_sync_token: response.next_sync_token,
        needs_full_resync: false,
    }
}

/// Merges EventKit's meetings with the OAuth connector's, deduping a meeting synced
/// into both by exact start time + case-insensitive title; the OAuth copy wins (richer
/// attendee data). The same key also dedupes a meeting invited to two connected
/// accounts (the first account's copy wins). Sorted by start time.
pub fn merge_meetings(event_kit: &[QualifyingMeeting], oauth: &[QualifyingMeeting]) -> Vec<QualifyingMeeting> {
    let mut seen = std::collections::HashSet::new();
    let oauth: Vec<&QualifyingMeeting> = oauth.iter().filter(|o| seen.insert((o.start_unix_ms, o.title.to_lowercase()))).collect();
    let mut matched = std::collections::HashSet::new();
    for o in &oauth {
        if let Some(i) = event_kit
            .iter()
            .position(|e| e.start_unix_ms == o.start_unix_ms && e.title.eq_ignore_ascii_case(&o.title))
        {
            matched.insert(i);
        }
    }
    let mut merged: Vec<QualifyingMeeting> = oauth
        .into_iter()
        .cloned()
        .chain(event_kit.iter().enumerate().filter(|(i, _)| !matched.contains(i)).map(|(_, m)| m.clone()))
        .collect();
    merged.sort_by_key(|m| m.start_unix_ms);
    merged
}

/// Folds one incremental result into an account's known meetings: cancelled ids are
/// removed, active meetings replace a same-id entry or are appended, and meetings that
/// have already ended are pruned. An empty incremental response therefore keeps the
/// list intact rather than blanking it.
pub fn apply_sync_result(existing: &[QualifyingMeeting], result: &SyncResult, now_unix_ms: i64) -> Vec<QualifyingMeeting> {
    let cancelled: std::collections::HashSet<&str> = result.cancelled_external_ids.iter().map(String::as_str).collect();
    let mut merged: Vec<QualifyingMeeting> = existing.iter().filter(|m| !cancelled.contains(m.id.as_str())).cloned().collect();
    for meeting in &result.active_meetings {
        match merged.iter_mut().find(|m| m.id == meeting.id) {
            Some(slot) => *slot = meeting.clone(),
            None => merged.push(meeting.clone()),
        }
    }
    merged.retain(|m| m.end_unix_ms > now_unix_ms);
    merged
}

/// `apply_sync_result` for the schedule list: events no longer on the schedule are removed, the result's
/// events replace a same-id entry or are appended, and events already over are pruned.
pub fn apply_schedule(existing: &[ScheduleEvent], result: &SyncResult, now_unix_ms: i64) -> Vec<ScheduleEvent> {
    let gone: std::collections::HashSet<&str> = result.unscheduled_ids.iter().map(String::as_str).collect();
    let mut merged: Vec<ScheduleEvent> = existing.iter().filter(|e| !gone.contains(e.id.as_str())).cloned().collect();
    for event in &result.schedule_events {
        match merged.iter_mut().find(|e| e.id == event.id) {
            Some(slot) => *slot = event.clone(),
            None => merged.push(event.clone()),
        }
    }
    merged.retain(|e| e.end_unix_ms.max(e.start_unix_ms) > now_unix_ms);
    merged
}

/// Phase 1: the `sync_events` call for `account_email`, carrying its stored sync
/// token (or none for a full baseline).
pub fn sync_request(store: &Store, account_email: &str) -> rusqlite::Result<ToolCall> {
    let args = match store.get_calendar_sync_token(account_email)? {
        Some(token) => serde_json::json!({ "sync_token": token }).to_string(),
        None => "{}".to_string(),
    };
    Ok(ToolCall { tool: "sync_events".into(), args_json: args })
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ApplyOutcome {
    /// The stored token was cleared; re-request once for a full baseline.
    pub needs_full_resync: bool,
    /// The account's known meetings after folding the result in.
    pub meetings: Vec<QualifyingMeeting>,
    /// The account's known events, meetings or not, for Ask's schedule answers.
    pub schedule: Vec<ScheduleEvent>,
    pub cancelled_count: usize,
    /// Recording the result in the presence table failed, so the token was deliberately
    /// not saved: Google never re-reports a cancellation against a newer token. (The
    /// name predates presence tracking; shells already read it.)
    pub deletion_failed: bool,
    pub token_saved: bool,
    /// This device's rows the result hid / brought back.
    pub marked: usize,
    pub unmarked: usize,
    /// How many events this poll's result named (active meetings, cancelled and dropped): the
    /// delta Google sent, unlike `meetings`, which is the whole merged list. For logs.
    pub changed: usize,
    /// The result was a full listing (no stored token before it), not a delta. For logs.
    pub baseline: bool,
}

/// Phase 2: apply one `sync_events` result. Rows are never deleted: the result is
/// recorded as which meetings this account reports, and `memory` marks this device's
/// own rows removed (or brings them back) so the normal items sync carries it to other
/// devices. The new token is saved only after that succeeds. A complete baseline (no
/// token before, one now) replaces the account's presence; anything else is a delta
/// that touches only the events it names.
pub fn apply(
    store: &Store,
    account_email: &str,
    result_json: &str,
    existing: &[QualifyingMeeting],
    existing_schedule: &[ScheduleEvent],
    now_unix_ms: i64,
) -> rusqlite::Result<ApplyOutcome> {
    let result = sync_result_from_json(result_json);
    if result.needs_full_resync {
        store.clear_calendar_sync_token(account_email)?;
        return Ok(ApplyOutcome { needs_full_resync: true, meetings: existing.to_vec(), schedule: existing_schedule.to_vec(), cancelled_count: 0, deletion_failed: false, token_saved: false, marked: 0, unmarked: 0, changed: 0, baseline: false });
    }
    let meetings = apply_sync_result(existing, &result, now_unix_ms);
    let schedule = apply_schedule(existing_schedule, &result, now_unix_ms);
    // Decided before the token is saved below.
    let was_baseline = store.get_calendar_sync_token(account_email)?.is_none();
    let present: Vec<PresentEvent> = result
        .active_meetings
        .iter()
        .filter(|m| m.self_response != Some(SelfResponse::Declined))
        .map(|m| PresentEvent { external_id: calendar_external_id(&m.id, m.start_unix_ms), start_unix_ms: m.start_unix_ms })
        .collect();
    let write = if was_baseline && result.next_sync_token.is_some() {
        store.calendar_presence_replace("google_calendar", account_email, None, &present, now_unix_ms)
    } else {
        let absent: Vec<String> = result.cancelled_external_ids.iter().chain(&result.dropped_event_ids).cloned().collect();
        if present.is_empty() && absent.is_empty() {
            Ok(MarkOutcome::default())
        } else {
            store.calendar_presence_update("google_calendar", account_email, &present, &absent, now_unix_ms)
        }
    };
    let (deletion_failed, marks) = match write {
        Ok(m) => (false, m),
        Err(_) => (true, MarkOutcome::default()),
    };
    let mut token_saved = false;
    if !deletion_failed {
        if let Some(token) = &result.next_sync_token {
            token_saved = store.set_calendar_sync_token(account_email, token).is_ok();
        }
    }
    Ok(ApplyOutcome {
        needs_full_resync: false,
        meetings,
        schedule,
        cancelled_count: result.cancelled_external_ids.len(),
        deletion_failed,
        token_saved,
        marked: marks.marked,
        unmarked: marks.unmarked,
        changed: result.active_meetings.len() + result.cancelled_external_ids.len() + result.dropped_event_ids.len(),
        baseline: was_baseline,
    })
}

/// The `items` calendar-event upsert input for a calendar-sourced meeting; `None` for
/// a detected meeting, which has no calendar entry and gets its `meeting` row through
/// the trigger flow. Serializes with the FFI's `NewCalendarEventItem` field names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CalendarEventItemInput {
    pub device_id: String,
    pub source: String,
    pub external_id: String,
    pub ts_unix_ms: i64,
    pub title: String,
    pub actors: Vec<String>,
}

impl From<CalendarEventItemInput> for NewCalendarEventItem {
    fn from(i: CalendarEventItemInput) -> Self {
        NewCalendarEventItem { device_id: i.device_id, source: i.source, external_id: i.external_id, ts_unix_ms: i.ts_unix_ms, title: i.title, actors: i.actors }
    }
}

/// The `items.external_id` of one occurrence: `"{event id}#{start secs}"`. Presence
/// entries must use exactly this, so it lives in one place.
pub fn calendar_external_id(event_id: &str, start_unix_ms: i64) -> String {
    format!("{}#{}", event_id, start_unix_ms.div_euclid(1000))
}

pub fn calendar_event_item(meeting: &QualifyingMeeting, device_id: &str) -> Option<CalendarEventItemInput> {
    let source = match meeting.source {
        MeetingSource::Calendar => "apple_calendar",
        MeetingSource::GoogleCalendar => "google_calendar",
        MeetingSource::Detected => return None,
    };
    Some(CalendarEventItemInput {
        device_id: device_id.to_string(),
        source: source.to_string(),
        external_id: calendar_external_id(&meeting.id, meeting.start_unix_ms),
        ts_unix_ms: meeting.start_unix_ms,
        title: meeting.title.clone(),
        actors: meeting.attendees.clone(),
    })
}

/// How long a synced meeting is taken to run: the item carries a start and no end.
pub const SYNCED_MEETING_DEFAULT_LEN_MS: i64 = 30 * 60 * 1000;

/// Case-folded, trimmed, whitespace-collapsed title, the half of the dedupe key a
/// meeting's source can change (case, padding) without it being another meeting.
fn normalized_title(title: &str) -> String {
    title.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase()
}

/// `external_id` back to the event id the sending device used (`"{id}#{secs}"` minus
/// the suffix), so a brief or prep key built there matches here. A row with no numeric
/// suffix keeps its whole id.
fn event_id_of(external_id: &str) -> &str {
    match external_id.rsplit_once('#') {
        Some((id, secs)) if !id.is_empty() && !secs.is_empty() && secs.bytes().all(|b| b.is_ascii_digit()) => id,
        _ => external_id,
    }
}

/// One synced `calendar_event` row as a meeting. The item holds no end, RSVP, organizer,
/// link or all-day marker: the end is the start plus `SYNCED_MEETING_DEFAULT_LEN_MS` and
/// the rest stay empty. (Declined meetings are never sent; see the sending side's
/// `syncMeetings`.) `None` for a row with no title or an unknown source.
pub fn synced_event_meeting(event: &memory::synced_calendar::SyncedCalendarEvent) -> Option<QualifyingMeeting> {
    let source = match event.source.as_str() {
        "apple_calendar" => MeetingSource::Calendar,
        "google_calendar" => MeetingSource::GoogleCalendar,
        _ => return None,
    };
    if event.title.trim().is_empty() {
        return None;
    }
    Some(QualifyingMeeting {
        id: event_id_of(&event.external_id).to_string(),
        title: event.title.clone(),
        start_unix_ms: event.start_unix_ms,
        end_unix_ms: event.start_unix_ms + SYNCED_MEETING_DEFAULT_LEN_MS,
        attendees: event.attendees.clone(),
        source,
        ..QualifyingMeeting::default()
    })
}

/// The meetings in `synced` that `local` (this device's own, unfiltered: all-day and
/// declined ones too) does not already show, one row per meeting, soonest first. Two
/// meetings are the same when they start in the same second and their normalized titles
/// match, or when the synced item's `external_id` is the local meeting's
/// (`calendar_external_id`). The local copy always wins; among synced copies the Google
/// one (richer), then the one with more attendees, then the lower row id.
pub fn synced_additions(
    local: &[QualifyingMeeting],
    synced: &[memory::synced_calendar::SyncedCalendarEvent],
) -> Vec<QualifyingMeeting> {
    use std::collections::{HashMap, HashSet};
    let local_keys: HashSet<(i64, String)> = local.iter().map(|m| (m.start_unix_ms.div_euclid(1000), normalized_title(&m.title))).collect();
    let local_external: HashSet<String> = local.iter().map(|m| calendar_external_id(&m.id, m.start_unix_ms)).collect();
    let mut best: HashMap<(i64, String), (&memory::synced_calendar::SyncedCalendarEvent, QualifyingMeeting)> = HashMap::new();
    for event in synced {
        let Some(meeting) = synced_event_meeting(event) else { continue };
        let key = (event.start_unix_ms.div_euclid(1000), normalized_title(&event.title));
        if local_keys.contains(&key) || local_external.contains(&event.external_id) {
            continue;
        }
        let rank = |e: &memory::synced_calendar::SyncedCalendarEvent| (e.source == "google_calendar", e.attendees.len(), std::cmp::Reverse(e.row_id));
        match best.get(&key) {
            Some((held, _)) if rank(held) >= rank(event) => {}
            _ => {
                best.insert(key, (event, meeting));
            }
        }
    }
    let mut out: Vec<QualifyingMeeting> = best.into_values().map(|(_, m)| m).collect();
    out.sort_by(|a, b| a.start_unix_ms.cmp(&b.start_unix_ms).then_with(|| a.id.cmp(&b.id)));
    out
}

/// What the shells call: other devices' calendar events starting in
/// `[from_unix_ms, until_unix_ms)` that are not `exclude_device_id`'s own and that
/// `local_meetings_json` (a JSON array of this device's `QualifyingMeeting`s) does not
/// already show, as a JSON array of `QualifyingMeeting` (source `calendar` or
/// `googleCalendar`, ids as the sending device made them). Display only: these must
/// never start a recording prompt on their own.
pub fn synced_meetings_json(
    store: &Store,
    exclude_device_id: &str,
    from_unix_ms: i64,
    until_unix_ms: i64,
    local_meetings_json: &str,
) -> Result<String, String> {
    let local: Vec<QualifyingMeeting> = serde_json::from_str(local_meetings_json).map_err(|e| e.to_string())?;
    let rows = store.synced_calendar_events(exclude_device_id, from_unix_ms, until_unix_ms).map_err(|e| e.to_string())?;
    serde_json::to_string(&synced_additions(&local, &rows)).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting(id: &str, title: &str, start_unix_ms: i64, source: MeetingSource) -> QualifyingMeeting {
        QualifyingMeeting {
            id: id.into(),
            title: title.into(),
            start_unix_ms,
            end_unix_ms: start_unix_ms + 1_800_000,
            attendees: vec![],
            attendee_details: Vec::new(),
            conference_link: None,
            source,
            app_bundle_id: None,
            organizer_email: None,
            organizer_name: None,
            self_is_organizer: false,
            self_response: None,
        }
    }

    // ---- organizer and own response ----

    fn one(json: &str) -> QualifyingMeeting {
        qualifying_meetings_from_list_events(json).remove(0)
    }

    #[test]
    fn only_a_whole_conference_link_may_be_opened() {
        for url in [
            "https://acme.zoom.us/j/123456789?pwd=abc",
            "https://zoom.us/j/123",
            "https://meet.google.com/abc-defg-hij",
            "https://teams.microsoft.com/l/meetup-join/19%3ameeting",
            "https://teams.live.com/meet/9876",
            "https://acme.webex.com/meet/pat",
        ] {
            assert!(is_conference_link(url), "{url}");
            // What the detector lifts out of a note passes as it is.
            let found = detect_conference_link(&format!("Join ({url}).")).map(|l| l.url);
            assert_eq!(found.as_deref(), Some(url));
        }
        for url in [
            "",
            "https://example.com",
            // A link that only carries a conference link inside it.
            "https://evil.example/?next=https://meet.google.com/abc",
            "javascript:alert(1)//https://meet.google.com/abc",
            "https://meet.google.com/abc and more",
            "https://meet.google.com/abc.",
            // The detector's Zoom and Webex patterns also match look-alike hosts.
            "https://evilzoom.us/j/123",
            "https://notwebex.com/meet/pat",
        ] {
            assert!(!is_conference_link(url), "{url}");
        }
    }

    #[test]
    fn organizer_and_self_response_parse() {
        let m = one(r#"{"items": [{"id": "e1", "start": {"dateTime": "2026-08-05T13:00:00-04:00"}, "end": {"dateTime": "2026-08-05T13:30:00-04:00"}, "organizer": {"email": "a@x.com", "displayName": "Ana Ruiz"}, "attendees": [{"email": "mike@x.com", "self": true, "responseStatus": "tentative"}, {"email": "a@x.com"}]}]}"#);
        assert_eq!(m.organizer_email.as_deref(), Some("a@x.com"));
        assert_eq!(m.organizer_name.as_deref(), Some("Ana Ruiz"));
        assert!(!m.self_is_organizer);
        assert_eq!(m.self_response, Some(SelfResponse::Tentative));
    }

    #[test]
    fn qualifying_meeting_default_is_empty() {
        let m = QualifyingMeeting::default();
        assert_eq!((m.id.as_str(), m.title.as_str()), ("", ""));
        assert!(m.attendees.is_empty());
        assert!(m.conference_link.is_none());
        assert_eq!((m.organizer_email, m.organizer_name, m.self_is_organizer, m.self_response), (None, None, false, None));
    }

    #[test]
    fn self_organizer_detected() {
        let m = one(r#"{"items": [{"id": "e1", "start": {"dateTime": "2026-08-05T13:00:00-04:00"}, "end": {"dateTime": "2026-08-05T13:30:00-04:00"}, "organizer": {"email": "mike@x.com", "self": true}, "attendees": [{"email": "b@x.com"}]}]}"#);
        assert!(m.self_is_organizer);
    }

    #[test]
    fn missing_fields_default() {
        let m = one(r#"{"items": [{"id": "e1", "start": {"dateTime": "2026-08-05T13:00:00-04:00"}, "end": {"dateTime": "2026-08-05T13:30:00-04:00"}, "attendees": [{"email": "b@x.com"}]}]}"#);
        assert_eq!((m.organizer_email, m.organizer_name, m.self_is_organizer, m.self_response), (None, None, false, None));
    }

    // ---- qualifying_meetings_from_list_events (ported from GoogleCalendarMeetingDecodingTests) ----

    #[test]
    fn qualifies_an_event_with_a_hangout_link() {
        let json = r#"{"items": [{"id": "abc123", "summary": "Standup", "start": {"dateTime": "2026-08-05T13:00:00-04:00"}, "end": {"dateTime": "2026-08-05T13:30:00-04:00"}, "hangoutLink": "https://meet.google.com/xyz-abcd-efg", "attendees": []}]}"#;
        let meetings = qualifying_meetings_from_list_events(json);
        assert_eq!(meetings.len(), 1);
        assert_eq!(meetings[0].id, "abc123");
        assert_eq!(meetings[0].title, "Standup");
        assert_eq!(meetings[0].source, MeetingSource::GoogleCalendar);
        assert_eq!(meetings[0].conference_link.as_ref().unwrap().provider, MeetingProvider::GoogleMeet);
        assert_eq!(meetings[0].start_unix_ms, 1785949200000, "13:00 at -04:00 is 17:00Z");
        assert_eq!(meetings[0].end_unix_ms - meetings[0].start_unix_ms, 1_800_000);
    }

    #[test]
    fn qualifies_an_event_with_a_non_self_attendee_and_no_link() {
        let json = r#"{"items": [{"id": "def456", "summary": "1:1 with Alice", "start": {"dateTime": "2026-08-05T14:00:00-04:00"}, "end": {"dateTime": "2026-08-05T14:30:00-04:00"}, "attendees": [{"email": "me@example.com", "self": true}, {"email": "alice@example.com", "displayName": "Alice"}]}]}"#;
        let meetings = qualifying_meetings_from_list_events(json);
        assert_eq!(meetings.len(), 1);
        assert_eq!(meetings[0].attendees, ["Alice"]);
        assert_eq!(
            meetings[0].attendee_details,
            [memory::speaker_names::Attendee { name: "Alice".into(), email: Some("alice@example.com".into()) }],
            "the invitee keeps their email and the user is left out"
        );
    }

    #[test]
    fn excludes_an_event_with_no_link_and_only_self_as_attendee() {
        let json = r#"{"items": [{"id": "ghi789", "summary": "Focus time", "start": {"dateTime": "2026-08-05T15:00:00-04:00"}, "end": {"dateTime": "2026-08-05T16:00:00-04:00"}, "attendees": [{"email": "me@example.com", "self": true}]}]}"#;
        assert!(qualifying_meetings_from_list_events(json).is_empty());
    }

    #[test]
    fn skips_an_all_day_event_with_no_date_time() {
        let json = r#"{"items": [{"id": "jkl012", "summary": "Company holiday", "start": {"date": "2026-08-05"}, "end": {"date": "2026-08-06"}, "attendees": [{"email": "someone@example.com"}]}]}"#;
        assert!(qualifying_meetings_from_list_events(json).is_empty());
    }

    #[test]
    fn malformed_json_and_empty_items_return_empty() {
        assert!(qualifying_meetings_from_list_events("not json").is_empty());
        assert!(qualifying_meetings_from_list_events(r#"{"items": []}"#).is_empty());
    }

    #[test]
    fn untitled_and_fractional_seconds_and_location_links() {
        let json = r#"{"items": [{"id": "x", "summary": "", "start": {"dateTime": "2026-01-01T10:00:00.500Z"}, "end": {"dateTime": "2026-01-01T11:00:00Z"}, "location": "Join: https://zoom.us/j/123456789?pwd=abc (password 4567)."}]}"#;
        let meetings = qualifying_meetings_from_list_events(json);
        assert_eq!(meetings[0].title, "Untitled meeting");
        assert_eq!(meetings[0].start_unix_ms % 1000, 500);
        assert_eq!(meetings[0].conference_link, Some(ConferenceLink { provider: MeetingProvider::Zoom, url: "https://zoom.us/j/123456789?pwd=abc".into() }));
    }

    // ---- merge_meetings ----

    #[test]
    fn exact_start_and_title_match_collapses_to_oauth_copy() {
        let start = 1_754_413_200_000;
        let merged = merge_meetings(&[meeting("ek-1", "Standup", start, MeetingSource::Calendar)], &[meeting("oauth-1", "STANDUP", start, MeetingSource::GoogleCalendar)]);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].id, "oauth-1");
    }

    #[test]
    fn different_start_times_or_titles_do_not_collapse() {
        let start = 1_754_413_200_000;
        assert_eq!(merge_meetings(&[meeting("ek-1", "Standup", start, MeetingSource::Calendar)], &[meeting("oauth-1", "Standup", start + 60_000, MeetingSource::GoogleCalendar)]).len(), 2);
        assert_eq!(merge_meetings(&[meeting("ek-1", "Standup", start, MeetingSource::Calendar)], &[meeting("oauth-1", "Planning", start, MeetingSource::GoogleCalendar)]).len(), 2);
    }

    #[test]
    fn empty_oauth_passes_event_kit_through_and_result_is_sorted() {
        let start = 1_754_413_200_000;
        let merged = merge_meetings(&[meeting("ek-1", "Detected meeting", start, MeetingSource::Detected)], &[]);
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["ek-1"]);
        let merged = merge_meetings(&[meeting("ek-1", "Later meeting", start + 3_600_000, MeetingSource::Calendar)], &[meeting("oauth-1", "Earlier meeting", start, MeetingSource::GoogleCalendar)]);
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["oauth-1", "ek-1"]);
    }

    #[test]
    fn same_meeting_from_two_google_accounts_appears_once() {
        let start = 1_754_413_200_000;
        let merged = merge_meetings(
            &[],
            &[
                meeting("work-1", "FMA Partner Connect", start, MeetingSource::GoogleCalendar),
                meeting("home-1", "fma partner connect", start, MeetingSource::GoogleCalendar),
                meeting("work-2", "FMA Partner Connect", start + 86_400_000, MeetingSource::GoogleCalendar),
            ],
        );
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["work-1", "work-2"]);
    }

    // ---- sync_result_from_json ----

    #[test]
    fn sync_result_separates_cancelled_from_active_events() {
        let json = r#"{"items": [
            {"id": "evt-1", "summary": "Active meeting", "start": {"dateTime": "2026-01-01T10:00:00Z"}, "end": {"dateTime": "2026-01-01T11:00:00Z"}, "hangoutLink": "https://meet.google.com/abc", "status": "confirmed"},
            {"id": "evt-2", "status": "cancelled"}
        ], "nextSyncToken": "token-xyz"}"#;
        let result = sync_result_from_json(json);
        assert_eq!(result.active_meetings.len(), 1);
        assert_eq!(result.active_meetings[0].id, "evt-1");
        assert_eq!(result.cancelled_external_ids, ["evt-2"]);
        assert_eq!(result.next_sync_token.as_deref(), Some("token-xyz"));
        assert!(!result.needs_full_resync);
    }

    #[test]
    fn sync_result_detects_needs_full_resync_and_degrades_on_malformed_json() {
        let result = sync_result_from_json(r#"{"needsFullResync": true}"#);
        assert!(result.needs_full_resync && result.active_meetings.is_empty() && result.cancelled_external_ids.is_empty());
        let result = sync_result_from_json("not json");
        assert!(!result.needs_full_resync && result.active_meetings.is_empty() && result.cancelled_external_ids.is_empty());
    }

    #[test]
    fn sync_result_does_not_qualify_a_cancelled_event_even_if_it_has_a_conference_link() {
        let json = r#"{"items": [{"id": "evt-1", "summary": "Was going to be a meeting", "start": {"dateTime": "2026-01-01T10:00:00Z"}, "end": {"dateTime": "2026-01-01T11:00:00Z"}, "hangoutLink": "https://meet.google.com/abc", "status": "cancelled"}]}"#;
        let result = sync_result_from_json(json);
        assert!(result.active_meetings.is_empty());
        assert_eq!(result.cancelled_external_ids, ["evt-1"]);
    }

    // ---- apply_sync_result ----

    const NOW: i64 = 1_000_000_000;

    fn known(id: &str, title: &str, ends_in_ms: i64) -> QualifyingMeeting {
        let mut m = meeting(id, title, NOW, MeetingSource::GoogleCalendar);
        m.end_unix_ms = NOW + ends_in_ms;
        m
    }

    fn sync(active: Vec<QualifyingMeeting>, cancelled: &[&str]) -> SyncResult {
        SyncResult { active_meetings: active, cancelled_external_ids: cancelled.iter().map(|s| s.to_string()).collect(), dropped_event_ids: vec![], next_sync_token: None, needs_full_resync: false, ..Default::default() }
    }

    #[test]
    fn apply_sync_result_keeps_existing_when_nothing_changed_and_removes_cancelled() {
        let existing = [known("evt-1", "Meeting", 3_600_000), known("evt-2", "Meeting", 3_600_000)];
        let ids = |v: Vec<QualifyingMeeting>| v.into_iter().map(|m| m.id).collect::<Vec<_>>();
        assert_eq!(ids(apply_sync_result(&existing, &sync(vec![], &[]), NOW)), ["evt-1", "evt-2"]);
        assert_eq!(ids(apply_sync_result(&existing, &sync(vec![], &["evt-1"]), NOW)), ["evt-2"]);
    }

    #[test]
    fn apply_sync_result_replaces_adds_and_prunes_ended() {
        let merged = apply_sync_result(&[known("evt-1", "Old title", 3_600_000)], &sync(vec![known("evt-1", "New title", 3_600_000)], &[]), NOW);
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].title, "New title");
        let mut merged = apply_sync_result(&[known("evt-1", "M", 3_600_000)], &sync(vec![known("evt-2", "M", 3_600_000)], &[]), NOW);
        merged.sort_by(|a, b| a.id.cmp(&b.id));
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["evt-1", "evt-2"]);
        let merged = apply_sync_result(&[known("past", "M", -60_000), known("future", "M", 3_600_000)], &sync(vec![], &[]), NOW);
        assert_eq!(merged.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["future"]);
    }

    // ---- calendar_event_item (ported from CalendarEventItemMappingTests) ----

    fn mapping_meeting(source: MeetingSource) -> QualifyingMeeting {
        QualifyingMeeting {
            id: "evt-123".into(),
            title: "Planning".into(),
            start_unix_ms: 1_000_000,
            end_unix_ms: 2_000_000,
            attendees: vec!["alice@x.com".into(), "bob@x.com".into()],
            attendee_details: Vec::new(),
            conference_link: None,
            source,
            app_bundle_id: None,
            organizer_email: None,
            organizer_name: None,
            self_is_organizer: false,
            self_response: None,
        }
    }

    #[test]
    fn maps_calendar_sources_and_skips_detected() {
        assert_eq!(
            calendar_event_item(&mapping_meeting(MeetingSource::Calendar), "dev-1"),
            Some(CalendarEventItemInput { device_id: "dev-1".into(), source: "apple_calendar".into(), external_id: "evt-123#1000".into(), ts_unix_ms: 1_000_000, title: "Planning".into(), actors: vec!["alice@x.com".into(), "bob@x.com".into()] })
        );
        assert_eq!(calendar_event_item(&mapping_meeting(MeetingSource::GoogleCalendar), "dev-1").unwrap().source, "google_calendar");
        assert!(calendar_event_item(&mapping_meeting(MeetingSource::Detected), "dev-1").is_none());
    }

    // ---- detect_conference_link (MeetingLinkDetector) ----

    #[test]
    fn detects_each_provider_and_trims_trailing_punctuation() {
        assert_eq!(detect_conference_link("join at https://zoom.us/j/123 (password 4567).").unwrap(), ConferenceLink { provider: MeetingProvider::Zoom, url: "https://zoom.us/j/123".into() });
        assert_eq!(detect_conference_link("https://us02web.zoom.us/j/999?pwd=x,").unwrap().url, "https://us02web.zoom.us/j/999?pwd=x");
        assert_eq!(detect_conference_link("<https://meet.google.com/abc-defg-hij>").unwrap().provider, MeetingProvider::GoogleMeet);
        assert_eq!(detect_conference_link("https://teams.live.com/meet/1").unwrap().provider, MeetingProvider::Teams);
        assert_eq!(detect_conference_link("https://teams.microsoft.com/l/meetup-join/x").unwrap().provider, MeetingProvider::Teams);
        assert_eq!(detect_conference_link("see https://acme.webex.com/meet/bob").unwrap().provider, MeetingProvider::Webex);
        assert!(detect_conference_link("no link here").is_none());
        assert_eq!(detect_link(None, Some("https://meet.google.com/x"), Some("https://zoom.us/j/1")).unwrap().provider, MeetingProvider::GoogleMeet);
    }

    #[test]
    fn json_shapes_use_camel_case_enum_values() {
        let m = meeting("a", "T", 5, MeetingSource::GoogleCalendar);
        let json = serde_json::to_value(&m).unwrap();
        assert_eq!(json["source"], "googleCalendar");
        assert_eq!(serde_json::to_value(MeetingProvider::GoogleMeet).unwrap(), "googleMeet");
        assert_eq!(serde_json::from_value::<QualifyingMeeting>(json).unwrap(), m);
    }

    // ---- sync_request / apply against a real store ----

    const START_MS: i64 = 4_102_480_800_000; // 2100-01-01T10:00:00Z

    fn event_json(id: &str, extra: &str) -> String {
        format!(
            r#"{{"id": "{id}", "summary": "{id}", "start": {{"dateTime": "2100-01-01T10:00:00Z"}}, "end": {{"dateTime": "2100-01-01T11:00:00Z"}}, "hangoutLink": "https://meet.google.com/abc"{extra}}}"#
        )
    }

    fn result_json(events: &[String], token: Option<&str>) -> String {
        let token = token.map(|t| format!(r#", "nextSyncToken": "{t}""#)).unwrap_or_default();
        format!(r#"{{"items": [{}]{token}}}"#, events.join(","))
    }

    /// A store whose own device is `dev-1`, holding one row per id (all at START_MS).
    fn store_with_rows(ids: &[&str]) -> Store {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-1");
        let items: Vec<NewCalendarEventItem> = ids
            .iter()
            .map(|id| {
                let mut m = mapping_meeting(MeetingSource::GoogleCalendar);
                m.id = id.to_string();
                m.start_unix_ms = START_MS;
                calendar_event_item(&m, "dev-1").unwrap().into()
            })
            .collect();
        store.upsert_calendar_event_items(&items).unwrap();
        store
    }

    fn shown(store: &Store) -> Vec<String> {
        store.upcoming_calendar_events(0, i64::MAX, 50).unwrap().into_iter().map(|r| r.external_id).collect()
    }

    fn xid(id: &str) -> String {
        calendar_external_id(id, START_MS)
    }

    #[test]
    fn external_id_format_is_shared_with_the_item_mapping() {
        let mut m = mapping_meeting(MeetingSource::GoogleCalendar);
        m.id = "abc".into();
        m.start_unix_ms = 1_234_567;
        assert_eq!(calendar_external_id("abc", 1_234_567), "abc#1234");
        assert_eq!(calendar_event_item(&m, "d").unwrap().external_id, "abc#1234");
    }

    #[test]
    fn sync_result_reports_dropped_and_declined_events() {
        let declined = event_json("dec", r#", "attendees": [{"email": "me@x.com", "self": true, "responseStatus": "declined"}]"#);
        let unqualified = r#"{"id": "bare", "start": {"dateTime": "2100-01-01T10:00:00Z"}, "end": {"dateTime": "2100-01-01T11:00:00Z"}}"#.to_string();
        let r = sync_result_from_json(&result_json(&[event_json("ok", ""), declined, unqualified, r#"{"id": "gone", "status": "cancelled"}"#.into()], Some("t")));
        assert_eq!(r.cancelled_external_ids, ["gone"]);
        let mut dropped = r.dropped_event_ids.clone();
        dropped.sort();
        assert_eq!(dropped, ["bare", "dec"]);
    }

    #[test]
    fn apply_marks_cancelled_events_instead_of_deleting() {
        let store = store_with_rows(&["evt-1", "evt-2"]);
        let baseline = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-0"));
        let out = apply(&store, "a@x.com", &baseline, &[], &[], 0).unwrap();
        assert!(!out.deletion_failed && out.token_saved);
        assert_eq!((out.changed, out.baseline), (2, true));
        assert_eq!(shown(&store), [xid("evt-1"), xid("evt-2")]);

        let delta = result_json(&[r#"{"id": "evt-2", "status": "cancelled"}"#.into()], Some("tok-1"));
        let out = apply(&store, "a@x.com", &delta, &[], &[], 5).unwrap();
        assert!(!out.deletion_failed && out.token_saved);
        // The log's delta size: one cancelled event, while `meetings` is the whole merged list.
        assert_eq!((out.changed, out.baseline), (1, false));
        assert_eq!((out.marked, out.unmarked), (1, 0));
        assert_eq!(shown(&store), [xid("evt-1")]);
        // Bringing it back un-hides it.
        let back = result_json(&[event_json("evt-2", "")], Some("tok-2"));
        let out = apply(&store, "a@x.com", &back, &[], &[], 6).unwrap();
        assert_eq!((out.marked, out.unmarked), (0, 1));
        assert_eq!(shown(&store).len(), 2);
    }

    #[test]
    fn apply_hides_a_moved_meetings_old_slot() {
        let store = store_with_rows(&["evt-1"]);
        let baseline = result_json(&[event_json("evt-1", "")], Some("tok-0"));
        apply(&store, "a@x.com", &baseline, &[], &[], 0).unwrap();
        // The meeting moves an hour later: the delta reports the same id at a new start,
        // and this device has already stored a row for the new slot.
        let t2 = START_MS + 3_600_000;
        let moved = meeting("evt-1", "evt-1", t2, MeetingSource::GoogleCalendar);
        store.upsert_calendar_event_items(&[calendar_event_item(&moved, "dev-1").unwrap().into()]).unwrap();
        let moved_json = r#"{"id": "evt-1", "summary": "evt-1", "start": {"dateTime": "2100-01-01T11:00:00Z"}, "end": {"dateTime": "2100-01-01T12:00:00Z"}, "hangoutLink": "https://meet.google.com/abc"}"#;
        let delta = result_json(&[moved_json.into()], Some("tok-1"));
        let out = apply(&store, "a@x.com", &delta, &[], &[], 5).unwrap();
        assert!(!out.deletion_failed && out.token_saved);
        assert_eq!((out.marked, out.unmarked), (1, 0));
        let new_id = calendar_external_id("evt-1", t2);
        assert_eq!(shown(&store), [new_id]);
    }

    #[test]
    fn reconnect_after_forget_restores_meetings() {
        let store = store_with_rows(&["evt-1", "evt-2"]);
        let seed = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-0"));
        apply(&store, "a@x.com", &seed, &[], &[], 0).unwrap();
        // Disconnect: the rows are hidden and the stored token goes with the account.
        let out = store.forget_calendar_account("google_calendar", "a@x.com", 5).unwrap();
        assert_eq!(out.marked, 2);
        assert!(shown(&store).is_empty());
        assert_eq!(store.get_calendar_sync_token("a@x.com").unwrap(), None);
        // Reconnect: no token is sent, so the first sync is a baseline ...
        assert_eq!(sync_request(&store, "a@x.com").unwrap().args_json, "{}");
        // ... and its replace brings back everything still on the calendar.
        let again = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-1"));
        let out = apply(&store, "a@x.com", &again, &[], &[], 6).unwrap();
        assert_eq!((out.marked, out.unmarked), (0, 2));
        assert_eq!(shown(&store), [xid("evt-1"), xid("evt-2")]);
    }

    #[test]
    fn delta_after_restart_marks_only_reported_changes() {
        // The app relaunched: token and presence are stored, but the in-memory list of
        // known meetings is empty. The first call is a delta folded onto nothing.
        let store = store_with_rows(&["evt-1", "evt-2", "evt-3"]);
        let seed = result_json(&[event_json("evt-1", ""), event_json("evt-2", ""), event_json("evt-3", "")], Some("stored"));
        apply(&store, "a@x.com", &seed, &[], &[], 0).unwrap();
        let delta = result_json(&[r#"{"id": "evt-3", "status": "cancelled"}"#.into(), event_json("evt-1", "")], Some("tok-1"));
        let out = apply(&store, "a@x.com", &delta, &[], &[], 5).unwrap();
        assert_eq!((out.marked, out.unmarked), (1, 0));
        assert_eq!(shown(&store), [xid("evt-1"), xid("evt-2")]);
    }

    #[test]
    fn baseline_without_token_does_not_replace() {
        let store = store_with_rows(&["evt-1", "evt-2"]);
        let seed = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-0"));
        apply(&store, "a@x.com", &seed, &[], &[], 0).unwrap();
        // Token lost; a response with no next token is not a complete baseline, so it
        // must not make evt-2 absent just because it was not listed.
        store.clear_calendar_sync_token("a@x.com").unwrap();
        let partial = result_json(&[event_json("evt-1", "")], None);
        let out = apply(&store, "a@x.com", &partial, &[], &[], 5).unwrap();
        assert_eq!((out.marked, out.unmarked), (0, 0));
        assert_eq!(shown(&store).len(), 2);
    }

    #[test]
    fn declined_or_unqualified_update_marks_row() {
        let store = store_with_rows(&["evt-1", "evt-2"]);
        let seed = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-0"));
        apply(&store, "a@x.com", &seed, &[], &[], 0).unwrap();
        let declined = event_json("evt-1", r#", "attendees": [{"email": "me@x.com", "self": true, "responseStatus": "declined"}]"#);
        let out = apply(&store, "a@x.com", &result_json(&[declined], Some("tok-1")), &[], &[], 5).unwrap();
        assert_eq!(out.marked, 1);
        assert_eq!(shown(&store), [xid("evt-2")]);
        // No longer a meeting (link and attendees removed).
        let bare = r#"{"id": "evt-2", "start": {"dateTime": "2100-01-01T10:00:00Z"}, "end": {"dateTime": "2100-01-01T11:00:00Z"}}"#;
        let out = apply(&store, "a@x.com", &result_json(&[bare.into()], Some("tok-2")), &[], &[], 6).unwrap();
        assert_eq!(out.marked, 1);
        assert!(shown(&store).is_empty());
    }

    #[test]
    fn baseline_replace_marks_meetings_gone_from_the_calendar() {
        let store = store_with_rows(&["evt-1", "evt-2"]);
        let seed = result_json(&[event_json("evt-1", ""), event_json("evt-2", "")], Some("tok-0"));
        apply(&store, "a@x.com", &seed, &[], &[], 0).unwrap();
        store.clear_calendar_sync_token("a@x.com").unwrap();
        // A fresh complete baseline lists only evt-1: evt-2 vanished while we were away.
        let baseline = result_json(&[event_json("evt-1", "")], Some("tok-1"));
        let out = apply(&store, "a@x.com", &baseline, &[], &[], 5).unwrap();
        assert_eq!((out.marked, out.unmarked), (1, 0));
        assert_eq!(shown(&store), [xid("evt-1")]);
    }

    #[test]
    fn request_carries_the_stored_token_and_apply_advances_it_only_after_the_presence_write_succeeds() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(sync_request(&store, "a@x.com").unwrap(), ToolCall { tool: "sync_events".into(), args_json: "{}".into() });
        let json = r#"{"items": [
            {"id": "evt-1", "summary": "Active", "start": {"dateTime": "2100-01-01T10:00:00Z"}, "end": {"dateTime": "2100-01-01T11:00:00Z"}, "hangoutLink": "https://meet.google.com/abc"},
            {"id": "evt-2", "status": "cancelled"}
        ], "nextSyncToken": "tok-1"}"#;
        let out = apply(&store, "a@x.com", json, &[], &[], 0).unwrap();
        assert!(!out.needs_full_resync && !out.deletion_failed && out.token_saved);
        assert_eq!(out.cancelled_count, 1);
        assert_eq!(out.meetings.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["evt-1"]);
        let req = sync_request(&store, "a@x.com").unwrap();
        assert_eq!(serde_json::from_str::<serde_json::Value>(&req.args_json).unwrap()["sync_token"], "tok-1");

        // A resync response clears the token and keeps the known list.
        let out = apply(&store, "a@x.com", r#"{"needsFullResync": true}"#, &out.meetings, &out.schedule, 0).unwrap();
        assert!(out.needs_full_resync);
        assert_eq!(out.meetings.len(), 1);
        assert_eq!(sync_request(&store, "a@x.com").unwrap().args_json, "{}");

        // Malformed result: nothing changes, no token.
        let out = apply(&store, "a@x.com", "not json", &out.meetings, &out.schedule, 0).unwrap();
        assert!(!out.needs_full_resync && !out.token_saved);
        assert_eq!(out.meetings.len(), 1);
    }

    // ---- synced meetings (other devices' calendar events) ----

    fn row(id: i64, ext: &str, source: &str, title: &str, start: i64) -> memory::synced_calendar::SyncedCalendarEvent {
        memory::synced_calendar::SyncedCalendarEvent {
            row_id: id,
            external_id: ext.into(),
            source: source.into(),
            title: title.into(),
            start_unix_ms: start,
            attendees: vec![],
            device_id: Some("other".into()),
        }
    }

    #[test]
    fn a_synced_row_becomes_a_meeting_with_the_default_length() {
        let mut r = row(1, "evt1#1785949200", "apple_calendar", "Genesys Architecture Follow Up", 1_785_949_200_000);
        r.attendees = vec!["Ana".into()];
        let m = synced_event_meeting(&r).unwrap();
        assert_eq!((m.id.as_str(), m.source), ("evt1", MeetingSource::Calendar));
        assert_eq!(m.end_unix_ms - m.start_unix_ms, SYNCED_MEETING_DEFAULT_LEN_MS);
        assert_eq!(m.attendees, ["Ana"]);
        assert_eq!((m.self_response, m.conference_link.is_none(), m.self_is_organizer), (None, true, false));
    }

    #[test]
    fn a_synced_id_without_a_numeric_suffix_keeps_the_whole_id() {
        let m = synced_event_meeting(&row(1, "old-format", "google_calendar", "X", 1000)).unwrap();
        assert_eq!((m.id.as_str(), m.source), ("old-format", MeetingSource::GoogleCalendar));
        assert_eq!(synced_event_meeting(&row(1, "a#b", "google_calendar", "X", 1000)).unwrap().id, "a#b");
    }

    #[test]
    fn a_blank_title_or_unknown_source_is_not_a_meeting() {
        assert!(synced_event_meeting(&row(1, "a#1", "google_calendar", "  ", 1000)).is_none());
        assert!(synced_event_meeting(&row(1, "a#1", "", "X", 1000)).is_none());
    }

    #[test]
    fn the_local_copy_wins_on_start_and_normalized_title() {
        let local = vec![meeting("L1", "Standup", 5_000, MeetingSource::Calendar)];
        let synced = vec![row(1, "other#5", "google_calendar", "  STANDUP ", 5_000), row(2, "x#6", "google_calendar", "Standup", 6_000)];
        let out = synced_additions(&local, &synced);
        assert_eq!(out.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["x"], "same start+title is dropped; another start stays");
    }

    #[test]
    fn the_local_copy_wins_on_external_id_even_when_the_title_differs() {
        let local = vec![meeting("abc", "Renamed here", 5_000, MeetingSource::GoogleCalendar)];
        let synced = vec![row(1, "abc#5", "google_calendar", "Old name", 5_000)];
        assert!(synced_additions(&local, &synced).is_empty());
    }

    #[test]
    fn a_local_meeting_the_panel_hides_still_blocks_its_synced_twin() {
        // `local` is the unfiltered list, so a declined or all-day local meeting is in it.
        let mut declined = meeting("L1", "Hidden here", 5_000, MeetingSource::Calendar);
        declined.self_response = Some(SelfResponse::Declined);
        assert!(synced_additions(&[declined], &[row(1, "z#5", "apple_calendar", "Hidden here", 5_000)]).is_empty());
    }

    #[test]
    fn one_meeting_from_two_synced_sources_is_one_row_preferring_google() {
        let mut apple = row(1, "A#10", "apple_calendar", "FMA Partner Connect", 10_000);
        apple.attendees = vec!["Ana".into()];
        let google = row(2, "G#10", "google_calendar", "FMA Partner Connect", 10_000);
        for order in [vec![apple.clone(), google.clone()], vec![google.clone(), apple.clone()]] {
            let out = synced_additions(&[], &order);
            assert_eq!(out.len(), 1);
            assert_eq!((out[0].id.as_str(), out[0].source), ("G", MeetingSource::GoogleCalendar));
        }
    }

    #[test]
    fn two_apple_copies_prefer_more_attendees_then_the_lower_row() {
        let mut a = row(1, "A#10", "apple_calendar", "Sync", 10_000);
        let mut b = row(2, "B#10", "apple_calendar", "Sync", 10_000);
        assert_eq!(synced_additions(&[], &[b.clone(), a.clone()])[0].id, "A");
        b.attendees = vec!["Ana".into()];
        assert_eq!(synced_additions(&[], &[a.clone(), b.clone()])[0].id, "B");
        a.attendees = vec!["Ana".into()];
        assert_eq!(synced_additions(&[], &[b, a])[0].id, "A");
    }

    #[test]
    fn additions_are_sorted_by_start() {
        let out = synced_additions(&[], &[row(1, "b#2", "apple_calendar", "B", 2_000), row(2, "a#1", "apple_calendar", "A", 1_000)]);
        assert_eq!(out.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    }

    #[test]
    fn synced_meetings_json_reads_the_store_and_leaves_out_own_and_removed_rows() {
        let store = Store::open_in_memory().unwrap();
        let item = |dev: &str, src: &str, id: &str, ts: i64, title: &str| NewCalendarEventItem {
            device_id: dev.into(),
            source: src.into(),
            external_id: id.into(),
            ts_unix_ms: ts,
            title: title.into(),
            actors: vec![],
        };
        store
            .upsert_calendar_event_items(&[
                item("other", "apple_calendar", "g1#9", 9_000, "Genesys Architecture Follow Up"),
                item("other", "apple_calendar", "dup#10", 10_000, "FMA Partner Connect"),
                item("other", "google_calendar", "dup2#10", 10_000, "FMA Partner Connect"),
                item("me", "apple_calendar", "mine#11", 11_000, "Mine"),
                item("other", "apple_calendar", "gone#12", 12_000, "Cancelled"),
            ])
            .unwrap();
        // The sending device (the rows' owner) stops reporting the meeting: it marks its row removed.
        store.set_own_device_id("other");
        let pe = |id: &str, ts: i64| PresentEvent { external_id: id.into(), start_unix_ms: ts };
        let all = [pe("g1#9", 9_000), pe("dup#10", 10_000), pe("gone#12", 12_000)];
        store.calendar_presence_replace("apple_calendar", "eventkit", None, &all, 1).unwrap();
        store.calendar_presence_replace("apple_calendar", "eventkit", None, &all[..2], 2).unwrap();
        store.set_own_device_id("");
        let json = synced_meetings_json(&store, "me", 0, 100_000, "[]").unwrap();
        let out: Vec<QualifyingMeeting> = serde_json::from_str(&json).unwrap();
        assert_eq!(out.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Genesys Architecture Follow Up", "FMA Partner Connect"]);
        assert_eq!(out[1].source, MeetingSource::GoogleCalendar);
        let local = serde_json::to_string(&[meeting("L", "fma partner connect", 10_000, MeetingSource::Calendar)]).unwrap();
        let out: Vec<QualifyingMeeting> = serde_json::from_str(&synced_meetings_json(&store, "me", 0, 100_000, &local).unwrap()).unwrap();
        assert_eq!(out.len(), 1);
        assert!(synced_meetings_json(&store, "me", 0, 1, "not json").is_err());
    }

    #[test]
    fn the_schedule_holds_every_event_not_only_meetings_and_marks_all_day_ones() {
        let json = r#"{"items":[
            {"id":"solo","summary":"Dentist","start":{"dateTime":"2026-11-30T09:00:00-05:00"},"end":{"dateTime":"2026-11-30T10:00:00-05:00"},"location":"12 Main St"},
            {"id":"sync","summary":"Sync","start":{"dateTime":"2026-11-30T11:00:00-05:00"},"end":{"dateTime":"2026-11-30T11:30:00-05:00"},
             "attendees":[{"email":"me@x.com","self":true,"responseStatus":"declined"},{"displayName":"Ann Lee","email":"ann@x.com"}]},
            {"id":"hol","summary":"Holiday","start":{"date":"2026-12-01"},"end":{"date":"2026-12-02"}},
            {"id":"wl","summary":"Home","eventType":"workingLocation","start":{"date":"2026-12-01"},"end":{"date":"2026-12-02"}},
            {"id":"gone","status":"cancelled","summary":"Old","start":{"dateTime":"2026-11-30T12:00:00-05:00"},"end":{"dateTime":"2026-11-30T13:00:00-05:00"}},
            {"id":"nostart","summary":"Broken"}
        ],"nextSyncToken":"t"}"#;
        let r = sync_result_from_json(json);
        // Only `sync` is a meeting; the schedule also has the appointment and the all-day event.
        assert_eq!(r.active_meetings.len(), 1);
        let titles: Vec<_> = r.schedule_events.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Dentist", "Sync", "Holiday"]);
        assert_eq!(r.schedule_events[0].location, "12 Main St");
        assert_eq!(r.schedule_events[1].attendees, ["Ann Lee"]);
        assert_eq!(r.schedule_events[1].self_response, Some(SelfResponse::Declined));
        let holiday = &r.schedule_events[2];
        assert!(holiday.all_day && holiday.end_unix_ms - holiday.start_unix_ms >= 23 * 3_600_000);
        for gone in ["wl", "gone", "nostart"] {
            assert!(r.unscheduled_ids.iter().any(|i| i == gone) || gone == "nostart", "{gone}");
        }
    }

    #[test]
    fn apply_schedule_folds_a_delta_into_the_known_events() {
        let ev = |id: &str, title: &str, end: i64| ScheduleEvent { id: id.into(), title: title.into(), start_unix_ms: end - 10, end_unix_ms: end, ..Default::default() };
        let existing = vec![ev("a", "Old title", 100), ev("b", "Over", 5), ev("c", "Cancelled", 100)];
        let result = SyncResult { schedule_events: vec![ev("a", "New title", 200), ev("d", "Added", 300)], unscheduled_ids: vec!["c".into()], ..Default::default() };
        let out = apply_schedule(&existing, &result, 50);
        let titles: Vec<_> = out.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["New title", "Added"]);
    }
}
