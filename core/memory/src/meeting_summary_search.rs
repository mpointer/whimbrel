//! Ask's search over what a meeting's summary says.
//!
//! A transcript is searched line by line, so a fact a meeting covered across many lines (which tools
//! it taught, what it decided) is found only when one line says it in the question's words. The summary
//! is where the meeting says it once. It is a few hundred characters of text on the `meeting` row, so
//! it is scored in place (BM25 over the meetings' summaries) instead of in a second index: no migration,
//! and a meeting summarised before this search existed is found as well as one summarised after.

use std::collections::{HashMap, HashSet};

use rusqlite::params;

use crate::{MeetingTranscriptSegment, Store};

/// The `speaker_label` of a [`MeetingTranscriptSegment`] that stands for a meeting's summary, with
/// `id` = minus the meeting's id (a transcript line's id is never negative outside a live meeting).
pub const SUMMARY_SPEAKER_LABEL: &str = "summary";

/// The most characters of one summary that reach a prompt, so a few summaries cannot take the room
/// of the lines and captures beside them.
const SUMMARY_PROMPT_CHARS: usize = 900;

/// Words that say nothing about a subject. Every question carries some, and a summary carries them
/// too, so a match on one is not a match.
const STOP_WORDS: &[&str] = &[
    "the", "and", "for", "are", "was", "were", "has", "have", "had", "did", "does", "doing", "not",
    "but", "you", "your", "our", "his", "her", "its", "their", "them", "they", "she", "who",
    "whom", "whose", "what", "which", "when", "where", "why", "how", "this", "that", "these",
    "those", "with", "from", "into", "about", "than", "then", "there", "here", "most", "more",
    "any", "all", "can", "could", "would", "should", "will", "just", "also", "very", "much",
    "many", "some", "tell", "give", "show", "get", "got", "say", "said", "ask", "asked", "me",
    "my", "we", "us", "is", "of", "an", "in", "on", "at", "to", "it", "be", "as", "by", "or", "if",
    "do", "so", "no", "up", "he", "am",
];

/// With at least this many summaries, a word in more than half of them is treated as a stop word too.
const COMMON_WORD_MIN_CORPUS: usize = 20;

fn terms(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() >= 2)
        // "tool" and "tools" are one term.
        .map(|w| {
            if w.chars().count() > 3 {
                w.strip_suffix('s').unwrap_or(w).to_string()
            } else {
                w.to_string()
            }
        })
        .collect()
}

fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

fn list(json: Option<String>) -> Vec<String> {
    json.and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok())
        .unwrap_or_default()
}

struct Doc {
    id: i64,
    start_unix_ms: i64,
    title: String,
    prompt_text: String,
    counts: HashMap<String, usize>,
    len: usize,
}

impl Store {
    /// The meetings whose summary best matches `query`, best first, at most `limit`, each as a
    /// [`MeetingTranscriptSegment`] whose text is the summary (see [`SUMMARY_SPEAKER_LABEL`]) with the
    /// meeting's start time. A summary matches when it holds the question's subject words: every one of
    /// them when the question has one or two, two or more when it has more. A question none of them is
    /// about gets nothing. One call recorded twice counts once.
    pub fn search_meeting_summaries(
        &self,
        query: &str,
        limit: usize,
    ) -> rusqlite::Result<Vec<(MeetingTranscriptSegment, i64)>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id, start_unix_ms, title, summary_tldr, summary_decisions_json, summary_open_questions_json \
             FROM meeting WHERE summary_tldr IS NOT NULL AND trim(summary_tldr) != ''",
        )?;
        let docs: Vec<Doc> = stmt
            .query_map(params![], |r| {
                let (id, start_unix_ms, title, tldr): (i64, i64, String, String) =
                    (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                let decisions = list(r.get(4)?);
                let questions = list(r.get(5)?);
                let mut body = tldr.trim().to_string();
                if !decisions.is_empty() {
                    body.push_str(&format!("\nDecisions: {}", decisions.join("; ")));
                }
                if !questions.is_empty() {
                    body.push_str(&format!("\nOpen questions: {}", questions.join("; ")));
                }
                let mut counts: HashMap<String, usize> = HashMap::new();
                let mut len = 0;
                for t in terms(&title).into_iter().chain(terms(&body)) {
                    *counts.entry(t).or_default() += 1;
                    len += 1;
                }
                Ok(Doc {
                    id,
                    start_unix_ms,
                    prompt_text: clip(&body, SUMMARY_PROMPT_CHARS),
                    title,
                    counts,
                    len,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        if docs.is_empty() {
            return Ok(Vec::new());
        }

        let n = docs.len() as f64;
        let avg_len = docs.iter().map(|d| d.len).sum::<usize>() as f64 / n;
        let df = |t: &str| docs.iter().filter(|d| d.counts.contains_key(t)).count();
        let mut seen = HashSet::new();
        let subject: Vec<String> = terms(query)
            .into_iter()
            .filter(|t| !STOP_WORDS.contains(&t.as_str()) && seen.insert(t.clone()))
            .filter(|t| docs.len() < COMMON_WORD_MIN_CORPUS || df(t) * 2 <= docs.len())
            .collect();
        if subject.is_empty() {
            return Ok(Vec::new());
        }
        let needed = subject.len().min(2);

        let mut scored: Vec<(f64, &Doc)> = Vec::new();
        for d in &docs {
            let mut matched = 0;
            let mut score = 0.0;
            for t in &subject {
                let Some(&tf) = d.counts.get(t) else { continue };
                matched += 1;
                let dfv = df(t) as f64;
                let idf = (1.0 + (n - dfv + 0.5) / (dfv + 0.5)).ln();
                let tf = tf as f64;
                score += idf * tf * 2.2 / (tf + 1.2 * (0.25 + 0.75 * d.len as f64 / avg_len));
            }
            if matched >= needed {
                scored.push((score, d));
            }
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.1.start_unix_ms.cmp(&a.1.start_unix_ms))
                .then(a.1.id.cmp(&b.1.id))
        });
        let hits: Vec<(MeetingTranscriptSegment, i64)> = scored
            .into_iter()
            .map(|(_, d)| {
                (
                    MeetingTranscriptSegment {
                        id: -d.id,
                        meeting_id: d.id,
                        meeting_title: d.title.clone(),
                        start_cs: 0,
                        speaker_label: SUMMARY_SPEAKER_LABEL.to_string(),
                        text: d.prompt_text.clone(),
                    },
                    d.start_unix_ms,
                )
            })
            .collect();
        // One call recorded twice counts once, as in the transcript legs, before the cut.
        let mut hits = self.drop_copy_hits(hits, |(h, _): &(MeetingTranscriptSegment, i64)| {
            h.meeting_id
        })?;
        hits.truncate(limit);
        Ok(hits)
    }
}

#[cfg(test)]
mod tests {
    use crate::cards::tests::{meeting, store};

    #[test]
    fn a_summary_is_found_by_its_subject_words_and_not_by_filler() {
        let (_d, s) = store();
        let a = meeting(&s, 1_000, "Harbor tools overview", &[], &["welcome"]);
        s.update_meeting_summary(
            a,
            "Leads covered the Sextant plugin and the Marlin Toolkit.",
            &["Harborpad is the main tool.".to_string()],
            &[],
            &[],
            "p",
            "m",
        )
        .unwrap();
        let b = meeting(&s, 2_000, "Budget review", &[], &["numbers"]);
        s.update_meeting_summary(
            b,
            "The team went over the quarterly budget.",
            &[],
            &[],
            &[],
            "p",
            "m",
        )
        .unwrap();
        // A meeting with no summary is not searched.
        meeting(
            &s,
            3_000,
            "Harbor tools unsummarised",
            &[],
            &["harbor tools"],
        );

        let hits = s
            .search_meeting_summaries(
                "What is the most important tool of a pilot in Harbor Command?",
                5,
            )
            .unwrap();
        assert_eq!(hits.len(), 1);
        let (seg, ts) = &hits[0];
        assert_eq!((seg.id, seg.meeting_id, *ts), (-a, a, 1_000));
        assert_eq!(seg.speaker_label, "summary");
        assert!(
            seg.text.contains("Marlin Toolkit") && seg.text.contains("Harborpad"),
            "{}",
            seg.text
        );

        // Only words that every summary shares, and filler: nothing.
        assert!(s
            .search_meeting_summaries("what is the", 5)
            .unwrap()
            .is_empty());
        assert!(s.search_meeting_summaries("", 5).unwrap().is_empty());
        assert!(s
            .search_meeting_summaries("harbor tools", 0)
            .unwrap()
            .is_empty());
        // A two-word subject needs both words: one shared word is not a match.
        assert!(s
            .search_meeting_summaries("quarterly marlin", 5)
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_long_summary_is_clipped_for_the_prompt() {
        let (_d, s) = store();
        let a = meeting(&s, 1_000, "Long one", &[], &["x"]);
        s.update_meeting_summary(a, &"harbor ".repeat(400), &[], &[], &[], "p", "m")
            .unwrap();
        let hits = s.search_meeting_summaries("harbor", 5).unwrap();
        assert!(hits[0].0.text.chars().count() <= super::SUMMARY_PROMPT_CHARS + 1);
    }
}
