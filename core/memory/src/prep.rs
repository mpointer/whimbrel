//! Meeting Prep: matching an attendee to people in memory, the bounded redacted context a
//! brief is built from, and the stored briefs. See
//! docs/superpowers/specs/2026-10-06-meeting-prep-design.md.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use crate::redact::redact_secrets;
use crate::{MeetingStatus, Store};

pub const MEETINGS_PER_ATTENDEE: usize = 3;
pub const EMAILS_PER_ATTENDEE: usize = 5;
pub const EXCERPT_CHARS: usize = 300;
pub const MEETING_TEXT_CHARS: usize = 800;

/// Lowercased match keys for one person string: the display name and the address, from
/// `Name <addr>`, `mailto:addr`, a bare address or a bare name.
pub fn person_keys(raw: &str) -> Vec<String> {
    let trimmed = raw.trim();
    let trimmed = if trimmed.to_lowercase().starts_with("mailto:") {
        &trimmed[7..]
    } else {
        trimmed
    };
    let (name, addr) = match (trimmed.rfind('<'), trimmed.rfind('>')) {
        (Some(l), Some(r)) if l < r => (
            trimmed[..l].trim().trim_matches('"').trim(),
            trimmed[l + 1..r].trim(),
        ),
        _ if trimmed.contains('@') => ("", trimmed),
        _ => (trimmed, ""),
    };
    [name, addr]
        .iter()
        .map(|s| s.to_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// Whether two person strings name the same person (they share a name or an address).
pub fn same_person(a: &str, b: &str) -> bool {
    let keys_a = person_keys(a);
    person_keys(b).iter().any(|key| keys_a.contains(key))
}

/// Redacts first and cuts afterwards, so a secret that straddles the cut cannot leak.
pub fn redact_cut(text: &str, max_chars: usize) -> String {
    redact_secrets(text).chars().take(max_chars).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrepSourceKind {
    Meeting,
    Email,
}

/// One piece of evidence a brief may cite. `text` is already redacted and bounded.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrepSource {
    /// `M1`, `M2`, ... for meetings; `E1`, `E2`, ... for email threads.
    pub id: String,
    pub kind: PrepSourceKind,
    pub title: String,
    pub ts_unix_ms: i64,
    /// The attendee this source was found for.
    pub attendee: String,
    pub text: String,
    /// The earlier meeting's id, for a chip that opens it.
    pub meeting_id: Option<i64>,
    /// The thread's internal id, for a chip that opens it.
    pub thread_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LastInteraction {
    pub attendee: String,
    pub ts_unix_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct PrepContext {
    pub sources: Vec<PrepSource>,
    pub last_interaction: Vec<LastInteraction>,
}

/// The earlier recording a coming meeting links to as "Last time".
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct LastRecording {
    pub meeting_id: i64,
    pub start_unix_ms: i64,
}

/// The `meeting_prep` key for one occurrence of a calendar event: a recurring meeting's
/// occurrences share their calendar id, so the start is part of the key. Rows written before
/// this were keyed by the bare event id; [`Store::get_meeting_prep`] still finds them.
pub fn prep_key(event_id: &str, start_unix_ms: i64) -> String {
    format!("{event_id}@{start_unix_ms}")
}

/// A stored brief, keyed by [`prep_key`] (upcoming meetings are not `meeting` rows). `event_id`
/// holds that key; older rows hold the bare calendar event id.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeetingPrepRow {
    pub event_id: String,
    pub title: String,
    pub start_unix_ms: i64,
    pub generated_at_unix_ms: i64,
    /// The serialized `llm::meeting_prep::Brief`.
    pub brief_json: String,
    pub provider: String,
    pub model: String,
}

pub(crate) fn ensure_meeting_prep_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meeting_prep (
            event_id TEXT PRIMARY KEY,
            title TEXT NOT NULL,
            start_unix_ms INTEGER NOT NULL,
            generated_at_unix_ms INTEGER NOT NULL,
            brief_json TEXT NOT NULL,
            provider TEXT NOT NULL,
            model TEXT NOT NULL
        );",
    )
}

fn upsert_meeting_prep(conn: &Connection, row: &MeetingPrepRow) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO meeting_prep (event_id, title, start_unix_ms, generated_at_unix_ms, brief_json, provider, model) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(event_id) DO UPDATE SET title = excluded.title, start_unix_ms = excluded.start_unix_ms, \
            generated_at_unix_ms = excluded.generated_at_unix_ms, brief_json = excluded.brief_json, \
            provider = excluded.provider, model = excluded.model",
        params![row.event_id, row.title, row.start_unix_ms, row.generated_at_unix_ms, row.brief_json, row.provider, row.model],
    )?;
    Ok(())
}

impl Store {
    pub fn save_meeting_prep(&self, row: &MeetingPrepRow) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        upsert_meeting_prep(&tx, row)?;
        self.enqueue_meeting_prep_outbox(&tx, row)?;
        tx.commit()
    }

    /// Applies a brief pulled from another device: only when newer than what is stored, bounded
    /// like a synced routine run, and never enqueued. Returns whether it was applied.
    pub fn apply_synced_meeting_prep(&self, row: &MeetingPrepRow) -> rusqlite::Result<bool> {
        if row.brief_json.len() > crate::SYNCED_RUN_MAX_JSON_BYTES || row.event_id.is_empty() {
            return Ok(false);
        }
        let row = MeetingPrepRow {
            generated_at_unix_ms: row
                .generated_at_unix_ms
                .min(crate::now_unix_ms() + crate::SYNCED_RUN_MAX_FUTURE_MS),
            title: row.title.chars().take(200).collect(),
            brief_json: self.keep_only_local_meeting_ids(&row.brief_json),
            ..row.clone()
        };
        // The exact key only: the lookup fallbacks would let a peer's row stand in for another occurrence.
        if let Some(existing) = self.meeting_prep_where("event_id = ?1", params![row.event_id])? {
            if existing.generated_at_unix_ms >= row.generated_at_unix_ms {
                return Ok(false);
            }
        }
        upsert_meeting_prep(&self.conn, &row)?;
        Ok(true)
    }

    /// A source's `meeting_id` is the row id on the device that made the brief, and meeting ids are
    /// not shared between devices, so on a brief copied from a peer it can name an unrelated meeting
    /// here. Keep it only when the local meeting at that id has the source's start and title (case and
    /// padding ignored); otherwise clear it so the chip is a plain label. Unparseable JSON is returned as is.
    fn keep_only_local_meeting_ids(&self, brief_json: &str) -> String {
        let Ok(mut v) = serde_json::from_str::<serde_json::Value>(brief_json) else {
            return brief_json.to_string();
        };
        let Some(sources) = v.get_mut("sources").and_then(|s| s.as_array_mut()) else {
            return brief_json.to_string();
        };
        for src in sources {
            let Some(id) = src.get("meeting_id").and_then(|m| m.as_i64()) else {
                continue;
            };
            let title = src
                .get("title")
                .and_then(|t| t.as_str())
                .unwrap_or("")
                .trim()
                .to_lowercase();
            let start = src.get("ts_unix_ms").and_then(|t| t.as_i64());
            let same = matches!(self.get_meeting(id), Ok(Some(m)) if Some(m.start_unix_ms) == start && m.title.trim().to_lowercase() == title);
            if !same {
                src["meeting_id"] = serde_json::Value::Null;
            }
        }
        v.to_string()
    }

    /// Calendar ids differ between devices (EventKit's are local; Google's are not), so a brief a
    /// peer wrote for the same meeting (same start, same title ignoring case and padding) is copied
    /// under this device's own id, where Today and the prepared check look. Never enqueued. Returns
    /// whether a copy was made.
    pub fn alias_synced_meeting_prep(
        &self,
        event_id: &str,
        start_unix_ms: i64,
        title: &str,
    ) -> rusqlite::Result<bool> {
        if self.get_meeting_prep(event_id)?.is_some() {
            return Ok(false);
        }
        let key = title.trim().to_lowercase();
        let mut stmt = self.conn.prepare(
            "SELECT event_id, title, start_unix_ms, generated_at_unix_ms, brief_json, provider, model \
             FROM meeting_prep WHERE start_unix_ms = ?1 ORDER BY generated_at_unix_ms DESC",
        )?;
        let rows = stmt.query_map(params![start_unix_ms], |r| {
            Ok(MeetingPrepRow {
                event_id: r.get(0)?,
                title: r.get(1)?,
                start_unix_ms: r.get(2)?,
                generated_at_unix_ms: r.get(3)?,
                brief_json: r.get(4)?,
                provider: r.get(5)?,
                model: r.get(6)?,
            })
        })?;
        for row in rows {
            let row = row?;
            if row.title.trim().to_lowercase() == key {
                let brief_json = self.keep_only_local_meeting_ids(&row.brief_json);
                upsert_meeting_prep(
                    &self.conn,
                    &MeetingPrepRow {
                        event_id: event_id.to_string(),
                        brief_json,
                        ..row
                    },
                )?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The brief stored under `key` (normally a [`prep_key`]). A miss on a `prep_key` falls back
    /// to an older row under the bare event id with the same start; a miss on a bare event id
    /// falls back to the newest occurrence of that event.
    pub fn get_meeting_prep(&self, key: &str) -> rusqlite::Result<Option<MeetingPrepRow>> {
        if let Some(row) = self.meeting_prep_where("event_id = ?1", params![key])? {
            return Ok(Some(row));
        }
        // A synced event's `external_id`, `"{id}#{start secs}"`, alone or before `"@{start ms}"`
        // (what phones ask by): that occurrence of `{id}`.
        let external = key.rsplit_once('@').filter(|(_, ms)| ms.parse::<i64>().is_ok()).map_or(key, |(k, _)| k);
        if let Some((id, secs)) = external.rsplit_once('#').and_then(|(id, secs)| Some((id, secs.parse::<i64>().ok()?))) {
            let found = self.meeting_prep_where(
                "(event_id = ?1 OR substr(event_id, 1, length(?1) + 1) = ?1 || '@') AND start_unix_ms / 1000 = ?2",
                params![id, secs],
            )?;
            if found.is_some() {
                return Ok(found);
            }
        }
        match key.rsplit_once('@').and_then(|(id, start)| Some((id, start.parse::<i64>().ok()?))) {
            Some((id, start)) => self.meeting_prep_where("event_id = ?1 AND start_unix_ms = ?2", params![id, start]),
            None => self.meeting_prep_where(
                "substr(event_id, 1, length(?1) + 1) = ?1 || '@' ORDER BY start_unix_ms DESC LIMIT 1",
                params![key],
            ),
        }
    }

    fn meeting_prep_where(
        &self,
        condition: &str,
        args: impl rusqlite::Params,
    ) -> rusqlite::Result<Option<MeetingPrepRow>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT event_id, title, start_unix_ms, generated_at_unix_ms, brief_json, provider, model FROM meeting_prep WHERE {condition}"
                ),
                args,
                |r| {
                    Ok(MeetingPrepRow {
                        event_id: r.get(0)?,
                        title: r.get(1)?,
                        start_unix_ms: r.get(2)?,
                        generated_at_unix_ms: r.get(3)?,
                        brief_json: r.get(4)?,
                        provider: r.get(5)?,
                        model: r.get(6)?,
                    })
                },
            )
            .optional()
    }

    /// Every occurrence that already has a brief, as [`prep_key`]s, so an occurrence is prepared
    /// once. A row stored under a bare event id counts for the occurrence at its start.
    pub fn prepared_event_ids(&self) -> rusqlite::Result<HashSet<String>> {
        let mut stmt = self
            .conn
            .prepare("SELECT event_id, start_unix_ms FROM meeting_prep")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
        let mut keys = HashSet::new();
        for row in rows {
            let (id, start) = row?;
            keys.insert(prep_key(&id, start));
            keys.insert(id);
        }
        Ok(keys)
    }

    /// The brief prepared for a recorded meeting. A meeting started from a calendar event keeps
    /// the event's start and has `continue_key` `cal:<event id>`, which names the brief exactly;
    /// otherwise (or when that finds none) a brief with the same title, ignoring case and padding,
    /// whose meeting was due to start between an hour before and 15 minutes after this one did,
    /// preferring the latest one that had started by then (the meeting already under way).
    pub fn meeting_prep_for_meeting(
        &self,
        meeting_id: i64,
    ) -> rusqlite::Result<Option<MeetingPrepRow>> {
        let Some((start, title, continue_key)) = self
            .conn
            .query_row(
                "SELECT start_unix_ms, title, continue_key FROM meeting WHERE id = ?1",
                params![meeting_id],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, Option<String>>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        if let Some(event_id) = continue_key.as_deref().and_then(|k| k.strip_prefix("cal:")) {
            if let Some(row) = self.get_meeting_prep(&prep_key(event_id, start))? {
                return Ok(Some(row));
            }
        }
        // ponytail: lower() folds ASCII only; titles differing in non-ASCII case will not match.
        self.meeting_prep_where(
            "start_unix_ms BETWEEN ?1 - 3600000 AND ?1 + 900000 AND lower(trim(title)) = lower(trim(?2)) \
             ORDER BY start_unix_ms > ?1, CASE WHEN start_unix_ms > ?1 THEN start_unix_ms ELSE -start_unix_ms END LIMIT 1",
            params![start, title],
        )
    }

    /// The newest completed recording that started before `before_ms` with the same title (trimmed,
    /// ignoring case). When it and `attendees` both name people, they must share one
    /// ([`person_keys`]: a name or an address). Searches every meeting; a blank title finds none.
    pub fn last_recording_like(
        &self,
        title: &str,
        before_ms: i64,
        attendees: &[String],
    ) -> rusqlite::Result<Option<LastRecording>> {
        // Compared here, not in SQL: SQLite's lower() and trim() know only ASCII and spaces.
        let title = title.trim().to_lowercase();
        if title.is_empty() {
            return Ok(None);
        }
        let wanted: HashSet<String> = attendees.iter().flat_map(|a| person_keys(a)).collect();
        // Cancelled rows sync too (a declined prompt): only a completed one is a recording.
        let mut stmt = self.conn.prepare(
            "SELECT id, start_unix_ms, title, attendees, attendee_details FROM meeting \
             WHERE status = 'completed' AND start_unix_ms < ?1 ORDER BY start_unix_ms DESC, id DESC",
        )?;
        let mut rows = stmt.query(params![before_ms])?;
        while let Some(row) = rows.next()? {
            if row.get::<_, String>(2)?.trim().to_lowercase() != title {
                continue;
            }
            let names: Vec<String> =
                serde_json::from_str(&row.get::<_, String>(3)?).unwrap_or_default();
            // The names are in `attendees`; their addresses only in `attendee_details`.
            let details = crate::speaker_names::attendee_details_from(row.get(4)?);
            let had: HashSet<String> = names
                .iter()
                .map(String::as_str)
                .chain(details.iter().map(|d| d.name.as_str()))
                .chain(details.iter().filter_map(|d| d.email.as_deref()))
                .flat_map(person_keys)
                .collect();
            if wanted.is_empty() || had.is_empty() || !wanted.is_disjoint(&had) {
                return Ok(Some(LastRecording {
                    meeting_id: row.get(0)?,
                    start_unix_ms: row.get(1)?,
                }));
            }
        }
        Ok(None)
    }

    /// Drops briefs for meetings that started before `older_than_start_unix_ms`.
    pub fn prune_meeting_prep(&self, older_than_start_unix_ms: i64) -> rusqlite::Result<usize> {
        self.conn.execute(
            "DELETE FROM meeting_prep WHERE start_unix_ms < ?1",
            params![older_than_start_unix_ms],
        )
    }
}

/// An email item reduced to what prep needs.
struct EmailRow {
    ts_unix_ms: i64,
    actors: Vec<String>,
    subject: String,
    body: String,
    gmail_thread_id: String,
}

/// How far back each source is searched. Newest first, so a long history only costs a
/// bounded scan.
const MEETING_SCAN: usize = 300;
const EMAIL_SCAN: usize = 500;

fn meeting_text(m: &crate::Meeting) -> String {
    let mut parts = vec![m.title.clone()];
    if let Some(tldr) = &m.summary_tldr {
        parts.push(tldr.clone());
    }
    for (label, items) in [
        ("Decisions", &m.summary_decisions),
        ("Action items", &m.summary_action_items),
        ("Open questions", &m.summary_open_questions),
    ] {
        if !items.is_empty() {
            parts.push(format!("{label}: {}", items.join("; ")));
        }
    }
    redact_cut(&parts.join(" | "), MEETING_TEXT_CHARS)
}

impl Store {
    fn recent_email_items(&self, limit: usize) -> rusqlite::Result<Vec<EmailRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT ts_unix_ms, actors, COALESCE(title, ''), body_text, COALESCE(json_extract(refs, '$.gmail_thread_id'), '') \
             FROM items WHERE kind = 'email' AND source = 'gmail' ORDER BY ts_unix_ms DESC, id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let actors_json: String = r.get::<_, Option<String>>(1)?.unwrap_or_default();
            Ok(EmailRow {
                ts_unix_ms: r.get(0)?,
                actors: serde_json::from_str(&actors_json).unwrap_or_default(),
                subject: r.get(2)?,
                body: r.get(3)?,
                gmail_thread_id: r.get(4)?,
            })
        })?;
        rows.collect()
    }

    /// The thread's internal id, for a chip that opens it.
    fn internal_thread_id(&self, gmail_thread_id: &str) -> Option<i64> {
        self.conn
            .query_row(
                "SELECT id FROM threads WHERE source = 'gmail' AND external_thread_id = ?1",
                params![gmail_thread_id],
                |r| r.get(0),
            )
            .optional()
            .ok()
            .flatten()
    }

    /// The bounded, redacted evidence for a brief: per attendee, their last 3 completed
    /// meetings (title, summary, decisions, action items, open questions) and last 5
    /// email threads (subject and a 300-character excerpt). A meeting or thread shared by
    /// several attendees is one source, tagged with the first attendee it was found for.
    pub fn gather_prep_context(&self, attendees: &[String]) -> rusqlite::Result<PrepContext> {
        let meetings = self.recent_meetings(MEETING_SCAN)?;
        let emails = self.recent_email_items(EMAIL_SCAN)?;
        let mut sources = Vec::new();
        let mut last_interaction = Vec::new();
        let (mut seen_meetings, mut seen_threads) = (HashSet::new(), HashSet::new());
        let (mut meeting_n, mut email_n) = (0, 0);

        for attendee in attendees {
            let mut latest: Option<i64> = None;
            let mut taken = 0;
            for m in meetings.iter().filter(|m| {
                m.status == MeetingStatus::Completed
                    && m.attendees.iter().any(|a| same_person(a, attendee))
            }) {
                latest = latest.max(Some(m.start_unix_ms));
                if taken < MEETINGS_PER_ATTENDEE && seen_meetings.insert(m.id) {
                    taken += 1;
                    meeting_n += 1;
                    sources.push(PrepSource {
                        id: format!("M{meeting_n}"),
                        kind: PrepSourceKind::Meeting,
                        title: m.title.clone(),
                        ts_unix_ms: m.start_unix_ms,
                        attendee: attendee.clone(),
                        text: meeting_text(m),
                        meeting_id: Some(m.id),
                        thread_id: None,
                    });
                }
            }
            let mut taken = 0;
            for e in emails
                .iter()
                .filter(|e| e.actors.iter().any(|a| same_person(a, attendee)))
            {
                latest = latest.max(Some(e.ts_unix_ms));
                if taken < EMAILS_PER_ATTENDEE && seen_threads.insert(e.gmail_thread_id.clone()) {
                    taken += 1;
                    email_n += 1;
                    sources.push(PrepSource {
                        id: format!("E{email_n}"),
                        kind: PrepSourceKind::Email,
                        title: redact_cut(&e.subject, 120),
                        ts_unix_ms: e.ts_unix_ms,
                        attendee: attendee.clone(),
                        text: redact_cut(&e.body, EXCERPT_CHARS),
                        meeting_id: None,
                        thread_id: self.internal_thread_id(&e.gmail_thread_id),
                    });
                }
            }
            last_interaction.push(LastInteraction {
                attendee: attendee.clone(),
                ts_unix_ms: latest,
            });
        }
        Ok(PrepContext {
            sources,
            last_interaction,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_cover_the_name_and_the_address() {
        assert_eq!(
            person_keys("Ben Lawrick <Ben@AlphaSights.com>"),
            ["ben lawrick", "ben@alphasights.com"]
        );
        assert_eq!(
            person_keys("\"Lawrick, Ben\" <ben@alphasights.com>"),
            ["lawrick, ben", "ben@alphasights.com"]
        );
        assert_eq!(
            person_keys("mailto:Ben@AlphaSights.com"),
            ["ben@alphasights.com"]
        );
        assert_eq!(person_keys("ben@alphasights.com"), ["ben@alphasights.com"]);
        assert_eq!(person_keys("  Ben Lawrick "), ["ben lawrick"]);
        assert!(person_keys("   ").is_empty());
    }

    #[test]
    fn people_match_by_name_or_by_address_across_formats() {
        assert!(
            same_person("Ben Lawrick", "ben lawrick <ben@alphasights.com>"),
            "shared name"
        );
        assert!(
            same_person("mailto:ben@alphasights.com", "Ben L. <BEN@alphasights.com>"),
            "shared address"
        );
        assert!(!same_person("Ben Lawrick", "Hannah Larbi <hannah@x.org>"));
        assert!(!same_person("", ""), "empty never matches");
    }

    fn row(event_id: &str, start: i64) -> MeetingPrepRow {
        MeetingPrepRow {
            event_id: event_id.into(),
            title: "Acme renewal".into(),
            start_unix_ms: start,
            generated_at_unix_ms: start - 1_800_000,
            brief_json: "{\"x\":1}".into(),
            provider: "ollama".into(),
            model: "gemma4:12b".into(),
        }
    }

    #[test]
    fn briefs_round_trip_upsert_list_and_prune() {
        let store = crate::Store::open_in_memory().unwrap();
        assert!(store.get_meeting_prep("e1").unwrap().is_none());

        store.save_meeting_prep(&row("e1", 1_000_000)).unwrap();
        store.save_meeting_prep(&row("e2", 9_000_000)).unwrap();
        assert_eq!(
            store.get_meeting_prep("e1").unwrap(),
            Some(row("e1", 1_000_000))
        );
        let prepared = store.prepared_event_ids().unwrap();
        assert!(
            prepared.contains(&prep_key("e1", 1_000_000))
                && prepared.contains(&prep_key("e2", 9_000_000)),
            "{prepared:?}"
        );

        let mut changed = row("e1", 1_000_000);
        changed.brief_json = "{\"x\":2}".into();
        store.save_meeting_prep(&changed).unwrap();
        assert_eq!(
            store.get_meeting_prep("e1").unwrap().unwrap().brief_json,
            "{\"x\":2}",
            "upsert replaces"
        );

        assert_eq!(
            store.prune_meeting_prep(5_000_000).unwrap(),
            1,
            "only the older meeting goes"
        );
        assert!(store.get_meeting_prep("e1").unwrap().is_none());
        assert!(store.get_meeting_prep("e2").unwrap().is_some());
    }

    use crate::{MeetingStatus, MeetingTrigger, NewEmailItem, NewMeeting};

    fn recorded(store: &crate::Store, start: i64, title: &str) -> i64 {
        store
            .insert_meeting(&NewMeeting {
                device_id: "dev-1".into(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.into(),
                attendees: Vec::new(),
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap()
    }

    #[test]
    fn last_recording_like_matches_title_and_a_shared_attendee() {
        let store = crate::Store::open_in_memory().unwrap();
        let add = |day: i64, title: &str, attendees: &[&str], status: MeetingStatus| {
            let id = recorded(&store, day * DAY, title);
            store
                .conn
                .execute(
                    "UPDATE meeting SET attendees = ?1 WHERE id = ?2",
                    params![serde_json::to_string(attendees).unwrap(), id],
                )
                .unwrap();
            store.update_meeting_status(id, status).unwrap();
            id
        };
        let find = |title: &str, before_day: i64, attendees: &[&str]| {
            let attendees: Vec<String> = attendees.iter().map(|a| a.to_string()).collect();
            store
                .last_recording_like(title, before_day * DAY, &attendees)
                .unwrap()
                .map(|r| (r.meeting_id, r.start_unix_ms / DAY))
        };
        let done = MeetingStatus::Completed;
        let older = add(1, "Acme sync", &["Ben Lawrick"], done);
        let newer = add(2, "Acme sync", &["Ben Lawrick"], done);
        let strangers = add(3, "Acme sync", &["Hannah Larbi"], done);
        // A declined prompt and a calendar row that was never recorded are not recordings.
        add(4, "Acme sync", &["Ben Lawrick"], MeetingStatus::Cancelled);
        add(5, "Acme sync", &["Ben Lawrick"], MeetingStatus::Scheduled);

        assert_eq!(find("  acme SYNC ", 10, &[" ben lawrick "]), Some((newer, 2)));
        assert_eq!(find("Acme sync", 10, &["Someone Else"]), None, "disjoint attendees");
        assert_eq!(find("Acme sync", 10, &[]), Some((strangers, 3)), "no attendees asked");
        assert_eq!(find("Acme sync", 10, &["  "]), Some((strangers, 3)), "blank is none");
        assert_eq!(find("Acme sync", 2, &["Ben Lawrick"]), Some((older, 1)), "not at the start");
        assert_eq!(find("Acme sync", 1, &[]), None, "nothing before");
        assert_eq!(find("Acme", 10, &[]), None, "the whole title");
        add(6, "  ", &[], done);
        assert_eq!(find("   ", 10, &[]), None, "blank title");

        let alone = add(7, "\u{c9}quipe", &[], done);
        assert_eq!(
            find("\u{e9}quipe", 10, &["Ben Lawrick"]),
            Some((alone, 7)),
            "the recording has no attendees; non-ASCII case folds"
        );

        // A calendar may name a person by address where the recording holds the name.
        store
            .set_meeting_attendee_details(
                newer,
                &[crate::speaker_names::Attendee {
                    name: "Ben Lawrick".into(),
                    email: Some("ben@alphasights.com".into()),
                }],
            )
            .unwrap();
        assert_eq!(
            find("Acme sync", 10, &["mailto:Ben@AlphaSights.com"]),
            Some((newer, 2))
        );

        // No recency cap: far more meetings than any list shows sit in front of the match.
        for i in 0..250 {
            recorded(&store, 8 * DAY + i, "Standup");
        }
        assert_eq!(find("Acme sync", 10, &["Ben Lawrick"]), Some((newer, 2)));

        assert!(store.delete_meeting(newer).unwrap());
        assert_eq!(find("Acme sync", 10, &["Ben Lawrick"]), Some((older, 1)), "deleted");

        // A meeting pulled from a computer, as a phone's replica holds it.
        let mut pulled = store.get_meeting(older).unwrap().unwrap();
        pulled.start_unix_ms = 9 * DAY;
        let synced = store
            .apply_synced_meeting(
                "mac-1",
                1,
                None,
                &crate::AppliedMeeting {
                    start_unix_ms: pulled.start_unix_ms,
                    end_unix_ms: None,
                    title: pulled.title,
                    attendees: pulled.attendees,
                    attendee_details: Vec::new(),
                    trigger: MeetingTrigger::Calendar,
                    status: done,
                    transcript_path: None,
                    notes: None,
                    summary_tldr: None,
                    summary_decisions: Vec::new(),
                    summary_action_items: Vec::new(),
                    summary_open_questions: Vec::new(),
                    summary_provider: None,
                    summary_model: None,
                    keep_media: None,
                    trimmed_keep_ms: None,
                    calendar_source: None,
                    title_edited_at_unix_ms: None,
                    summary_edited_at_unix_ms: None,
                },
            )
            .unwrap();
        assert_eq!(find("Acme sync", 10, &["Ben Lawrick"]), Some((synced, 9)), "synced");
    }

    #[test]
    fn a_recorded_meeting_finds_its_occurrences_brief_through_its_calendar_event() {
        let store = crate::Store::open_in_memory().unwrap();
        let week = 7 * DAY;
        store
            .save_meeting_prep(&row(&prep_key("series", 10 * DAY), 10 * DAY))
            .unwrap();
        store
            .save_meeting_prep(&row(&prep_key("series", 10 * DAY + week), 10 * DAY + week))
            .unwrap();
        // Renamed by the title check after recording: the event link still finds it.
        let id = recorded(&store, 10 * DAY + week, "Renamed");
        store
            .begin_meeting_part(id, 10 * DAY + week, Some("cal:series"))
            .unwrap();
        assert_eq!(
            store
                .meeting_prep_for_meeting(id)
                .unwrap()
                .unwrap()
                .start_unix_ms,
            10 * DAY + week
        );
        assert!(store.meeting_prep_for_meeting(9_999).unwrap().is_none());
    }

    /// Phones ask by a synced event's `external_id`, `"{event id}#{start secs}"`, alone or with
    /// `"@{start ms}"` after it; computers save under `prep_key`, `"{event id}@{start ms}"`.
    #[test]
    fn a_synced_event_id_finds_that_occurrences_brief() {
        let store = crate::Store::open_in_memory().unwrap();
        let (first, second) = (1_000_123, 9_000_456);
        store.save_meeting_prep(&row(&prep_key("cal:ev#1", first), first)).unwrap();
        store.save_meeting_prep(&row(&prep_key("cal:ev#1", second), second)).unwrap();
        let start = |key: &str| store.get_meeting_prep(key).unwrap().map(|r| r.start_unix_ms);
        assert_eq!(start("cal:ev#1#1000"), Some(first));
        assert_eq!(start("cal:ev#1#9000"), Some(second));
        assert_eq!(start("cal:ev#1#9000@9000456"), Some(second));
        assert_eq!(start("cal:ev#1#5000"), None, "no brief for that occurrence");
        assert_eq!(start("other#1000"), None);
        // A brief written before keys carried the start.
        store.save_meeting_prep(&row("legacy", 2_000_000)).unwrap();
        assert_eq!(start("legacy#2000"), Some(2_000_000));
    }

    #[test]
    fn a_meeting_without_an_event_link_matches_a_brief_by_title_and_start() {
        let store = crate::Store::open_in_memory().unwrap();
        store
            .save_meeting_prep(&row("legacy-id", 10 * DAY))
            .unwrap();
        let late = recorded(&store, 10 * DAY + 10 * 60_000, "  acme RENEWAL ");
        assert_eq!(
            store
                .meeting_prep_for_meeting(late)
                .unwrap()
                .unwrap()
                .event_id,
            "legacy-id"
        );
        let other_title = recorded(&store, 10 * DAY, "Standup");
        assert!(store
            .meeting_prep_for_meeting(other_title)
            .unwrap()
            .is_none());
        let next_day = recorded(&store, 11 * DAY, "Acme renewal");
        assert!(
            store.meeting_prep_for_meeting(next_day).unwrap().is_none(),
            "outside the event window"
        );
    }

    #[test]
    fn the_title_match_prefers_the_meeting_already_under_way() {
        let store = crate::Store::open_in_memory().unwrap();
        let (nine, nine_thirty) = (20 * DAY, 20 * DAY + 30 * 60_000);
        store.save_meeting_prep(&row("at-9", nine)).unwrap();
        store
            .save_meeting_prep(&row("at-930", nine_thirty))
            .unwrap();
        // Started at 9:20: 9:30 is nearer, but the 9:00 meeting is the one under way.
        let id = recorded(&store, nine + 20 * 60_000, "Acme renewal");
        assert_eq!(
            store
                .meeting_prep_for_meeting(id)
                .unwrap()
                .unwrap()
                .event_id,
            "at-9"
        );
        // Started at 8:50: nothing under way yet, so the soonest one ahead.
        let early = recorded(&store, nine - 10 * 60_000, "Acme renewal");
        assert_eq!(
            store
                .meeting_prep_for_meeting(early)
                .unwrap()
                .unwrap()
                .event_id,
            "at-9"
        );
    }

    #[test]
    fn a_synced_row_is_compared_with_its_own_key_only() {
        let store = crate::Store::open_in_memory().unwrap();
        // This occurrence's brief, generated late.
        let mut mine = row(&prep_key("weekly", 10 * DAY), 10 * DAY);
        mine.generated_at_unix_ms = 10 * DAY;
        store.save_meeting_prep(&mine).unwrap();
        // An older peer's bare-id row for last week, generated earlier: still applied.
        let peer = row("weekly", 3 * DAY);
        assert!(store.apply_synced_meeting_prep(&peer).unwrap());
        assert_eq!(
            store
                .get_meeting_prep("weekly")
                .unwrap()
                .unwrap()
                .start_unix_ms,
            3 * DAY
        );
    }

    const DAY: i64 = 86_400_000;

    fn completed_meeting(
        store: &crate::Store,
        start: i64,
        title: &str,
        attendees: &[&str],
        tldr: &str,
    ) -> i64 {
        let id = store
            .insert_meeting(&NewMeeting {
                device_id: "dev-1".into(),
                start_unix_ms: start,
                end_unix_ms: Some(start + 3_600_000),
                title: title.into(),
                attendees: attendees.iter().map(|s| s.to_string()).collect(),
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        store
            .update_meeting_summary(
                id,
                tldr,
                &["Ship v2".to_string()],
                &["Ben sends the deck".to_string()],
                &["Pricing?".to_string()],
                "ollama",
                "m",
            )
            .unwrap();
        id
    }

    fn email(store: &crate::Store, n: i64, thread: &str, from: &str, subject: &str, body: &str) {
        store
            .upsert_email_items(&[NewEmailItem {
                device_id: "dev-1".into(),
                external_id: format!("msg-{n}"),
                ts_unix_ms: n * DAY,
                from: from.into(),
                to: "me@example.com".into(),
                subject: subject.into(),
                body_text: body.into(),
                gmail_thread_id: thread.into(),
                account_email: "me@example.com".into(),
                ..Default::default()
            }])
            .unwrap();
    }

    #[test]
    fn earlier_meetings_and_email_with_an_attendee_become_cited_sources() {
        let store = crate::Store::open_in_memory().unwrap();
        let m = completed_meeting(
            &store,
            10 * DAY,
            "Acme kickoff",
            &["Ben Lawrick"],
            "Kicked off the Acme project",
        );
        completed_meeting(
            &store,
            11 * DAY,
            "Unrelated",
            &["Hannah Larbi"],
            "Not about Ben",
        );
        email(
            &store,
            12,
            "t-1",
            "Ben Lawrick <ben@alphasights.com>",
            "Re: Acme pricing",
            "Here is the pricing deck",
        );

        let context = store
            .gather_prep_context(&["Ben Lawrick".to_string()])
            .unwrap();

        assert_eq!(context.sources.len(), 2);
        let meeting = &context.sources[0];
        assert_eq!(
            (meeting.id.as_str(), meeting.kind, meeting.meeting_id),
            ("M1", PrepSourceKind::Meeting, Some(m))
        );
        assert!(
            meeting.text.contains("Kicked off the Acme project")
                && meeting.text.contains("Ship v2")
                && meeting.text.contains("Pricing?")
        );
        let mail = &context.sources[1];
        assert_eq!((mail.id.as_str(), mail.kind), ("E1", PrepSourceKind::Email));
        assert!(mail.title.contains("Acme pricing") && mail.text.contains("pricing deck"));
        assert_eq!(
            context.last_interaction,
            vec![LastInteraction {
                attendee: "Ben Lawrick".into(),
                ts_unix_ms: Some(12 * DAY)
            }]
        );
    }

    #[test]
    fn limits_apply_per_attendee_newest_first() {
        let store = crate::Store::open_in_memory().unwrap();
        for n in 1..=5 {
            completed_meeting(&store, n * DAY, &format!("Sync {n}"), &["Ben Lawrick"], "s");
        }
        for n in 20..=28 {
            email(
                &store,
                n,
                &format!("t-{n}"),
                "ben@alphasights.com",
                &format!("Subject {n}"),
                "b",
            );
        }

        let context = store
            .gather_prep_context(&["ben lawrick".to_string(), "ben@alphasights.com".to_string()])
            .unwrap();

        let meetings: Vec<&str> = context
            .sources
            .iter()
            .filter(|s| s.kind == PrepSourceKind::Meeting)
            .map(|s| s.title.as_str())
            .collect();
        assert_eq!(
            meetings,
            ["Sync 5", "Sync 4", "Sync 3"],
            "3 meetings, newest first"
        );
        let emails = context
            .sources
            .iter()
            .filter(|s| s.kind == PrepSourceKind::Email)
            .count();
        assert_eq!(
            emails, EMAILS_PER_ATTENDEE,
            "5 threads for the attendee that matches by address"
        );
        assert_eq!(context.last_interaction.len(), 2);
    }

    #[test]
    fn a_thread_with_many_messages_is_one_source_and_secrets_are_redacted_before_the_cut() {
        let store = crate::Store::open_in_memory().unwrap();
        let key = format!("apikey_{}", "a1b2_c3".repeat(10));
        email(
            &store,
            30,
            "t-9",
            "ben@alphasights.com",
            "Keys",
            "first message, plain",
        );
        // The newest message in the thread is the one that becomes the source.
        email(
            &store,
            31,
            "t-9",
            "ben@alphasights.com",
            "Re: Keys",
            &format!("{} {key}", "y".repeat(290)),
        );

        let context = store
            .gather_prep_context(&["ben@alphasights.com".to_string()])
            .unwrap();

        assert_eq!(context.sources.len(), 1, "one source per thread");
        let text = &context.sources[0].text;
        assert!(
            text.contains("[REDACTED"),
            "the key must have been redacted, not just cut off: {text:?}"
        );
        assert!(!text.contains("apikey_"), "raw key leaked: {text:?}");
        assert!(text.chars().count() <= EXCERPT_CHARS);
    }

    #[test]
    fn nobody_known_means_no_sources() {
        let store = crate::Store::open_in_memory().unwrap();
        let context = store
            .gather_prep_context(&["Stranger".to_string()])
            .unwrap();
        assert!(context.sources.is_empty());
        assert_eq!(
            context.last_interaction,
            vec![LastInteraction {
                attendee: "Stranger".into(),
                ts_unix_ms: None
            }]
        );
    }

    #[test]
    fn a_secret_straddling_the_cut_is_redacted_before_it_is_cut() {
        let key = format!("apikey_{}", "a1b2_c3".repeat(10));
        let text = format!("{} {}", "x".repeat(290), key);
        let cut = redact_cut(&text, EXCERPT_CHARS);
        assert!(cut.chars().count() <= EXCERPT_CHARS);
        assert!(!cut.contains("apikey_"), "raw key leaked: {cut:?}");
        assert!(cut.contains("[REDACTED"), "{cut:?}");
    }

    fn brief(event_id: &str, generated_at: i64) -> MeetingPrepRow {
        MeetingPrepRow {
            event_id: event_id.into(),
            title: "Sync".into(),
            start_unix_ms: 2_000_000,
            generated_at_unix_ms: generated_at,
            brief_json: "{}".into(),
            provider: "p".into(),
            model: "m".into(),
        }
    }

    #[test]
    fn a_locally_saved_brief_enqueues_exactly_one_outbox_row() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        store.save_meeting_prep(&brief("ev1", 1_000)).unwrap();
        let ops = store.list_outbox_operations().unwrap();
        assert_eq!(ops.iter().filter(|o| o.1 == "meeting_prep").count(), 1);
    }

    #[test]
    fn a_synced_brief_applies_only_when_newer_and_never_enqueues() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        assert!(store
            .apply_synced_meeting_prep(&brief("ev1", 1_000))
            .unwrap());
        assert!(
            !store.apply_synced_meeting_prep(&brief("ev1", 500)).unwrap(),
            "older must not replace"
        );
        assert!(store
            .apply_synced_meeting_prep(&brief("ev1", 2_000))
            .unwrap());
        assert_eq!(
            store
                .get_meeting_prep("ev1")
                .unwrap()
                .unwrap()
                .generated_at_unix_ms,
            2_000
        );
        assert!(
            store.list_outbox_operations().unwrap().is_empty(),
            "applied rows are not re-pushed"
        );
    }

    #[test]
    fn a_synced_brief_with_an_oversized_payload_is_dropped() {
        let store = Store::open_in_memory().unwrap();
        let mut big = brief("ev1", 1_000);
        big.brief_json = "x".repeat(2_000_000);
        assert!(!store.apply_synced_meeting_prep(&big).unwrap());
        assert!(store.get_meeting_prep("ev1").unwrap().is_none());
    }

    #[test]
    fn a_peer_brief_for_the_same_meeting_under_another_id_is_aliased_to_the_local_id_without_enqueueing(
    ) {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let mut peer = brief("peer-id", 1_000);
        peer.start_unix_ms = 5_000;
        peer.title = "  Acme Renewal ".into();
        store.apply_synced_meeting_prep(&peer).unwrap();
        assert!(store
            .alias_synced_meeting_prep("local-id", 5_000, "acme renewal")
            .unwrap());
        assert!(store.get_meeting_prep("local-id").unwrap().is_some());
        assert!(
            !store
                .alias_synced_meeting_prep("local-id", 5_000, "acme renewal")
                .unwrap(),
            "already there"
        );
        assert!(
            !store
                .alias_synced_meeting_prep("other", 6_000, "acme renewal")
                .unwrap(),
            "different start"
        );
        assert!(
            store.list_outbox_operations().unwrap().is_empty(),
            "an alias is never pushed"
        );
    }

    fn peer_brief_citing(meeting_id: i64, title: &str, ts: i64) -> MeetingPrepRow {
        let mut r = brief("peer-id", 1_000);
        r.start_unix_ms = 5_000;
        r.title = "Acme".into();
        r.brief_json = serde_json::json!({"sources": [
            {"id": "M1", "kind": "meeting", "title": title, "ts_unix_ms": ts, "meeting_id": meeting_id},
            {"id": "E1", "kind": "email", "title": "Re: quote", "ts_unix_ms": 1, "meeting_id": null},
        ]}).to_string();
        r
    }

    fn cited_meeting_ids(store: &Store, event_id: &str) -> Vec<Option<i64>> {
        let json = store
            .get_meeting_prep(event_id)
            .unwrap()
            .unwrap()
            .brief_json;
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["sources"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["meeting_id"].as_i64())
            .collect()
    }

    fn put_meeting(store: &Store, title: &str, start: i64) -> i64 {
        store
            .insert_meeting(&crate::NewMeeting {
                device_id: "dev".into(),
                start_unix_ms: start,
                end_unix_ms: Some(start + 1_000),
                title: title.into(),
                attendees: vec![],
                trigger: crate::MeetingTrigger::Manual,
                audio_path: None,
                status: crate::MeetingStatus::Completed,
            })
            .unwrap()
    }

    #[test]
    fn a_synced_brief_keeps_a_cited_meeting_id_only_when_that_local_meeting_matches() {
        let store = Store::open_in_memory().unwrap();
        let id = put_meeting(&store, "Lunch", 7_000);
        // The peer's id happens to be a different meeting here: wrong title and start, so it is cleared.
        store
            .apply_synced_meeting_prep(&peer_brief_citing(id, "Acme kickoff", 3_000))
            .unwrap();
        assert_eq!(cited_meeting_ids(&store, "peer-id"), vec![None, None]);
        // Same title and start (case and padding aside): the id is real here and stays.
        let mut again = peer_brief_citing(id, " LUNCH ", 7_000);
        again.generated_at_unix_ms = 2_000;
        store.apply_synced_meeting_prep(&again).unwrap();
        assert_eq!(cited_meeting_ids(&store, "peer-id"), vec![Some(id), None]);
    }

    #[test]
    fn an_aliased_brief_clears_a_cited_meeting_id_that_names_another_meeting_here() {
        let store = Store::open_in_memory().unwrap();
        let id = put_meeting(&store, "Lunch", 7_000);
        upsert_meeting_prep(&store.conn, &peer_brief_citing(id, "Acme kickoff", 3_000)).unwrap();
        assert!(store
            .alias_synced_meeting_prep("local-id", 5_000, "acme")
            .unwrap());
        assert_eq!(cited_meeting_ids(&store, "local-id"), vec![None, None]);
    }
}
