//! Ask's search over what screen-activity episodes say.
//!
//! An episode's summary often states the thing a question asks for in plainer words than the screen text it was
//! made from. Ask used to read only the ten newest episodes, so one from last month was never found.

use std::collections::HashSet;

use rusqlite::params_from_iter;
use rusqlite::types::Value;

use crate::find::{holds_word, keyword_words};
use crate::{Episode, Store};

/// The most words of a question that are searched for.
const MAX_WORDS: usize = 16;

impl Store {
    /// The summarized episodes that best match `query`, best first, at most `limit`, among those that ended in
    /// `[start_unix_ms, end_unix_ms)`. An episode matches when its title or summary holds the question's subject
    /// words ([`keyword_words`]): every one of them when the question has one or two, two or more when it has more.
    /// Rare words count for more; ties go to the newest. Episodes the user hid are left out.
    pub fn search_episodes(&self, query: &str, start_unix_ms: i64, end_unix_ms: i64, limit: usize) -> rusqlite::Result<Vec<Episode>> {
        let words: Vec<String> = keyword_words(query).into_iter().take(MAX_WORDS).collect();
        if words.is_empty() || limit == 0 {
            return Ok(Vec::new());
        }
        // SQL narrows to the rows holding a word's letters anywhere; the whole-word rule is applied below.
        let mut binds = vec![Value::Integer(start_unix_ms), Value::Integer(end_unix_ms)];
        let any: Vec<String> = words
            .iter()
            .map(|w| {
                binds.push(Value::Text(w.clone()));
                let n = binds.len();
                format!("instr(lower(coalesce(window_title, '')), ?{n}) OR instr(lower(summary), ?{n})")
            })
            .collect();
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, item_count, summary, status \
             FROM episodes WHERE hidden = 0 AND summary IS NOT NULL AND end_ts_unix_ms >= ?1 AND end_ts_unix_ms < ?2 AND ({})",
            any.join(" OR ")
        ))?;
        let rows = stmt.query_map(params_from_iter(binds), Self::row_to_episode)?;
        let mut found: Vec<(Vec<bool>, Episode)> = Vec::new();
        for e in rows {
            let e = e?;
            let text = format!("{} {}", e.window_title.as_deref().unwrap_or(""), e.summary.as_deref().unwrap_or("")).to_lowercase();
            let tokens: HashSet<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|t| !t.is_empty()).collect();
            let held: Vec<bool> = words.iter().map(|w| holds_word(&tokens, w)).collect();
            if held.iter().filter(|h| **h).count() >= words.len().min(2) {
                found.push((held, e));
            }
        }
        let n = found.len() as f64;
        let weight: Vec<f64> =
            (0..words.len()).map(|i| (1.0 + n / found.iter().filter(|(h, _)| h[i]).count().max(1) as f64).ln()).collect();
        let score = |held: &[bool]| held.iter().zip(&weight).filter(|(h, _)| **h).map(|(_, w)| w).sum::<f64>();
        found.sort_by(|a, b| {
            score(&b.0)
                .partial_cmp(&score(&a.0))
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(b.1.end_ts_unix_ms.cmp(&a.1.end_ts_unix_ms))
                .then(b.1.id.cmp(&a.1.id))
        });
        Ok(found.into_iter().take(limit).map(|(_, e)| e).collect())
    }
}

#[cfg(test)]
mod tests {
    use crate::cards::tests::store;
    use crate::Store;

    fn episode(s: &Store, end: i64, summary: Option<&str>) -> i64 {
        s.conn
            .execute(
                "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, summary, status, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES ('d', 'app', 'Window', ?1, ?2, 1, 2, 2, ?3, 'summarized', 1, 1)",
                rusqlite::params![end - 10, end, summary],
            )
            .unwrap();
        s.conn.last_insert_rowid()
    }

    #[test]
    fn episodes_are_found_by_their_subject_words_however_old_and_hidden_ones_are_not() {
        let (_d, s) = store();
        let want = episode(&s, 100, Some("Read the notice: the EIN for Acme is 00-0000000."));
        let hidden = episode(&s, 200, Some("The EIN for Acme again."));
        s.set_episode_hidden(hidden, true, 1).unwrap();
        episode(&s, 300, Some("Seeing a protein bar for Acme."));
        episode(&s, 400, None);
        let ids = |q: &str, end: i64| s.search_episodes(q, 0, end, 5).unwrap().iter().map(|e| e.id).collect::<Vec<_>>();
        assert_eq!(ids("What's the EIN for Acme?", 1_000), vec![want]);
        assert_eq!(ids("What's the EIN for Acme?", 100), Vec::<i64>::new());
        assert_eq!(ids("what is the", 1_000), Vec::<i64>::new());
    }
}
