//! "How is this summary? Good / Not good": the answers this PC keeps (the Mac's
//! `WNoteFeedbackLog`). The log is one device-local settings key
//! ([`crate::settings::keys::NOTE_FEEDBACK_LOG`]) that settings sync does not list, so it is
//! never synced, and nothing sends it. This log only settles which meetings were asked: the
//! answer itself, with the summary's facts and no text, is also stored by the core (`memory::summary_feedback`),
//! and the person may email it from the note and sends it themselves. Each answer records the meeting and the model that wrote
//! the summary on screen. The question is asked once per meeting: answered or hidden settles it.
//!
//! Plain data with no Windows dependency, so its tests run anywhere.

use serde::{Deserialize, Serialize};

/// The most answers (and hidden meetings) kept; the oldest drop off first.
pub const LIMIT: usize = 500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NoteRating {
    Good,
    NotGood,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub meeting_id: i64,
    pub rating: NoteRating,
    /// The model that wrote the summary on screen, when known.
    pub summary_model: Option<String>,
    /// Where that model ran, when known.
    pub summary_provider: Option<String>,
    pub at_unix_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NoteFeedbackLog {
    pub entries: Vec<Entry>,
    /// Meetings where the question was closed without an answer.
    pub hidden: Vec<i64>,
}

impl NoteFeedbackLog {
    /// Adds an answer. A second answer for one meeting is kept too: the log is a record.
    pub fn record(&mut self, entry: Entry) {
        self.entries.push(entry);
        if self.entries.len() > LIMIT {
            let extra = self.entries.len() - LIMIT;
            self.entries.drain(..extra);
        }
    }

    pub fn hide(&mut self, meeting_id: i64) {
        self.hidden.retain(|id| *id != meeting_id);
        self.hidden.push(meeting_id);
        if self.hidden.len() > LIMIT {
            let extra = self.hidden.len() - LIMIT;
            self.hidden.drain(..extra);
        }
    }

    /// Answered or hidden: the question is not asked again for this meeting.
    pub fn is_settled(&self, meeting_id: i64) -> bool {
        self.hidden.contains(&meeting_id) || self.entries.iter().any(|e| e.meeting_id == meeting_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(meeting_id: i64) -> Entry {
        Entry { meeting_id, rating: NoteRating::Good, summary_model: Some("gpt-5".into()), summary_provider: Some("hosted".into()), at_unix_ms: 1 }
    }

    #[test]
    fn an_answer_or_a_hide_settles_one_meeting_only() {
        let mut log = NoteFeedbackLog::default();
        assert!(!log.is_settled(7));
        log.record(entry(7));
        assert!(log.is_settled(7));
        assert!(!log.is_settled(8));
        log.hide(8);
        assert!(log.is_settled(8));
        assert!(log.entries.len() == 1, "hiding is not an answer");
    }

    #[test]
    fn keeps_the_meeting_and_the_summarys_model_in_the_macs_shape() {
        let mut log = NoteFeedbackLog::default();
        log.record(Entry { meeting_id: 42, rating: NoteRating::NotGood, summary_model: Some("gemma".into()), summary_provider: Some("ollama".into()), at_unix_ms: 99 });
        let json = serde_json::to_value(&log).unwrap();
        assert_eq!(
            json,
            serde_json::json!({"entries": [{"meetingId": 42, "rating": "notGood", "summaryModel": "gemma", "summaryProvider": "ollama", "atUnixMs": 99}], "hidden": []})
        );
        assert_eq!(serde_json::from_value::<NoteFeedbackLog>(json).unwrap(), log);
    }

    #[test]
    fn stays_small_and_drops_the_oldest_first() {
        let mut log = NoteFeedbackLog::default();
        for i in 0..(LIMIT as i64 + 20) {
            log.record(entry(i));
            log.hide(i);
        }
        assert_eq!(log.entries.len(), LIMIT);
        assert_eq!(log.entries[0].meeting_id, 20);
        assert_eq!(log.hidden.len(), LIMIT);
    }

    #[test]
    fn a_missing_part_reads_as_empty() {
        assert_eq!(serde_json::from_str::<NoteFeedbackLog>("{}").unwrap(), NoteFeedbackLog::default());
    }
}
