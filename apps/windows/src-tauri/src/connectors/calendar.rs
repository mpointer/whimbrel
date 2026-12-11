//! Google Calendar polling and calendar triggers (M3.3 Task 7).
//!
//! Every five minutes, per connected account: ask core what to call
//! (`calendar::sync_request`), run that one tool call through a freshly spawned Node
//! connector, and hand the result back to core (`calendar::apply`). Core owns the sync
//! token, the decoding and the merge; the shell owns the timer, the token refresh and the
//! process. ADR 0001 holds: the network call runs off the store actor, between two short
//! store calls.
//!
//! The same loop raises the lead-time prompt, because it already has today's meetings.
//!
//! The calendar rows sync sends are written once per round, from every account merged and cut
//! to the next 14 days ([`SYNC_HORIZON_MS`]), as the Mac does (fe473ad5, c640ca4f). They are
//! sent for phones and other computers. This PC's schedule does not come from them
//! ([`synced_meetings`] skips its own), but core reads them here too, for example to file
//! meetings under topics and to show a topic's next meeting (48 hours ahead). Writing each
//! account's whole list on its own made an invite shared by two accounts flip its one row
//! between the two copies on every poll, each flip a new `local_seq` and a new row on the relay.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use api::connectors::calendar::{self, QualifyingMeeting, ScheduleEvent, SelfResponse};
use api::meetings::trigger;
use tauri::{AppHandle, Emitter};

use super::accounts;
use super::node::{self, GOOGLE_CALENDAR};
use crate::error::CommandError;
use crate::meetings::service::Pending;
use crate::secrets::SecretStore;
use crate::settings::SettingsFile;
use crate::store_actor::StoreHandle;
use crate::syncing::config::SyncConfig;

/// Sent to the windows after each calendar round, synced or not.
pub const CALENDAR_SYNCED_EVENT: &str = "calendar-synced";

/// The Mac's 5-minute calendar poll.
pub const POLL: Duration = Duration::from_secs(5 * 60);
/// The Mac's 15-second check for a meeting whose lead window has opened.
pub const TRIGGER_CHECK: Duration = Duration::from_secs(15);
/// What the connector's sync tool is called.
pub const SYNC_TOOL: &str = "sync_events";

/// A meeting qualifies for a prompt when it has a conference link or someone else is
/// invited — the Mac's `qualify`, minus its EventKit calendar opt-in, which Windows has no
/// equivalent for (there is no local calendar to opt in to).
pub fn qualifies(meeting: &QualifyingMeeting) -> bool {
    meeting.conference_link.is_some() || meeting.attendees.len() > 1
}

/// One account's poll, as a pure sequence the caller drives: core builds the request, the
/// caller performs it, core applies the answer. `needs_full_resync` gets one retry, which
/// is what core asks for when Google rejects a stale sync token.
pub struct Poller {
    pub store: StoreHandle,
    pub secrets: Arc<dyn SecretStore>,
    pub config: SyncConfig,
    pub connectors_root: std::path::PathBuf,
    /// This device's id, for the calendar rows the Library shows.
    pub device_id: String,
}

impl Poller {
    /// Runs the connector's `sync_events` for `email` and applies the result to the
    /// meetings that account already had.
    ///
    /// `existing` matters: after the first sync, Google's connector returns only what
    /// changed since the stored sync token, and core merges that delta into what it is
    /// given. Passing an empty list would throw the calendar away on every poll and leave
    /// the app with whatever the last delta happened to contain. The same holds for
    /// `existing_schedule`, the account's every event (meeting or not) that Ask reads.
    pub fn poll_account(
        &self,
        email: &str,
        existing: Vec<QualifyingMeeting>,
        existing_schedule: Vec<ScheduleEvent>,
    ) -> Result<(Vec<QualifyingMeeting>, Vec<ScheduleEvent>), CommandError> {
        self.poll_account_with(email, existing, existing_schedule, 0)
    }

    /// Drops the stored sync token so the next request asks for everything. The app keeps
    /// its meetings in memory, so after a launch a delta has nothing to merge into and the
    /// day would look empty until an event happened to change.
    pub fn forget_sync_token(&self, email: &str) -> Result<(), CommandError> {
        let account = email.to_string();
        self.store
            .call_blocking(move |s| s.clear_calendar_sync_token(&account).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)
    }

    fn poll_account_with(
        &self,
        email: &str,
        existing: Vec<QualifyingMeeting>,
        existing_schedule: Vec<ScheduleEvent>,
        attempt: u8,
    ) -> Result<(Vec<QualifyingMeeting>, Vec<ScheduleEvent>), CommandError> {
        let account = email.to_string();
        let request = self
            .store
            .call_blocking(move |s| calendar::sync_request(s, &account).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)?;

        let token = accounts::fresh_access_token(&*self.secrets, &self.config, email)?;
        let result = self.call_tool(&request.tool, &request.args_json, &token)?;

        let (account, now) = (email.to_string(), chrono::Utc::now().timestamp_millis());
        let outcome = self
            .store
            .call_blocking(move |s| calendar::apply(s, &account, &result, &existing, &existing_schedule, now).map_err(|e| e.to_string()))?
            .map_err(CommandError::store)?;

        if outcome.needs_full_resync && attempt == 0 {
            tracing::info!(email, "the calendar sync token was rejected; asking for a full resync");
            return self.poll_account_with(email, Vec::new(), Vec::new(), 1);
        }
        // `changed` is what Google sent this poll; `known_meetings` is the whole merged list (recurring
        // occurrences years ahead), which is not rows written: unchanged rows are left alone.
        tracing::info!(
            email,
            changed = outcome.changed,
            baseline = outcome.baseline,
            cancelled = outcome.cancelled_count,
            known_meetings = outcome.meetings.len(),
            "calendar sync applied"
        );
        Ok((outcome.meetings, outcome.schedule))
    }

    /// Writes one round's meetings (`upcoming_events`) into the store as calendar rows, so they sync
    /// to the phones and the other computers, as the Mac's do.
    fn store_events(&self, meetings: Vec<QualifyingMeeting>) {
        let device_id = self.device_id.clone();
        let count = meetings.len();
        let stored = self.store.call_blocking(move |s| store_events(s, &meetings, &device_id));
        match stored {
            Ok(Ok(())) => tracing::debug!(count, "stored calendar events"),
            Ok(Err(e)) | Err(CommandError::Store { message: e }) => tracing::warn!(error = %e, "could not store calendar events"),
            Err(e) => tracing::warn!(error = %e, "could not store calendar events"),
        }
    }

    /// One connector call, on the long-lived child `node` keeps for this account.
    fn call_tool(&self, tool: &str, args_json: &str, token: &str) -> Result<String, CommandError> {
        node::call_connector(&self.connectors_root, GOOGLE_CALENDAR, "calendar", tool, args_json, token)
    }
}

/// The calendar rows for one round: every account's meetings, in account order, cut at
/// `window_end_unix_ms` (the connector keeps every occurrence of a recurring meeting, years ahead)
/// and merged with `merge_meetings`, so a meeting on two accounts is one row and the first
/// account's copy always wins. Meetings the user declined are left out, as the Mac's sync does, so
/// phones never remind about them. The filter runs before the merge, so a meeting declined on one
/// account and accepted on another is still stored from the accepted copy.
pub fn upcoming_events(per_account: &[Vec<QualifyingMeeting>], window_end_unix_ms: i64) -> Vec<QualifyingMeeting> {
    let all: Vec<QualifyingMeeting> = per_account
        .iter()
        .flatten()
        .filter(|m| m.start_unix_ms < window_end_unix_ms && m.self_response != Some(SelfResponse::Declined))
        .cloned()
        .collect();
    calendar::merge_meetings(&[], &all)
}

/// Upserts `meetings` as calendar rows on `(source, external_id)`: re-syncing the same event leaves
/// its row (and its `local_seq`) alone unless its content changed.
pub fn store_events(store: &memory::Store, meetings: &[QualifyingMeeting], device_id: &str) -> Result<(), String> {
    let items: Vec<memory::NewCalendarEventItem> =
        meetings.iter().filter_map(|m| calendar::calendar_event_item(m, device_id)).map(Into::into).collect();
    if items.is_empty() {
        return Ok(());
    }
    store.upsert_calendar_event_items(&items).map_err(|e| e.to_string())
}

/// How far ahead the stored meetings reach. The phone's Today looks as far as the end of next
/// week (spec 2026-12-04-today-lookahead-design.md), up to 13 days from a Monday, so the
/// computers sync the next 14 days.
pub const SYNC_HORIZON_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// The end of the stored window: [`SYNC_HORIZON_MS`] from `now_unix_ms`.
pub fn sync_window_end(now_unix_ms: i64) -> i64 {
    now_unix_ms + SYNC_HORIZON_MS
}

/// How far ahead other devices' synced meetings are read. The senders store 14 days for the
/// phones; what this PC shows from them stays the next 48 hours.
const SYNCED_LOOKAHEAD_MS: i64 = 48 * 60 * 60 * 1000;

/// Calendar events other devices sent through sync (core's `synced_additions`, #792) that are not
/// over at `now_unix_ms` and that `local_all` does not already hold. They are not qualified again
/// here: the sender stores only meetings that qualified there, and a synced row has lost what that
/// test read (no conference link, and a Mac lists only the other attendees, so a one-to-one meeting
/// arrives with one name and failed this PC's `qualifies`). `local_all` is this PC's whole list, unfiltered, so a synced twin never brings
/// back a meeting the PC left out. Display and Meeting Prep only: the meeting trigger never reads
/// these, so a meeting that exists only on another device can't prompt or record here.
pub fn synced_meetings(s: &memory::Store, local_all: &[QualifyingMeeting], now_unix_ms: i64) -> Vec<QualifyingMeeting> {
    let own = s.own_device_id().unwrap_or_default();
    // A synced meeting runs the default 30 minutes, so one that started earlier than that is over.
    let from = now_unix_ms - calendar::SYNCED_MEETING_DEFAULT_LEN_MS;
    match s.synced_calendar_events(&own, from, now_unix_ms + SYNCED_LOOKAHEAD_MS) {
        Ok(rows) => calendar::synced_additions(local_all, &rows)
            .into_iter()
            .filter(|m| m.end_unix_ms > now_unix_ms)
            .collect(),
        Err(e) => {
            tracing::warn!(error = %e, "could not read the calendar events synced from other devices");
            Vec::new()
        }
    }
}

/// `local` (this PC's meetings, already merged and filtered) with `synced` added, soonest first. The
/// sort is stable, so a local meeting stays ahead of a synced one starting at the same time.
pub fn with_synced(mut local: Vec<QualifyingMeeting>, synced: Vec<QualifyingMeeting>) -> Vec<QualifyingMeeting> {
    if synced.is_empty() {
        return local;
    }
    local.extend(synced);
    local.sort_by_key(|m| m.start_unix_ms);
    local
}

/// What Today's schedule, Upcoming, the next-meeting card and Meeting Prep read: this PC's
/// `upcoming` meetings plus other devices' synced ones. Works with no calendar connected here
/// too (then it is only the synced ones). Never the trigger's list: that stays `upcoming`.
pub fn shown_meetings(calendar: Option<&CalendarService>, s: &memory::Store, now_unix_ms: i64) -> Vec<QualifyingMeeting> {
    let (all, upcoming) = calendar.map(|c| (c.meetings(), c.upcoming(now_unix_ms))).unwrap_or_default();
    with_synced(upcoming, synced_meetings(s, &all, now_unix_ms))
}

/// The calendar half of the meetings service: polls the connected accounts and prompts
/// when a meeting is about to start.
pub struct CalendarService {
    poller: Poller,
    settings: Arc<Mutex<SettingsFile>>,
    pending: Arc<Pending>,
    app: AppHandle,
    /// The last good meetings per account, so a failed poll doesn't empty the list and
    /// the next delta has something to merge into (the Mac keeps them the same way).
    known: Mutex<HashMap<String, Vec<QualifyingMeeting>>>,
    /// The same per account, but every event (meeting or not, all-day too), for Ask's schedule answers.
    known_schedule: Mutex<HashMap<String, Vec<ScheduleEvent>>>,
    /// When each account last synced, and why it didn't, for Settings.
    status: Mutex<SyncStatus>,
    /// Per account: Google refusing the Calendar API (a 403 that core sorts as access not granted or
    /// blocked; core::connectors::google_error). Kept until that account syncs, is re-added or removed.
    access: Mutex<HashMap<String, &'static str>>,
}

/// What Settings shows about the last round.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncStatus {
    pub last_synced_unix_ms: Option<i64>,
    pub error: Option<String>,
}

pub fn start(
    app: AppHandle,
    poller: Poller,
    settings: Arc<Mutex<SettingsFile>>,
    pending: Arc<Pending>,
) -> Arc<CalendarService> {
    let service = Arc::new(CalendarService {
        poller,
        settings,
        pending,
        app,
        known: Mutex::new(HashMap::new()),
        known_schedule: Mutex::new(HashMap::new()),
        status: Mutex::new(SyncStatus::default()),
        access: Mutex::new(HashMap::new()),
    });
    let loops = service.clone();
    let spawned = std::thread::Builder::new().name("whimbrel-calendar".into()).spawn(move || loops.run());
    if let Err(e) = spawned {
        tracing::error!(error = %e, "could not start calendar polling");
    }
    service
}

impl CalendarService {
    /// Every connected account's meetings, as of their last good sync.
    pub fn meetings(&self) -> Vec<QualifyingMeeting> {
        self.known.lock().unwrap().values().flatten().cloned().collect()
    }

    /// Every connected account's events, meetings or not, as of their last good sync. Ask reads these.
    pub fn schedule(&self) -> Vec<ScheduleEvent> {
        self.known_schedule.lock().unwrap().values().flatten().cloned().collect()
    }

    /// The meetings a prompt could still fire for: qualifying, and not yet over.
    pub fn upcoming(&self, now_unix_ms: i64) -> Vec<QualifyingMeeting> {
        let mut upcoming: Vec<QualifyingMeeting> =
            self.meetings().into_iter().filter(|m| qualifies(m) && m.end_unix_ms > now_unix_ms).collect();
        upcoming.sort_by_key(|m| m.start_unix_ms);
        upcoming
    }

    pub fn status(&self) -> SyncStatus {
        self.status.lock().unwrap().clone()
    }

    /// Each account Google keeps from the Calendar API, with core's code for why.
    pub fn access_issues(&self) -> HashMap<String, &'static str> {
        self.access.lock().unwrap().clone()
    }

    /// Records what a round said about `email`'s calendar access, logging only a change.
    fn note_access(&self, email: &str, error: Option<&str>) {
        let code = error.and_then(api::connectors::google_error::classify_calendar_error).map(|c| c.code);
        let mut access = self.access.lock().unwrap();
        let changed = match (code, error) {
            (Some(code), _) => access.insert(email.to_string(), code) != Some(code),
            // A success clears it; another kind of failure leaves what was known.
            (None, None) => access.remove(email).is_some(),
            (None, Some(_)) => false,
        };
        if changed {
            match access.get(email) {
                Some(code) => tracing::warn!(email, code, "Google is keeping Whimbrel from this calendar"),
                None => tracing::info!(email, "calendar access works again"),
            }
        }
    }

    /// Polls now, whatever the timer says (after connecting an account, say).
    pub fn poll_now(&self) {
        self.poll(false)
    }

    /// The first poll after launch asks for every event, not the changes since last time.
    fn poll(&self, full: bool) {
        let emails = match self.accounts() {
            Ok(emails) => emails,
            Err(e) => {
                tracing::warn!(error = %e, "could not list calendar accounts");
                return;
            }
        };
        let mut failure = None;
        for email in emails.iter().cloned() {
            if full {
                if let Err(e) = self.poller.forget_sync_token(&email) {
                    tracing::warn!(email, error = %e, "could not ask for a full calendar sync");
                }
            }
            let existing = self.known.lock().unwrap().get(&email).cloned().unwrap_or_default();
            let existing_schedule = self.known_schedule.lock().unwrap().get(&email).cloned().unwrap_or_default();
            match self.poller.poll_account(&email, existing, existing_schedule) {
                Ok((meetings, schedule)) => {
                    tracing::info!(email, meetings = meetings.len(), "calendar synced");
                    self.note_access(&email, None);
                    self.known_schedule.lock().unwrap().insert(email.clone(), schedule);
                    self.known.lock().unwrap().insert(email, meetings);
                }
                // A failed account keeps whatever it had: a flat network is not an empty day.
                Err(e) => {
                    tracing::warn!(email, error = %e, "calendar sync failed");
                    self.note_access(&email, Some(&e.to_string()));
                    failure.get_or_insert_with(|| e.to_string());
                }
            }
        }
        // One write for the round, in account order, so the same account's copy wins every time.
        let per_account: Vec<Vec<QualifyingMeeting>> = {
            let known = self.known.lock().unwrap();
            emails.iter().filter_map(|e| known.get(e).cloned()).collect()
        };
        self.poller.store_events(upcoming_events(&per_account, sync_window_end(chrono::Utc::now().timestamp_millis())));
        {
            let mut status = self.status.lock().unwrap();
            status.error = failure;
            if status.error.is_none() {
                status.last_synced_unix_ms = Some(chrono::Utc::now().timestamp_millis());
            }
        }
        // Today's Upcoming reads the meetings kept here; at launch they arrive only with this first round.
        let _ = self.app.emit(CALENDAR_SYNCED_EVENT, ());
    }

    /// Forgets an account's meetings when it is disconnected.
    pub fn forget(&self, email: &str) {
        self.known.lock().unwrap().remove(email);
        self.known_schedule.lock().unwrap().remove(email);
        self.access.lock().unwrap().remove(email);
    }

    fn accounts(&self) -> Result<Vec<String>, CommandError> {
        self.poller
            .store
            .call_blocking(|s| api::connectors::accounts::list(s, accounts::CALENDAR).map_err(|e| e.to_string()))?
            .map(|a| a.emails)
            .map_err(CommandError::store)
    }

    fn run(self: Arc<Self>) {
        let mut prompted = self.settings.lock().unwrap().prompted_meetings(chrono::Utc::now().timestamp_millis());
        let mut acted_on: std::collections::HashSet<String> = prompted.keys().cloned().collect();
        let mut last_poll = std::time::Instant::now() - POLL;
        let mut first = true;
        crate::meetings::perf::background_thread();
        loop {
            // Held while the PC is locked, asleep or on the screen saver; one poll as the person comes back.
            if crate::away::sleep(TRIGGER_CHECK) == crate::away::Wake::Returned {
                last_poll = std::time::Instant::now() - POLL;
            }
            if last_poll.elapsed() >= POLL {
                last_poll = std::time::Instant::now();
                self.poll(first);
                first = false;
            }
            self.check_triggers(&mut acted_on, &mut prompted);
        }
    }

    /// Raises the alert for a meeting whose lead window has opened.
    fn check_triggers(
        &self,
        acted_on: &mut std::collections::HashSet<String>,
        prompted: &mut std::collections::HashMap<String, i64>,
    ) {
        let lead_minutes = self.settings.lock().unwrap().lead_minutes();
        let now = chrono::Utc::now().timestamp_millis();
        let meetings = self.upcoming(now);
        let due = trigger::due_prompts(&meetings, acted_on, now, lead_minutes);
        if !due.is_empty() {
            // Persisted so a relaunch during the meeting doesn't prompt (and, with
            // auto-start, record) the same event a second time.
            prompted.extend(due.iter().map(|m| (m.id.clone(), m.end_unix_ms)));
            prompted.retain(|_, end| *end > now);
            let mut settings = self.settings.lock().unwrap();
            settings.set_prompted_meetings(prompted);
            if let Err(e) = settings.save() {
                tracing::warn!(error = %e, "could not save the prompted-meetings list");
            }
        }
        let Some(meeting) = due.into_iter().next_back() else { return };
        if self.pending.get().is_some() {
            return;
        }
        tracing::info!(id = %meeting.id, title = ?meeting.title, "a calendar meeting is about to start");
        self.pending.set_calendar(meeting, now);
        crate::alert::show(&self.app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::connectors::calendar::{ConferenceLink, MeetingProvider, MeetingSource};

    fn meeting(id: &str, attendees: &[&str], link: bool) -> QualifyingMeeting {
        QualifyingMeeting {
            id: id.into(),
            title: "Standup".into(),
            start_unix_ms: 1_000,
            end_unix_ms: 2_000,
            attendees: attendees.iter().map(|a| a.to_string()).collect(),
            conference_link: link.then(|| ConferenceLink { provider: MeetingProvider::GoogleMeet, url: "https://meet.google.com/x".into() }),
            source: MeetingSource::GoogleCalendar,
            app_bundle_id: None,
            ..Default::default()
        }
    }

    fn at(id: &str, title: &str, start: i64, attendees: &[&str]) -> QualifyingMeeting {
        QualifyingMeeting { title: title.into(), start_unix_ms: start, end_unix_ms: start + 1_800_000, ..meeting(id, attendees, true) }
    }

    const DAY: i64 = 24 * 60 * 60 * 1000;

    /// The `local_seq`s of the calendar rows the next push would send, after `since`.
    fn pending(store: &memory::Store, since: i64) -> Vec<i64> {
        store
            .unpushed_item_rows("pc", since)
            .unwrap()
            .into_iter()
            .filter_map(|r| match r {
                memory::SyncableRow::Item { local_seq, .. } => Some(local_seq),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_meeting_shared_by_two_accounts_is_one_row_that_stays_put() {
        let now = 1_800_000_000_000;
        // The same invite on both accounts: the same event id and start, a slightly different copy.
        let work = vec![at("evt-1", "Partner Sync", now, &["me@work", "them@x"])];
        let home = vec![at("evt-1", "partner sync", now, &["me@home", "them@x", "other@x"])];

        // The old way, each account's list on its own: every poll flips the row and re-stamps it.
        let old = memory::Store::open_in_memory().unwrap();
        for list in [&work, &home] {
            store_events(&old, list, "pc").unwrap();
        }
        let seen = *pending(&old, 0).iter().max().unwrap();
        for list in [&work, &home] {
            store_events(&old, list, "pc").unwrap();
        }
        assert!(!pending(&old, seen).is_empty(), "the old way re-stamps the shared row on the next poll");

        // Merged first: one row, the first account's copy, and a second poll changes nothing.
        let store = memory::Store::open_in_memory().unwrap();
        let round = upcoming_events(&[work.clone(), home.clone()], now + DAY);
        assert_eq!(round.len(), 1, "one row for the shared invite");
        assert_eq!(round[0].title, "Partner Sync", "the first account's copy");
        store_events(&store, &round, "pc").unwrap();
        let first = pending(&store, 0);
        assert_eq!(first.len(), 1);
        store_events(&store, &upcoming_events(&[work, home], now + DAY), "pc").unwrap();
        assert!(pending(&store, first[0]).is_empty(), "no second local_seq change");
    }

    #[test]
    fn the_next_14_days_of_meetings_are_stored() {
        let now = 1_800_000_000_000;
        let end = sync_window_end(now);
        assert_eq!(end - now, 14 * DAY);
        let account = vec![
            at("a", "Standup", now, &["me", "you"]),
            at("b", "Early call", now + DAY + 60 * 60 * 1000, &["me", "you"]),
            at("c", "Planning", now + 13 * DAY, &["me", "you"]),
            at("d", "Planning", end - 1, &["me", "you"]),
            at("e", "Planning", end, &["me", "you"]),
            at("f", "Planning", now + 15 * DAY, &["me", "you"]),
            at("g", "Standup", now + 700 * DAY, &["me", "you"]),
        ];
        let round = upcoming_events(&[account], end);
        assert_eq!(round.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"], "day 13 is in; the window's end, day 15 and later are out");
    }

    #[test]
    fn declined_meetings_are_not_stored() {
        let now = 1_800_000_000_000;
        let declined = |m: QualifyingMeeting| QualifyingMeeting { self_response: Some(SelfResponse::Declined), ..m };
        let work = vec![
            at("a", "Standup", now, &["me", "you"]),
            declined(at("b", "Offsite", now + 1, &["me", "you"])),
            QualifyingMeeting { self_response: Some(SelfResponse::Tentative), ..at("c", "Review", now + 2, &["me", "you"]) },
            declined(at("d", "Board sync", now + 3, &["me@work", "you"])),
        ];
        // The same Board sync, accepted on the home account.
        let home = vec![QualifyingMeeting { self_response: Some(SelfResponse::Accepted), ..at("d", "Board sync", now + 3, &["me@home", "you"]) }];
        let round = upcoming_events(&[work, home], sync_window_end(now));
        assert_eq!(round.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["a", "c", "d"], "only the declined Offsite is left out");
        assert_eq!(round[2].self_response, Some(SelfResponse::Accepted), "the accepted copy is the one stored");
    }

    #[test]
    fn a_meeting_qualifies_with_a_link_or_another_person() {
        assert!(qualifies(&meeting("a", &["me@x"], true)), "a conference link is enough");
        assert!(qualifies(&meeting("b", &["me@x", "you@x"], false)), "so is someone else");
        assert!(!qualifies(&meeting("c", &["me@x"], false)), "a solo block with no link is not a meeting");
        assert!(!qualifies(&meeting("d", &[], false)));
    }

    // ---- meetings other devices synced (#792) ----

    /// A store that knows it is "pc", holding `rows` as (device, source, external id, start, title, actors).
    fn synced_store(rows: &[(&str, &str, &str, i64, &str, &[&str])]) -> memory::Store {
        let store = memory::Store::open_in_memory().unwrap();
        let items: Vec<memory::NewCalendarEventItem> = rows
            .iter()
            .map(|(device, source, id, ts, title, actors)| memory::NewCalendarEventItem {
                device_id: device.to_string(),
                source: source.to_string(),
                external_id: id.to_string(),
                ts_unix_ms: *ts,
                title: title.to_string(),
                actors: actors.iter().map(|a| a.to_string()).collect(),
            })
            .collect();
        store.upsert_calendar_event_items(&items).unwrap();
        store.set_own_device_id("pc");
        store
    }

    fn ext(id: &str, start: i64) -> String {
        format!("{id}#{}", start / 1000)
    }

    #[test]
    fn another_devices_meeting_is_added_and_its_local_twin_is_not() {
        let now = 1_800_000_000_000;
        let (only_mac, shared) = (now + DAY / 4, now + DAY / 2);
        let store = synced_store(&[
            ("mac", "apple_calendar", &ext("mac-only", only_mac), only_mac, "Genesys Architecture", &["Ana", "Ben"]),
            // The same meeting this PC reads from Google, under the Mac's own event id.
            ("mac", "apple_calendar", &ext("mac-copy", shared), shared, " partner SYNC ", &["Ana", "Ben"]),
        ]);
        let local = vec![at("evt-1", "Partner Sync", shared, &["me@x", "them@x"])];
        let added = synced_meetings(&store, &local, now);
        assert_eq!(added.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(), ["mac-only"], "the sender's event id, for its prep key");
        assert_eq!(added[0].source, MeetingSource::Calendar);
        let shown = with_synced(local.clone(), added);
        assert_eq!(shown.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["Genesys Architecture", "Partner Sync"], "soonest first");
    }

    #[test]
    fn a_local_meeting_the_lists_leave_out_still_hides_its_synced_twin() {
        // `local_all` is unfiltered: a meeting declined here stays out even when another device sent it.
        let now = 1_800_000_000_000;
        let start = now + DAY / 4;
        let store = synced_store(&[("mac", "google_calendar", &ext("x", start), start, "Board review", &["Ana", "Ben"])]);
        let mut declined = at("evt-9", "Board review", start, &["me@x", "them@x"]);
        declined.self_response = Some(SelfResponse::Declined);
        assert!(synced_meetings(&store, &[declined], now).is_empty());
    }

    #[test]
    fn own_rows_and_finished_meetings_are_left_out() {
        let now = 1_800_000_000_000;
        let soon = now + DAY / 4;
        let store = synced_store(&[
            ("pc", "google_calendar", &ext("mine", soon), soon, "My own row", &["Ana", "Ben"]),
            ("mac", "apple_calendar", &ext("over", now - 31 * 60_000), now - 31 * 60_000, "Over", &["Ana", "Ben"]),
            ("mac", "apple_calendar", &ext("on", now - 10 * 60_000), now - 10 * 60_000, "Still on", &["Ana", "Ben"]),
            ("mac", "apple_calendar", &ext("far", now + 10 * DAY), now + 10 * DAY, "Too far", &["Ana", "Ben"]),
        ]);
        let titles: Vec<String> = synced_meetings(&store, &[], now).into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["Still on"], "a synced meeting runs 30 minutes");
    }

    #[test]
    fn a_one_to_one_or_link_only_meeting_from_a_mac_is_shown() {
        // A Mac sends only meetings that qualified there, lists only the other attendees, and sends no
        // conference link: a one-to-one arrives with one name, a link-only meeting with none.
        let now = 1_800_000_000_000;
        let (one_to_one, link_only) = (now + DAY / 4, now + DAY / 3);
        let store = synced_store(&[
            ("mac", "apple_calendar", &ext("1on1", one_to_one), one_to_one, "Ana and Mike", &["Ana"]),
            ("mac", "apple_calendar", &ext("link", link_only), link_only, "Office hours", &[]),
        ]);
        let titles: Vec<String> = synced_meetings(&store, &[], now).into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["Ana and Mike", "Office hours"]);
    }

    #[test]
    fn another_devices_meetings_are_read_only_48_hours_ahead() {
        // Computers now send 14 days to phones; what this PC shows from them stays the next 48 hours.
        let now = 1_800_000_000_000;
        let (near, far) = (now + DAY, now + 3 * DAY);
        let store = synced_store(&[
            ("mac", "apple_calendar", &ext("near", near), near, "Tomorrow", &["Ana", "Ben"]),
            ("mac", "apple_calendar", &ext("far", far), far, "In three days", &["Ana", "Ben"]),
        ]);
        let titles: Vec<String> = synced_meetings(&store, &[], now).into_iter().map(|m| m.title).collect();
        assert_eq!(titles, ["Tomorrow"]);
    }

    #[test]
    fn a_local_meeting_stays_ahead_of_a_synced_one_at_the_same_start() {
        let local = vec![at("local", "Local", 5_000, &["a", "b"])];
        let synced = vec![at("synced", "Synced", 5_000, &["a", "b"]), at("early", "Early", 1_000, &["a", "b"])];
        let ids: Vec<String> = with_synced(local, synced).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["early", "local", "synced"]);
    }

    #[test]
    fn the_trigger_never_prompts_for_a_synced_meeting() {
        // The trigger reads `upcoming` (this PC's sources); Today and Prep read `shown_meetings`.
        let now = 1_800_000_000_000;
        let start = now + 60_000;
        let store = synced_store(&[("mac", "google_calendar", &ext("mac-only", start), start, "Starts in a minute", &["Ana", "Ben"])]);
        let local_upcoming: Vec<QualifyingMeeting> = Vec::new();
        let shown = with_synced(local_upcoming.clone(), synced_meetings(&store, &[], now));
        assert_eq!(shown.len(), 1, "Today shows it");
        assert_eq!(trigger::due_prompts(&shown, &mut Default::default(), now, 2.0).len(), 1, "it is in the lead window");
        assert!(trigger::due_prompts(&local_upcoming, &mut Default::default(), now, 2.0).is_empty(), "the trigger's list never has it");
        assert!(shown_meetings(None, &store, now).iter().any(|m| m.id == "mac-only"), "no calendar connected here still shows it");
    }
}
