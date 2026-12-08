//! The thumbs under a meeting summary ("How is this summary?"): one row per answer, with the
//! facts that say which summary was rated and nothing of what it said. Device-local and
//! content-free: no summary text, no notes of the person's, no transcript text, no title, no names. A side table rather than
//! columns on `meeting`, so the synced row is unchanged, and nothing here reaches the sync outbox.
//!
//! The row is read from the meeting at the moment of the answer, so the model, provider and
//! prompt version are those of the summary the person was looking at. The prompt version is
//! stamped when a summary is written (`meeting.summary_prompt_version`, device-local); a summary
//! written before that, or pulled from another device, has none and the row keeps NULL.
//!
//! No transcript-quality signal is stored per meeting anywhere in the app today, so the row has
//! no such column. Add one here when the transcriber starts to keep it.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::Store;

/// The answer: thumbs up or thumbs down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SummaryRating {
    Up,
    Down,
}

impl SummaryRating {
    pub fn as_str(self) -> &'static str {
        match self {
            SummaryRating::Up => "up",
            SummaryRating::Down => "down",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "up" => Some(SummaryRating::Up),
            "down" => Some(SummaryRating::Down),
            _ => None,
        }
    }
}

/// One stored answer. Every field is a fact about the summary or the meeting's size; none is content.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SummaryFeedback {
    pub id: i64,
    pub meeting_id: i64,
    pub rating: SummaryRating,
    pub at_unix_ms: i64,
    /// The model that wrote the summary on screen ("claude-haiku-4-5"), when known.
    pub summary_model: Option<String>,
    /// Where it ran ("anthropic", "ollama", "whimbrel"), when known.
    pub summary_provider: Option<String>,
    /// `llm::SUMMARY_PROMPT_VERSION` when that summary was written, when known.
    pub summary_prompt_version: Option<i64>,
    /// The meeting's length in seconds, when it has ended.
    pub meeting_length_s: Option<i64>,
    /// The language the audio was transcribed in (a whisper code), when known.
    pub spoken_language: Option<String>,
}

impl SummaryFeedback {
    /// The subject of the email the person may send about this answer.
    pub fn email_subject(&self) -> String {
        let word = match self.rating {
            SummaryRating::Up => "thumbs up",
            SummaryRating::Down => "thumbs down",
        };
        format!("Whimbrel summary feedback ({word})")
    }

    /// The email body: the answer and the fields above, one per line. It is shown to the person
    /// before they send it, and holds no meeting content. `app` is the app's name and version.
    pub fn email_body(&self, app: &str) -> String {
        fn or_unknown(v: Option<String>) -> String {
            v.unwrap_or_else(|| "unknown".to_string())
        }
        let lines = [
            "This email was written by Whimbrel. It holds no summary, no notes and no transcript. Read it, then send it or close it.".to_string(),
            String::new(),
            format!("Rating: {}", self.rating.as_str()),
            format!("App: {app}"),
            format!("Model: {}", or_unknown(self.summary_model.clone())),
            format!("Provider: {}", or_unknown(self.summary_provider.clone())),
            format!("Summary prompt version: {}", or_unknown(self.summary_prompt_version.map(|v| v.to_string()))),
            format!("Meeting length: {}", self.meeting_length_s.map_or("unknown".to_string(), |s| format!("{} min", (s + 30) / 60))),
            format!("Transcript language: {}", or_unknown(self.spoken_language.clone())),
        ];
        lines.join("\n")
    }
}

pub(crate) fn ensure_summary_feedback_table(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meeting_summary_feedback (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            meeting_id INTEGER NOT NULL,
            rating TEXT NOT NULL CHECK (rating IN ('up', 'down')),
            at_unix_ms INTEGER NOT NULL,
            summary_model TEXT,
            summary_provider TEXT,
            summary_prompt_version INTEGER,
            meeting_length_s INTEGER,
            spoken_language TEXT
        );
        CREATE INDEX IF NOT EXISTS idx_meeting_summary_feedback_meeting ON meeting_summary_feedback(meeting_id);",
    )
}

impl Store {
    /// Records an answer about `meeting_id`'s summary, reading the facts from the meeting now.
    /// A second answer for the same meeting is kept too: the table is a record, not a setting.
    /// `None` when the meeting does not exist.
    pub fn record_summary_feedback(&self, meeting_id: i64, rating: SummaryRating, now_unix_ms: i64) -> rusqlite::Result<Option<SummaryFeedback>> {
        let n = self.conn.execute(
            "INSERT INTO meeting_summary_feedback \
               (meeting_id, rating, at_unix_ms, summary_model, summary_provider, summary_prompt_version, meeting_length_s, spoken_language) \
             SELECT id, ?2, ?3, summary_model, summary_provider, summary_prompt_version, \
                    CASE WHEN end_unix_ms IS NOT NULL AND end_unix_ms >= start_unix_ms THEN (end_unix_ms - start_unix_ms) / 1000 END, \
                    spoken_language \
             FROM meeting WHERE id = ?1",
            params![meeting_id, rating.as_str(), now_unix_ms],
        )?;
        if n == 0 {
            return Ok(None);
        }
        self.get_summary_feedback(self.conn.last_insert_rowid())
    }

    pub fn get_summary_feedback(&self, id: i64) -> rusqlite::Result<Option<SummaryFeedback>> {
        self.conn
            .query_row(
                "SELECT id, meeting_id, rating, at_unix_ms, summary_model, summary_provider, summary_prompt_version, meeting_length_s, spoken_language \
                 FROM meeting_summary_feedback WHERE id = ?1",
                params![id],
                |r| {
                    Ok(SummaryFeedback {
                        id: r.get(0)?,
                        meeting_id: r.get(1)?,
                        rating: SummaryRating::parse(&r.get::<_, String>(2)?).unwrap_or(SummaryRating::Down),
                        at_unix_ms: r.get(3)?,
                        summary_model: r.get(4)?,
                        summary_provider: r.get(5)?,
                        summary_prompt_version: r.get(6)?,
                        meeting_length_s: r.get(7)?,
                        spoken_language: r.get(8)?,
                    })
                },
            )
            .optional()
    }

    /// Stamps the prompt version on the summary just written (device-local, not synced).
    pub fn set_meeting_summary_prompt_version(&self, id: i64, version: Option<i64>) -> rusqlite::Result<()> {
        self.conn.execute("UPDATE meeting SET summary_prompt_version = ?1 WHERE id = ?2", params![version, id])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MeetingStatus, MeetingTrigger, NewMeeting};

    fn meeting(store: &Store, end: Option<i64>) -> i64 {
        store
            .insert_meeting(&NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 1_000,
                end_unix_ms: end,
                title: "Secret board plan".into(),
                attendees: vec!["ana@example.com".into()],
                trigger: MeetingTrigger::Manual,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap()
    }

    #[test]
    fn an_answer_keeps_the_facts_of_the_summary_on_screen() {
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, Some(1_000 + 45 * 60_000));
        store.update_meeting_summary(id, "## Plan\n- Ship it", &[], &[], &[], "ollama", "llama3.2:3b").unwrap();
        store.set_meeting_summary_prompt_version(id, Some(1)).unwrap();
        store.set_meeting_spoken_language(id, Some("es")).unwrap();
        let fb = store.record_summary_feedback(id, SummaryRating::Down, 99).unwrap().unwrap();
        assert_eq!(fb.meeting_id, id);
        assert_eq!(fb.rating, SummaryRating::Down);
        assert_eq!(fb.at_unix_ms, 99);
        assert_eq!(fb.summary_model.as_deref(), Some("llama3.2:3b"));
        assert_eq!(fb.summary_provider.as_deref(), Some("ollama"));
        assert_eq!(fb.summary_prompt_version, Some(1));
        assert_eq!(fb.meeting_length_s, Some(45 * 60));
        assert_eq!(fb.spoken_language.as_deref(), Some("es"));
        assert_eq!(store.get_summary_feedback(fb.id).unwrap(), Some(fb));
    }

    #[test]
    fn unknown_facts_stay_null_and_the_meeting_must_exist() {
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, None);
        let fb = store.record_summary_feedback(id, SummaryRating::Up, 5).unwrap().unwrap();
        assert_eq!((fb.summary_model, fb.summary_provider, fb.summary_prompt_version, fb.meeting_length_s, fb.spoken_language), (None, None, None, None, None));
        assert!(store.record_summary_feedback(id + 99, SummaryRating::Up, 5).unwrap().is_none());
    }

    #[test]
    fn a_second_answer_is_kept_as_its_own_row() {
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, Some(2_000));
        let a = store.record_summary_feedback(id, SummaryRating::Up, 1).unwrap().unwrap();
        let b = store.record_summary_feedback(id, SummaryRating::Down, 2).unwrap().unwrap();
        assert_ne!(a.id, b.id);
    }

    #[test]
    fn the_stored_row_and_the_email_hold_no_meeting_content() {
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, Some(61_000));
        store.update_meeting_summary(id, "TLDR-MARKER", &["DECISION-MARKER".into()], &[], &[], "p", "m").unwrap();
        let fb = store.record_summary_feedback(id, SummaryRating::Down, 1).unwrap().unwrap();
        let text = format!("{}\n{}\n{}", fb.email_subject(), fb.email_body("Whimbrel 0.9.95"), serde_json::to_string(&fb).unwrap());
        for secret in ["MARKER", "Secret board plan", "ana@example.com"] {
            assert!(!text.contains(secret), "{secret} leaked: {text}");
        }
        assert!(text.contains("Rating: down") && text.contains("Model: m") && text.contains("Meeting length: 1 min"));
        assert!(text.contains("Summary prompt version: unknown"));
    }

    #[test]
    fn deleting_the_meeting_forgets_its_answers() {
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, Some(2_000));
        let fb = store.record_summary_feedback(id, SummaryRating::Up, 1).unwrap().unwrap();
        store.delete_meeting(id).unwrap();
        assert_eq!(store.get_summary_feedback(fb.id).unwrap(), None);
    }
}
