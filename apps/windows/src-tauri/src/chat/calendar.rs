//! The calendar one Ask carries, so core can answer "what meetings do I have tomorrow?" from it
//! (`llm::calendar_ask`). It is what Today shows: this PC's connected Google accounts merged and
//! deduped, plus the events other devices synced (`connectors::calendar::shown_meetings`), read
//! from the service's own state, never fetched for the question.

use api::connectors::calendar::{MeetingSource, QualifyingMeeting};
use chrono::{DateTime, Duration, Local, TimeZone};
use llm::calendar_ask::{CalendarEvent, CalendarSnapshot};

use std::sync::Arc;

use crate::connectors::calendar::{shown_meetings, CalendarService};
use crate::l10n::tr;
use crate::store_actor::StoreHandle;

/// How many local days after today the snapshot reaches: the same 7-day Upcoming week the Mac sends
/// (today and the 7 days after it).
const DAYS_AHEAD: i64 = 8;

/// The end of the covered stretch: local midnight, [`DAYS_AHEAD`] days after the start of `now`'s day.
pub fn covered_until_ms(now: DateTime<Local>) -> i64 {
    let day = now.date_naive() + Duration::days(DAYS_AHEAD);
    day.and_hms_opt(0, 0, 0)
        .and_then(|d| Local.from_local_datetime(&d).earliest())
        .map(|d| d.timestamp_millis())
        .unwrap_or_else(|| now.timestamp_millis() + DAYS_AHEAD * 24 * 3_600_000)
}

/// The calendar one Ask carries, read on the store's thread when the question is asked. `None` (the plain memory
/// Ask) when it cannot be read, or when an account is connected but has not synced yet: its empty list would
/// read as a free week.
pub fn for_ask(store: &StoreHandle, calendar: Option<Arc<CalendarService>>) -> Option<CalendarSnapshot> {
    store
        .call_blocking(move |s| {
            let connected = api::connectors::accounts::list(s, "calendar").map(|a| !a.emails.is_empty()).unwrap_or(false);
            if connected && calendar.as_ref().is_some_and(|c| c.status().last_synced_unix_ms.is_none()) {
                return None;
            }
            Some(snapshot(calendar.as_deref(), s, connected, Local::now()))
        })
        .ok()
        .flatten()
}

/// The calendar for one Ask, from what Today holds. `calendar_connected` is whether a calendar account is
/// connected on this PC; events other devices synced count as a calendar too.
pub fn snapshot(calendar: Option<&CalendarService>, s: &memory::Store, calendar_connected: bool, now: DateTime<Local>) -> CalendarSnapshot {
    let now_ms = now.timestamp_millis();
    from_meetings(&shown_meetings(calendar, s, now_ms), calendar_connected, now_ms, covered_until_ms(now))
}

/// `meetings` as one Ask's calendar, covering `[now_ms, until_ms)`: Today's list holds meetings not yet
/// over, so nothing earlier is known. Events that repeat an id and start are listed once.
pub fn from_meetings(meetings: &[QualifyingMeeting], calendar_connected: bool, now_ms: i64, until_ms: i64) -> CalendarSnapshot {
    let mut seen = std::collections::HashSet::new();
    let events: Vec<CalendarEvent> = meetings
        .iter()
        .filter(|m| m.start_unix_ms < until_ms && seen.insert((m.id.clone(), m.start_unix_ms)))
        .map(|m| CalendarEvent {
            id: m.id.clone(),
            title: m.title.clone(),
            start_unix_ms: m.start_unix_ms,
            end_unix_ms: m.end_unix_ms,
            all_day: false,
            attendees: m.attendees.clone(),
            location: String::new(),
            link: m.conference_link.as_ref().map(|l| l.url.clone()).unwrap_or_default(),
            // The connector reads Google Calendar; core withholds these from a provider that may not receive them.
            source: if m.source == MeetingSource::GoogleCalendar { "google" } else { "other" }.to_string(),
        })
        .collect();
    CalendarSnapshot {
        connected: calendar_connected || !events.is_empty(),
        from_unix_ms: now_ms,
        until_unix_ms: until_ms,
        events,
        connect_hint: tr("Connect a calendar in Settings, under Connectors.", &[]),
        // The Google connector keeps only meetings (a link or other people; no all-day or solo events), so an
        // empty day is "no meetings", never a free one.
        meetings_only: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::connectors::calendar::ConferenceLink;

    fn meeting(id: &str, title: &str, start: i64, source: MeetingSource) -> QualifyingMeeting {
        QualifyingMeeting {
            id: id.into(),
            title: title.into(),
            start_unix_ms: start,
            end_unix_ms: start + 30 * 60_000,
            attendees: vec!["Ann Lee".into()],
            source,
            ..Default::default()
        }
    }

    #[test]
    fn the_snapshot_carries_each_event_once_with_its_source_and_stops_at_the_end_of_the_week() {
        let now = 1_000_000;
        let until = now + 8 * 24 * 3_600_000;
        let mut zoom = meeting("a", "Standup", now + 3_600_000, MeetingSource::GoogleCalendar);
        zoom.conference_link = Some(ConferenceLink { provider: api::connectors::calendar::MeetingProvider::Zoom, url: "https://zoom.us/j/1".into() });
        let twin = meeting("a", "Standup", now + 3_600_000, MeetingSource::GoogleCalendar);
        let synced = meeting("s", "From the phone", now + 7_200_000, MeetingSource::Calendar);
        let far = meeting("f", "Years away", until + 1, MeetingSource::GoogleCalendar);
        let snap = from_meetings(&[zoom, twin, synced, far], true, now, until);
        let titles: Vec<_> = snap.events.iter().map(|e| e.title.as_str()).collect();
        assert_eq!(titles, ["Standup", "From the phone"]);
        assert!(snap.events[0].is_google() && !snap.events[1].is_google());
        assert_eq!(snap.events[0].link, "https://zoom.us/j/1");
        assert_eq!(snap.events[0].attendees, ["Ann Lee"]);
        assert_eq!((snap.from_unix_ms, snap.until_unix_ms), (now, until));
        assert!(snap.connected && !snap.connect_hint.is_empty());
    }

    #[test]
    fn no_account_and_no_events_is_not_connected() {
        let snap = from_meetings(&[], false, 0, 10);
        assert!(!snap.connected);
        // Events synced from another device still make a calendar to answer from.
        let synced = from_meetings(&[meeting("s", "From the phone", 5, MeetingSource::Calendar)], false, 0, 10);
        assert!(synced.connected);
        // A connected account with a free week is connected, with nothing on it.
        assert!(from_meetings(&[], true, 0, 10).connected);
    }

    #[test]
    fn the_week_ends_at_a_local_midnight_eight_days_on() {
        let now = Local.with_ymd_and_hms(2026, 11, 28, 15, 30, 0).unwrap();
        let end = Local.timestamp_millis_opt(covered_until_ms(now)).unwrap();
        assert_eq!(end.format("%Y-%m-%d %H:%M").to_string(), "2026-12-06 00:00");
    }

    /// What goes to core is what core reads: the snapshot's JSON is the routing JSON's `calendar` object.
    #[test]
    fn core_answers_from_the_events_passed_in() {
        let now = Local::now();
        let tomorrow = (now.date_naive() + Duration::days(1)).and_hms_opt(9, 0, 0).and_then(|d| Local.from_local_datetime(&d).earliest()).unwrap();
        let snap = from_meetings(
            &[meeting("a", "Zebra planning sync", tomorrow.timestamp_millis(), MeetingSource::Calendar)],
            true,
            now.timestamp_millis(),
            covered_until_ms(now),
        );
        let routing = api::RoutingConfig { calendar: Some(snap), preferred_provider: "ollama".into(), ..api::RoutingConfig::default() };
        let store = memory::Store::open_in_memory().unwrap();
        let prepared = api::ask::prepare_ask(&store, "what meetings do I have tomorrow?", 5, &[], &routing).unwrap();
        api::ask::discard_ask(&prepared.prepare_id);
        assert!(prepared.prompt.contains("Zebra planning sync") && prepared.prompt.contains("YOUR CALENDAR"), "{}", prepared.prompt);
    }
}
