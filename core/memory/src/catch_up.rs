//! The one-time catch-up for rows a device read past (#1443, #1455): where it got to, and the lookups it uses to
//! decide what an old row may still do.

use crate::Store;
use rusqlite::{params, OptionalExtension};

/// Where one peer's catch-up got to: rows up to `bound` are checked, `checked` so far.
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct CatchUpState {
    pub bound: i64,
    pub checked: i64,
    pub done: bool,
}

fn state_key(peer: &str) -> String {
    format!("missed_rows_v1:{peer}")
}

impl Store {
    pub fn catch_up_state(&self, peer: &str) -> rusqlite::Result<Option<CatchUpState>> {
        Ok(self.get_meta(&state_key(peer))?.and_then(|v| serde_json::from_str(&v).ok()))
    }

    pub fn set_catch_up_state(&self, peer: &str, state: &CatchUpState) -> rusqlite::Result<()> {
        let json = serde_json::to_string(state).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
        self.set_meta(&state_key(peer), &json)
    }

    /// The keys of `peer`'s rows this library neither stamped as applied nor holds.
    pub fn unapplied_rows(&self, peer: &str, keys: &[(i64, String)]) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut out = Vec::new();
        for (seq, row_type) in keys {
            if self.resolve_sync_row_map(peer, *seq, row_type)?.is_some() {
                continue;
            }
            if matches!(row_type.as_str(), "items" | "capture_item") && self.holds_item(peer, *seq)? {
                continue;
            }
            out.push((*seq, row_type.clone()));
        }
        Ok(out)
    }

    /// The local meeting `peer`'s `source_id` maps to, if its row is still here; and whether it was ever mapped.
    fn mapped_meeting(&self, peer: &str, source_id: i64) -> rusqlite::Result<(bool, Option<i64>)> {
        let mapped = self.resolve_sync_meeting_map(peer, source_id)?;
        let live = match mapped {
            Some(id) => self.conn.query_row("SELECT id FROM meeting WHERE id = ?1", [id], |r| r.get(0)).optional()?,
            None => None,
        };
        Ok((mapped.is_some(), live))
    }

    fn has_version_record(&self, peer: &str, source_id: i64) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_applied_version WHERE peer_device_id = ?1 AND row_type = 'meeting' AND source_id = ?2)",
            params![peer, source_id],
            |r| r.get(0),
        )
    }

    /// This device had `peer`'s meeting and no longer does.
    pub fn peer_meeting_deleted(&self, peer: &str, source_id: i64) -> rusqlite::Result<bool> {
        let (mapped, live) = self.mapped_meeting(peer, source_id)?;
        Ok(live.is_none() && (mapped || self.has_version_record(peer, source_id)?))
    }

    /// Whether an old row may still write the meeting: it is not here, or the version held is provably older.
    pub fn peer_meeting_may_update(&self, peer: &str, source_id: i64, local_seq: i64) -> rusqlite::Result<bool> {
        if self.mapped_meeting(peer, source_id)?.1.is_none() {
            return Ok(true);
        }
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_applied_version \
             WHERE peer_device_id = ?1 AND row_type = 'meeting' AND source_id = ?2 AND local_seq < ?3)",
            params![peer, source_id, local_seq],
            |r| r.get(0),
        )
    }

    /// Whether the meeting already has this line, in either wire form: a transcript segment (`start_cs`) or an item
    /// (`ts_unix_ms`). Give the one the row carries; the other follows from the meeting's start.
    pub fn has_meeting_line(&self, meeting_id: i64, start_cs: Option<i64>, ts_unix_ms: Option<i64>, text: &str) -> rusqlite::Result<bool> {
        let start: Option<i64> =
            self.conn.query_row("SELECT start_unix_ms FROM meeting WHERE id = ?1", [meeting_id], |r| r.get(0)).optional()?;
        let Some(start) = start else { return Ok(false) };
        let cs = start_cs.or(ts_unix_ms.map(|ts| (ts - start) / 10));
        let ts = ts_unix_ms.or(start_cs.map(|cs| start + cs * 10));
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM transcript_segment WHERE meeting_id = ?1 AND start_cs = ?2 AND text = ?4) \
             OR EXISTS (SELECT 1 FROM items WHERE thread_id = ?1 AND kind = 'transcript' AND ts_unix_ms = ?3 AND body_text = ?4)",
            params![meeting_id, cs, ts, text],
            |r| r.get(0),
        )
    }

    pub fn has_calendar_event(&self, source: &str, external_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM items WHERE kind = 'calendar_event' AND source = ?1 AND external_id = ?2)",
            params![source, external_id],
            |r| r.get(0),
        )
    }

    /// The (capture, meeting) times before which the last retention sweep would delete. Neither when no sweep has run
    /// or a client keeps material for its own period: the next sweep then applies its own rules.
    pub fn retention_cutoffs(&self, now_unix_ms: i64) -> rusqlite::Result<(Option<i64>, Option<i64>)> {
        let Some(policy) =
            self.get_meta(LAST_RETENTION_KEY)?.and_then(|v| serde_json::from_str::<crate::RetentionPolicy>(&v).ok())
        else {
            return Ok((None, None));
        };
        if !self.clients_with_keep_period()?.is_empty() {
            return Ok((None, None));
        }
        let cutoff = |days: Option<u32>| days.map(|d| now_unix_ms - i64::from(d) * 86_400_000);
        Ok((cutoff(policy.capture_item_days), cutoff(policy.meeting_days)))
    }
}

/// The `kv_meta` key `apply_retention_with` records its policy under.
pub(crate) const LAST_RETENTION_KEY: &str = "last_retention_policy";

#[cfg(test)]
mod tests {
    use crate::{MeetingStatus, MeetingTrigger, NewMeeting, NewTranscriptSegment, RetentionPolicy, Store};

    const DAY: i64 = 86_400_000;

    fn meeting(s: &Store, start: i64) -> i64 {
        s.insert_meeting(&NewMeeting {
            device_id: "peer".into(),
            start_unix_ms: start,
            end_unix_ms: None,
            title: "m".into(),
            attendees: vec![],
            trigger: MeetingTrigger::Calendar,
            audio_path: None,
            status: MeetingStatus::Completed,
        })
        .unwrap()
    }

    #[test]
    fn state_round_trips_and_is_absent_at_first() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.catch_up_state("p").unwrap().is_none());
        s.set_catch_up_state("p", &super::CatchUpState { bound: 9, checked: 3, done: false }).unwrap();
        let got = s.catch_up_state("p").unwrap().unwrap();
        assert_eq!((got.bound, got.checked, got.done), (9, 3, false));
    }

    #[test]
    fn stamped_and_held_rows_are_applied() {
        let s = Store::open_in_memory().unwrap();
        s.record_sync_row_map("p", 5, "meeting", 1).unwrap();
        s.conn
            .execute("INSERT INTO items (device_id, local_seq, kind, ts_unix_ms, body_text) VALUES ('p', 6, 'capture', 1, 'x')", [])
            .unwrap();
        let keys: Vec<(i64, String)> =
            [(5, "meeting"), (5, "items"), (6, "items"), (6, "capture_item"), (7, "meeting")].iter().map(|(n, t)| (*n, t.to_string())).collect();
        assert_eq!(s.unapplied_rows("p", &keys).unwrap(), vec![(5, "items".to_string()), (7, "meeting".to_string())]);
    }

    #[test]
    fn a_meeting_this_device_had_and_lost_counts_as_deleted() {
        let s = Store::open_in_memory().unwrap();
        let id = meeting(&s, 1_000);
        s.record_sync_meeting_map("peer", 7, id).unwrap();
        assert!(!s.peer_meeting_deleted("peer", 7).unwrap());
        assert!(!s.peer_meeting_deleted("peer", 8).unwrap(), "never seen");
        // Retention deletes the row; the map survives.
        s.delete_meeting(id).unwrap();
        assert!(s.peer_meeting_deleted("peer", 7).unwrap());
        // Only the version record is left.
        s.record_sync_version("peer", "meeting", 9, None, 50).unwrap();
        assert!(s.peer_meeting_deleted("peer", 9).unwrap());
    }

    #[test]
    fn an_existing_meeting_updates_only_with_proof_the_row_is_newer() {
        let s = Store::open_in_memory().unwrap();
        assert!(s.peer_meeting_may_update("peer", 7, 100).unwrap(), "not here yet");
        let id = meeting(&s, 1_000);
        s.record_sync_meeting_map("peer", 7, id).unwrap();
        assert!(!s.peer_meeting_may_update("peer", 7, 100).unwrap(), "no version record");
        s.record_sync_version("peer", "meeting", 7, None, 50).unwrap();
        assert!(s.peer_meeting_may_update("peer", 7, 51).unwrap());
        assert!(!s.peer_meeting_may_update("peer", 7, 50).unwrap());
    }

    #[test]
    fn a_line_is_found_in_either_form() {
        let s = Store::open_in_memory().unwrap();
        let id = meeting(&s, 1_000);
        s.conn
            .execute("INSERT INTO items (device_id, kind, thread_id, ts_unix_ms, body_text) VALUES ('peer', 'transcript', ?1, 1020, 'pelican')", [id])
            .unwrap();
        s.insert_transcript_segments(&[NewTranscriptSegment { meeting_id: id, start_cs: 5, speaker_label: "Me".into(), text: "heron".into() }])
            .unwrap();
        assert!(s.has_meeting_line(id, Some(2), None, "pelican").unwrap(), "legacy row, held as an item");
        assert!(s.has_meeting_line(id, None, Some(1_050), "heron").unwrap(), "item row, held as a segment");
        assert!(!s.has_meeting_line(id, Some(3), None, "pelican").unwrap());
    }

    #[test]
    fn a_calendar_event_is_found_by_its_source_and_id() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute("INSERT INTO items (device_id, kind, source, external_id, ts_unix_ms, body_text) VALUES ('p', 'calendar_event', 'google', 'e1', 1, '')", [])
            .unwrap();
        assert!(s.has_calendar_event("google", "e1").unwrap());
        assert!(!s.has_calendar_event("google", "e2").unwrap());
    }

    #[test]
    fn cutoffs_come_from_the_last_retention_sweep() {
        let s = Store::open_in_memory().unwrap();
        let now = 1_000 * DAY;
        assert_eq!(s.retention_cutoffs(now).unwrap(), (None, None));
        let policy = RetentionPolicy { capture_item_days: Some(30), meeting_days: None, conversation_days: None };
        s.apply_retention(&policy, now).unwrap();
        assert_eq!(s.retention_cutoffs(now).unwrap(), (Some(now - 30 * DAY), None));
    }
}
