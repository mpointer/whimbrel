//! Away Mode across devices (#1283), the Windows half. Away Mode itself is Mac-only; this PC only tells
//! the Away Mac that the person is in a meeting, so it stands aside. The JSON and the matching rules are
//! the Mac's (`AwayPresence.swift`). (Not [`crate::away`], which is "this PC is locked or asleep".)

use std::collections::BTreeMap;

use api::connectors::calendar::{MeetingProvider, QualifyingMeeting};
use api::sync_ops::coordinators::PulledField;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager};

use crate::settings::SettingsFile;
use crate::state::AppState;

/// The device Away Mode runs on. Only a Mac writes it.
pub const DEVICE_KEY: &str = "away.deviceId";
const SET_BY_KEY: &str = "away.deviceId.setBy";
/// One key per writing device, so no device overwrites another's list.
pub const ATTENDING_PREFIX: &str = "away.attending.";
pub const SKIP_PREFIX: &str = "away.skip.";

const MATCH_TOLERANCE_MS: i64 = 60_000;
const EXPIRY_MS: i64 = 12 * 3_600_000;
/// A meeting counts from this long before its start.
const LEAD_IN_MS: i64 = 10 * 60_000;
/// A synced calendar event has no end time, so it counts for this long.
const SYNCED_LENGTH_MS: i64 = 2 * 3_600_000;

/// "You're in this meeting." The fields are in key order, so the JSON matches the Mac's sorted output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AwayMark {
    pub at_ms: i64,
    pub start_ms: i64,
    pub title: String,
}

/// An unreadable value is an empty list.
fn marks(json: &str) -> Vec<AwayMark> {
    serde_json::from_str(json).unwrap_or_default()
}

pub fn owns_away_key(key: &str) -> bool {
    key == DEVICE_KEY || key == SET_BY_KEY || key.starts_with(ATTENDING_PREFIX) || key.starts_with(SKIP_PREFIX)
}

fn own_keys(own_id: &str) -> [String; 2] {
    [format!("{ATTENDING_PREFIX}{own_id}"), format!("{SKIP_PREFIX}{own_id}")]
}

/// Writes a pulled `away.*` value. The chosen device and this PC's own lists are stored; another device's
/// lists are accepted and not kept, because only the Away Mac reads them. Does not stamp.
pub fn apply_away(file: &mut SettingsFile, field: &PulledField, own_id: &str) -> bool {
    if field.is_deleted {
        return false;
    }
    let key = field.field_key.as_str();
    if key == DEVICE_KEY || key == SET_BY_KEY || (!own_id.is_empty() && own_keys(own_id).iter().any(|k| k == key)) {
        file.set(key, Some(field.value.as_str()));
    }
    true
}

/// What this PC pushes: its own two lists, never the chosen device and never another device's.
pub fn away_values(file: &SettingsFile, own_id: &str) -> BTreeMap<String, String> {
    if own_id.is_empty() {
        return BTreeMap::new();
    }
    own_keys(own_id).into_iter().filter_map(|k| file.get::<String>(&k).map(|v| (k, v))).collect()
}

/// Adds a mark to this PC's list, replacing the one for the same meeting and dropping expired ones.
pub fn add_mark(file: &mut SettingsFile, own_id: &str, title: &str, start_ms: i64, now_ms: i64) {
    let key = format!("{ATTENDING_PREFIX}{own_id}");
    let mut list = marks(&file.get::<String>(&key).unwrap_or_default());
    list.retain(|m| m.at_ms >= now_ms - EXPIRY_MS && !(m.title == title && (m.start_ms - start_ms).abs() <= MATCH_TOLERANCE_MS));
    list.push(AwayMark { at_ms: now_ms, start_ms, title: title.to_string() });
    let Ok(json) = serde_json::to_string(&list) else { return };
    file.set(&key, Some(json.as_str()));
    file.set_stamp(&key, now_ms);
}

/// Whether `now_ms` is inside a meeting's marker window.
fn in_window(now_ms: i64, start_ms: i64, end_ms: i64) -> bool {
    start_ms - LEAD_IN_MS <= now_ms && now_ms <= end_ms
}

/// The calendar meeting a detected Zoom call belongs to: this PC's meetings with a Zoom link first, then
/// other devices' synced ones (no link to test); within either, the one that started most recently.
pub fn meeting_for_zoom_call(now_ms: i64, local: &[QualifyingMeeting], synced: &[QualifyingMeeting]) -> Option<QualifyingMeeting> {
    local
        .iter()
        .filter(|m| m.conference_link.as_ref().is_some_and(|l| l.provider == MeetingProvider::Zoom) && in_window(now_ms, m.start_unix_ms, m.end_unix_ms))
        .max_by_key(|m| m.start_unix_ms)
        .or_else(|| synced.iter().filter(|m| in_window(now_ms, m.start_unix_ms, m.start_unix_ms + SYNCED_LENGTH_MS)).max_by_key(|m| m.start_unix_ms))
        .cloned()
}

/// Polls between tries to find the call's meeting (30 s at the detector's 5 s).
const RETRY_POLLS: u32 = 6;

/// Debounces the detector's Zoom sightings: a call is one seen on two polls in a row. Until a meeting is
/// marked it is asked about again (someone who joins early is in no meeting yet); after that, once per call.
#[derive(Debug, Default)]
pub struct ZoomCall {
    root_pid: u32,
    polls: u32,
    marked: bool,
}

impl ZoomCall {
    /// This poll's Zoom call (`None`: no live one). True when it is time to look for its meeting.
    pub fn observe(&mut self, root_pid: Option<u32>) -> bool {
        let Some(pid) = root_pid else {
            *self = Self::default();
            return false;
        };
        if self.polls == 0 || self.root_pid != pid {
            *self = Self { root_pid: pid, polls: 1, marked: false };
            return false;
        }
        self.polls = self.polls.saturating_add(1);
        !self.marked && (self.polls - 2) % RETRY_POLLS == 0
    }

    pub fn marked(&mut self) {
        self.marked = true;
    }
}

/// This PC's device id, unless it is the Away device (which Windows never is) or sync has no identity.
fn writer_id(state: &AppState) -> Option<String> {
    let own = state.identity.as_ref()?.device_id.clone();
    let away: String = state.settings.lock().unwrap().get(DEVICE_KEY).unwrap_or_default();
    (!own.is_empty() && away != own).then_some(own)
}

/// Writes the mark and asks sync to send it. The title is never logged.
fn mark(state: &AppState, title: &str, start_ms: i64, now_ms: i64) -> bool {
    let Some(own) = writer_id(state) else { return false };
    {
        let mut file = state.settings.lock().unwrap();
        add_mark(&mut file, &own, title, start_ms, now_ms);
        if let Err(e) = file.save() {
            tracing::warn!(error = %e, "away-mode: could not save the attending mark");
            return false;
        }
    }
    tracing::info!("away-mode: marked a meeting as attended on this PC");
    crate::syncing::content::nudge_push();
    true
}

/// The detector saw a Zoom call: mark the calendar meeting it belongs to. False when there is none yet.
pub fn note_zoom_call(app: &AppHandle) -> bool {
    let Some(state) = app.try_state::<AppState>() else { return false };
    let now = chrono::Utc::now().timestamp_millis();
    let local = state.calendar.as_ref().map(|c| c.upcoming(now)).unwrap_or_default();
    let synced = state
        .store()
        .ok()
        .and_then(|store| store.call_blocking(move |s| synced_around(s, now)).ok())
        .unwrap_or_default();
    match meeting_for_zoom_call(now, &local, &synced) {
        Some(m) => mark(&state, &m.title, m.start_unix_ms, now),
        None => false,
    }
}

/// Other devices' calendar events that could be on now. Read directly: the schedule's synced list
/// (`connectors::calendar::synced_meetings`) drops an event 30 minutes after it starts.
fn synced_around(s: &memory::Store, now_ms: i64) -> Vec<QualifyingMeeting> {
    let own = s.own_device_id().unwrap_or_default();
    match s.synced_calendar_events(&own, now_ms - SYNCED_LENGTH_MS, now_ms + LEAD_IN_MS + 1) {
        Ok(rows) => rows.into_iter().map(|r| QualifyingMeeting { title: r.title, start_unix_ms: r.start_unix_ms, ..Default::default() }).collect(),
        Err(e) => {
            tracing::warn!(error = %e, "away-mode: could not read synced calendar events");
            Vec::new()
        }
    }
}

/// A recording of a calendar meeting started: mark it if the meeting is on now. `end_ms` is `None` when
/// the caller doesn't know it. A detected or hand-started recording never comes here.
pub fn note_recording(state: &AppState, title: &str, start_ms: i64, end_ms: Option<i64>) {
    let now = chrono::Utc::now().timestamp_millis();
    if in_window(now, start_ms, end_ms.unwrap_or(start_ms + SYNCED_LENGTH_MS)) {
        mark(state, title, start_ms, now);
    }
}

/// The name of the device Away Mode runs on, for Settings. `None` when none is chosen or it isn't a
/// known device; a device key is never shown.
#[tauri::command]
pub fn away_device_label(state: tauri::State<'_, AppState>) -> Option<String> {
    let away: String = state.settings.lock().unwrap().get(DEVICE_KEY)?;
    if state.identity.as_ref().is_some_and(|i| i.device_id == away) {
        return None;
    }
    state.device_names.read().unwrap().get(&away).cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use api::connectors::calendar::ConferenceLink;

    const MIN: i64 = 60_000;
    const T: i64 = 1_000 * 3_600_000;

    fn meeting(title: &str, start: i64, end: i64, provider: Option<MeetingProvider>) -> QualifyingMeeting {
        QualifyingMeeting {
            title: title.into(),
            start_unix_ms: start,
            end_unix_ms: end,
            conference_link: provider.map(|provider| ConferenceLink { provider, url: String::new() }),
            ..Default::default()
        }
    }

    fn zoom(title: &str, start: i64) -> QualifyingMeeting {
        meeting(title, start, start + 30 * MIN, Some(MeetingProvider::Zoom))
    }

    /// Empty settings. Nothing here saves, so the path is never written.
    fn file() -> SettingsFile {
        SettingsFile::load(&std::env::temp_dir().join("whimbrel-away-presence-tests-never-written.json"))
    }

    fn pulled(key: &str, value: &str) -> PulledField {
        PulledField { field_key: key.into(), value: value.into(), updated_at_unix_ms: 5, is_deleted: false }
    }

    fn picked(now: i64, local: &[QualifyingMeeting], synced: &[QualifyingMeeting]) -> Option<String> {
        meeting_for_zoom_call(now, local, synced).map(|m| m.title)
    }

    #[test]
    fn zoom_meeting_in_progress_is_picked() {
        let local = [zoom("Sync", T)];
        assert_eq!(picked(T - 10 * MIN, &local, &[]).as_deref(), Some("Sync"));
        assert_eq!(picked(T - 11 * MIN, &local, &[]), None);
        assert_eq!(picked(T + 30 * MIN, &local, &[]).as_deref(), Some("Sync"));
        assert_eq!(picked(T + 31 * MIN, &local, &[]), None);
        let teams = [meeting("Teams", T, T + 30 * MIN, Some(MeetingProvider::Teams)), meeting("Room", T, T + 30 * MIN, None)];
        assert_eq!(picked(T, &teams, &[]), None);
    }

    #[test]
    fn overlap_picks_newest_start() {
        assert_eq!(picked(T + 20 * MIN, &[zoom("Later", T + 15 * MIN), zoom("First", T)], &[]).as_deref(), Some("Later"));
    }

    #[test]
    fn local_beats_synced() {
        let synced = [meeting("Elsewhere", T + 5 * MIN, 0, None)];
        assert_eq!(picked(T + 10 * MIN, &[zoom("Mine", T)], &synced).as_deref(), Some("Mine"));
        assert_eq!(picked(T + 10 * MIN, &[], &synced).as_deref(), Some("Elsewhere"));
        assert_eq!(picked(T + 125 * MIN, &[], &synced).as_deref(), Some("Elsewhere"), "two hours from its start");
        assert_eq!(picked(T + 126 * MIN, &[], &synced), None);
    }

    #[test]
    fn marks_json_matches_the_mac() {
        let mac = r#"[{"atMs":3,"startMs":2,"title":"T"}]"#;
        assert_eq!(marks(mac), [AwayMark { at_ms: 3, start_ms: 2, title: "T".into() }]);
        assert_eq!(serde_json::to_string(&marks(mac)).unwrap(), mac);
        assert!(marks("nope").is_empty());
    }

    #[test]
    fn add_mark_replaces_same_meeting_and_prunes() {
        let mut f = file();
        add_mark(&mut f, "pc", "Old", T - 13 * 60 * MIN, T - 13 * 60 * MIN);
        add_mark(&mut f, "pc", "Sync", T, T);
        add_mark(&mut f, "pc", "Sync", T + MIN, T + MIN);
        let list = marks(&f.get::<String>("away.attending.pc").unwrap());
        assert_eq!(list, [AwayMark { at_ms: T + MIN, start_ms: T + MIN, title: "Sync".into() }]);
        assert_eq!(f.stamp_of("away.attending.pc"), T + MIN);
    }

    #[test]
    fn away_values_carry_only_own_keys() {
        let mut f = file();
        for key in [DEVICE_KEY, SET_BY_KEY, "away.attending.pc", "away.skip.pc", "away.attending.mac"] {
            assert!(apply_away(&mut f, &pulled(key, "[]"), "pc"), "{key}");
        }
        assert_eq!(away_values(&f, "pc").into_keys().collect::<Vec<_>>(), ["away.attending.pc", "away.skip.pc"]);
        assert!(away_values(&f, "").is_empty());
    }

    #[test]
    fn other_devices_away_keys_are_accepted_not_stored() {
        let mut f = file();
        assert!(apply_away(&mut f, &pulled("away.skip.mac", "[]"), "pc"));
        assert_eq!(f.get::<String>("away.skip.mac"), None);
        assert!(apply_away(&mut f, &pulled(DEVICE_KEY, "mac"), "pc"));
        assert_eq!(f.get::<String>(DEVICE_KEY).as_deref(), Some("mac"));
        assert!(!apply_away(&mut f, &PulledField { is_deleted: true, ..pulled(DEVICE_KEY, "") }, "pc"));
        assert!(!owns_away_key("away.other"));
    }

    #[test]
    fn zoom_seen_twice_fires_once_per_call() {
        let mut call = ZoomCall::default();
        assert!(!call.observe(Some(1)), "one sighting is not a call");
        assert!(call.observe(Some(1)));
        // No meeting found yet: asked again 30 s later, not every poll.
        assert!((0..5).all(|_| !call.observe(Some(1))));
        assert!(call.observe(Some(1)));
        call.marked();
        assert!((0..30).all(|_| !call.observe(Some(1))), "once marked, once per call");
        assert!(!call.observe(None));
        assert!(!call.observe(Some(1)));
        assert!(call.observe(Some(1)), "a new call");
    }
}
