//! Filing notes under named topics (issue 1402, task 2).

use std::collections::HashMap;
use std::fmt;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;

use super::{note_title, NoteError, NOTE_SOURCE};
use crate::topics::aliases::{alias_hits, live_seeds};
use crate::topics::cluster::{cos, unblob};
use crate::topics::threads::root_keys;
use crate::{Store, TopicRef, EMBEDDING_DIM};

/// The longest preview, in characters.
const PREVIEW_CHARS: usize = 200;
/// The `note_topic` row that records "Leave unfiled": no topic has this key, and it is never `present`.
const LEFT_UNFILED: &str = "";
/// The fewest words a note has before a topic is suggested.
const MIN_WORDS: usize = 20;
/// How much of a note is compared with a topic.
const COMPARE_CHARS: usize = 2000;
/// The lowest nearness (cosine, local model) suggested, between the note embedded as a passage and the
/// topic's "name: aliases" vector.
/// Set on 21 made-up notes against 7 made-up topics (`filing_tests::suggestion_threshold_on_made_up_notes`):
/// the highest wrong nearest topic scored 0.299, the right ones 0.223 to 0.453, and 6 of 12 clear this bar.
/// A missed suggestion costs a tap; a wrong one is noise on every note.
const SUGGEST_NEARNESS: f64 = 0.34;

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FiledTopic {
    pub topic: TopicRef,
    /// A topic of that name was already there.
    pub existed: bool,
}

/// A note as a list shows it.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NoteSummary {
    pub id: String,
    pub title: String,
    /// The text after the title, on one line, cut.
    pub preview: String,
    pub created_ms: i64,
    pub edited_ms: i64,
    pub conflict_of: Option<String>,
    /// The keys of its live topics, after merges. None: the note is unfiled.
    pub topic_keys: Vec<String>,
}

/// Never prints the title or the preview.
impl fmt::Debug for NoteSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NoteSummary").field("id", &self.id).field("edited_ms", &self.edited_ms).finish_non_exhaustive()
    }
}

#[cfg(test)]
thread_local! {
    /// Fails [`Store::create_topic_and_file`] between the topic and the filing.
    static FAIL_AFTER_TOPIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Every seed key to the live topic it stands for, after merges. A deleted topic's keys are absent.
fn live_by_key(store: &Store) -> rusqlite::Result<HashMap<String, TopicRef>> {
    let live: HashMap<String, TopicRef> = store.live_topic_refs()?.into_iter().map(|(t, _)| (t.key.clone(), t)).collect();
    Ok(root_keys(&store.conn)?.into_iter().filter_map(|(k, root)| Some((k, live.get(&root)?.clone()))).collect())
}

fn require_note(conn: &Connection, id: &str) -> Result<(), NoteError> {
    conn.query_row("SELECT 1 FROM note WHERE id = ?1 AND deleted = 0", [id], |_| Ok(()))
        .optional()?
        .ok_or(NoteError::NotFound)
}

/// The note's links as `(key, present)`, the "Leave unfiled" row among them.
fn links(conn: &Connection, note_id: &str) -> rusqlite::Result<Vec<(String, bool)>> {
    conn.prepare_cached("SELECT topic_key, present FROM note_topic WHERE note_id = ?1")?
        .query_map([note_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect()
}

/// Writes a link; a row that already says `present` is left as it is.
fn set_link(store: &Store, conn: &Transaction<'_>, note_id: &str, key: &str, present: bool, now_ms: i64) -> rusqlite::Result<()> {
    let n = conn.execute(
        "INSERT INTO note_topic (note_id, topic_key, present, updated_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(note_id, topic_key) DO UPDATE SET present = excluded.present, \
           updated_ms = MAX(excluded.updated_ms, note_topic.updated_ms + 1) WHERE note_topic.present != excluded.present",
        params![note_id, key, present, now_ms],
    )?;
    if n > 0 {
        store.queue_note_link(conn, note_id, key)?;
    }
    Ok(())
}

/// Files the note under the topic `key` stands for, in the caller's transaction.
fn file_in(store: &Store, conn: &Transaction<'_>, note_id: &str, key: &str, now_ms: i64) -> rusqlite::Result<()> {
    set_link(store, conn, note_id, key, true, now_ms)?;
    refile(conn, note_id)
}

/// Brings the topic index up to date with a note's links now, not at the next index run.
pub(super) fn refile(conn: &Connection, note_id: &str) -> rusqlite::Result<()> {
    let item: Option<i64> = conn
        .query_row(
            "SELECT id FROM items WHERE kind = 'note' AND source = ?1 AND external_id = ?2",
            params![NOTE_SOURCE, note_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(item) = item {
        sync_note_source(conn, item)?;
    }
    Ok(())
}

/// Brings the topic source of the note whose copy is `items` row `item_id` up to date with its text,
/// and its memberships with its links (`note_topic` is the record; `topic_member` is made from it).
/// The source is `noise`: it mentions nobody and is never grouped, judged or read for steps. Returns
/// the source id, and the text when it still needs a vector.
pub(crate) fn sync_note_source(conn: &Connection, item_id: i64) -> rusqlite::Result<Option<(i64, Option<String>)>> {
    let Some((note_id, ts, title, body)) = conn
        .query_row(
            "SELECT external_id, ts_unix_ms, coalesce(title, ''), body_text FROM items \
             WHERE id = ?1 AND kind = 'note' AND source = ?2 AND external_id IS NOT NULL",
            params![item_id, NOTE_SOURCE],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?)),
        )
        .optional()?
    else {
        return Ok(None);
    };
    // The copy is already redacted.
    let text: String = format!("{title}\n{body}").chars().take(COMPARE_CHARS).collect();
    let now = crate::now_unix_ms();
    conn.execute(
        "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms, assigned_at_unix_ms, noise) \
         VALUES ('note', ?1, ?2, ?3, ?4, ?4, 1) ON CONFLICT(kind, ref_id) WHERE ref_id IS NOT NULL DO NOTHING",
        params![item_id, ts, title, now],
    )?;
    let (sid, old_ts, old_title, old_text): (i64, i64, String, Option<String>) = conn.query_row(
        "SELECT s.id, s.ts_unix_ms, s.title, x.text FROM topic_source s \
         LEFT JOIN topic_source_text x ON x.source_id = s.id WHERE s.kind = 'note' AND s.ref_id = ?1",
        [item_id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let changed = old_text.as_deref() != Some(text.as_str()) || old_title != title || old_ts != ts;
    if changed {
        conn.execute(
            "UPDATE topic_source SET ts_unix_ms = ?2, title = ?3, indexed_at_unix_ms = ?4 WHERE id = ?1",
            params![sid, ts, title, now],
        )?;
        conn.execute(
            "INSERT INTO topic_source_text (source_id, text) VALUES (?1, ?2) \
             ON CONFLICT(source_id) DO UPDATE SET text = excluded.text",
            params![sid, text],
        )?;
        conn.execute("DELETE FROM topic_source_vec WHERE rowid = ?1", [sid])?;
    }

    let roots = root_keys(conn)?;
    let mut topics = Vec::new();
    for (key, present) in links(conn, &note_id)? {
        let Some(root) = roots.get(&key).filter(|_| present) else { continue };
        topics.extend(
            conn.query_row(
                "SELECT COALESCE(t.merged_into, t.id) FROM topic_seed s JOIN topic t ON t.id = s.topic_id WHERE s.key = ?1",
                [root],
                |r| r.get::<_, i64>(0),
            )
            .optional()?,
        );
    }
    let ids = serde_json::to_string(&topics).map_err(crate::json_to_sql_error)?;
    conn.execute(
        "DELETE FROM topic_member WHERE source_id = ?1 AND topic_id NOT IN (SELECT value FROM json_each(?2))",
        params![sid, ids],
    )?;
    for topic in topics {
        conn.execute(
            "INSERT INTO topic_member (topic_id, source_id, origin, score) VALUES (?1, ?2, 'user', 1.0) \
             ON CONFLICT(topic_id, source_id) DO UPDATE SET origin = 'user' WHERE origin != 'user'",
            params![topic, sid],
        )?;
    }
    let has_vec = conn.query_row("SELECT 1 FROM topic_source_vec WHERE rowid = ?1", [sid], |_| Ok(())).optional()?.is_some();
    Ok(Some((sid, (!has_vec).then_some(text))))
}

/// The text after the title line, on one line.
fn preview(body: &str) -> String {
    let rest = body.lines().map(str::trim).skip_while(|l| l.is_empty()).skip(1);
    let mut out = String::new();
    for word in rest.flat_map(str::split_whitespace) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(word);
        if out.len() > PREVIEW_CHARS * 4 {
            break;
        }
    }
    match out.char_indices().nth(PREVIEW_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", out[..end].trim_end()),
        None => out,
    }
}

const SUMMARY_COLUMNS: &str = "id, body, created_ms, edited_ms, conflict_of";

fn summary(r: &rusqlite::Row<'_>) -> rusqlite::Result<NoteSummary> {
    let body: String = r.get(1)?;
    Ok(NoteSummary {
        id: r.get(0)?,
        title: note_title(&body),
        preview: preview(&body),
        created_ms: r.get(2)?,
        edited_ms: r.get(3)?,
        conflict_of: r.get(4)?,
        topic_keys: Vec::new(),
    })
}

/// Fills each note's `topic_keys`, in one read of the links.
fn add_topic_keys(store: &Store, notes: &mut [NoteSummary]) -> rusqlite::Result<()> {
    if notes.is_empty() {
        return Ok(());
    }
    let live = live_by_key(store)?;
    let ids = serde_json::to_string(&notes.iter().map(|n| &n.id).collect::<Vec<_>>()).map_err(crate::json_to_sql_error)?;
    let mut of: HashMap<String, Vec<String>> = HashMap::new();
    let mut stmt = store
        .conn
        .prepare("SELECT note_id, topic_key FROM note_topic WHERE present = 1 AND note_id IN (SELECT value FROM json_each(?1))")?;
    for row in stmt.query_map([ids], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (note, key) = row?;
        if let Some(t) = live.get(&key) {
            of.entry(note).or_default().push(t.key.clone());
        }
    }
    for n in notes {
        if let Some(mut keys) = of.remove(&n.id) {
            keys.sort();
            keys.dedup();
            n.topic_keys = keys;
        }
    }
    Ok(())
}

/// A topic name as two are compared: no capitals, no spaces.
fn same_name(name: &str) -> String {
    name.split_whitespace().collect::<String>().to_lowercase()
}

impl Store {
    /// Notes, newest edit first. `query`, when it has words, keeps the notes that hold all of them.
    pub fn list_notes(&self, query: Option<&str>, offset: usize, limit: usize) -> rusqlite::Result<Vec<NoteSummary>> {
        let terms: Vec<String> = query.unwrap_or_default().split_whitespace().map(str::to_lowercase).collect();
        let mut stmt = self
            .conn
            .prepare(&format!("SELECT {SUMMARY_COLUMNS} FROM note WHERE deleted = 0 ORDER BY edited_ms DESC, id"))?;
        // ponytail: reads each note to match it (SQLite folds only ASCII); use items_fts if notes run to thousands.
        let mut rows = stmt.query([])?;
        let (mut out, mut skip) = (Vec::new(), offset);
        while out.len() < limit {
            let Some(r) = rows.next()? else { break };
            if !terms.is_empty() {
                let body = r.get_ref(1)?.as_str()?.to_lowercase();
                if !terms.iter().all(|t| body.contains(t.as_str())) {
                    continue;
                }
            }
            if skip > 0 {
                skip -= 1;
                continue;
            }
            out.push(summary(r)?);
        }
        add_topic_keys(self, &mut out)?;
        Ok(out)
    }

    /// The note whose copy is `items` row `item_id` (what a citation holds).
    pub fn note_id_for_item(&self, item_id: i64) -> rusqlite::Result<Option<String>> {
        super::note_id_of_item(&self.conn, item_id)
    }

    pub fn file_note(&self, note_id: &str, topic_key: &str, now_ms: i64) -> Result<(), NoteError> {
        let tx = self.note_tx()?;
        require_note(&tx, note_id)?;
        let live = live_by_key(self)?;
        let topic = live.get(topic_key).ok_or(NoteError::UnknownTopic)?;
        // Already filed here under a key that was since merged: nothing to add.
        let filed = links(&tx, note_id)?.iter().any(|(k, present)| *present && live.get(k).is_some_and(|t| t.key == topic.key));
        if !filed {
            file_in(self, &tx, note_id, &topic.key, now_ms)?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn unfile_note(&self, note_id: &str, topic_key: &str, now_ms: i64) -> Result<(), NoteError> {
        let tx = self.note_tx()?;
        require_note(&tx, note_id)?;
        let roots = root_keys(&tx)?;
        let root = roots.get(topic_key).ok_or(NoteError::UnknownTopic)?;
        // Every link that stands for this topic, those made before a merge too.
        for (key, present) in links(&tx, note_id)? {
            if present && roots.get(&key) == Some(root) {
                set_link(self, &tx, note_id, &key, false, now_ms)?;
            }
        }
        refile(&tx, note_id)?;
        tx.commit()?;
        Ok(())
    }

    /// The note's live topics, following merges. A deleted topic is left out; its link stays stored.
    pub fn note_topics(&self, note_id: &str) -> Result<Vec<TopicRef>, NoteError> {
        require_note(&self.conn, note_id)?;
        let live = live_by_key(self)?;
        let mut out: Vec<TopicRef> = links(&self.conn, note_id)?
            .into_iter()
            .filter(|(_, present)| *present)
            .filter_map(|(k, _)| live.get(&k).cloned())
            .collect();
        out.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.topic_id.cmp(&b.topic_id)));
        out.dedup_by_key(|t| t.topic_id);
        Ok(out)
    }

    /// None: under 20 words, already filed, "Leave unfiled" chosen, or nothing close enough. A topic
    /// the note was taken out of is not offered again. Nothing leaves this computer: names are matched
    /// here and nearness comes from the local model.
    pub fn suggest_topic(&self, note_id: &str) -> Result<Option<TopicRef>, NoteError> {
        let note = self.get_note(note_id)?.ok_or(NoteError::NotFound)?;
        if note.body.split_whitespace().take(MIN_WORDS).count() < MIN_WORDS {
            return Ok(None);
        }
        let live = live_by_key(self)?;
        let links = links(&self.conn, note_id)?;
        if links.iter().any(|(k, present)| k == LEFT_UNFILED || (*present && live.contains_key(k))) {
            return Ok(None);
        }
        let refused: Vec<i64> = links.iter().filter(|(_, p)| !*p).filter_map(|(k, _)| Some(live.get(k)?.topic_id)).collect();
        let seeds: Vec<(i64, Vec<String>)> = live_seeds(&self.conn)?.into_iter().filter(|(id, _)| !refused.contains(id)).collect();
        if seeds.is_empty() {
            return Ok(None);
        }
        let named = alias_hits(&note.body, &seeds);
        // One topic named: no need to load the model.
        let pick = match named[..] {
            [only] => Some(only),
            _ => {
                let head: String = note.body.chars().take(COMPARE_CHARS).collect();
                let candidates: Vec<i64> = if named.is_empty() { seeds.iter().map(|s| s.0).collect() } else { named.clone() };
                let nearest = self.nearest_seed(&head, &candidates)?;
                match named.first() {
                    Some(&first) => Some(nearest.map_or(first, |n| n.0)),
                    None => nearest.filter(|n| n.1 >= SUGGEST_NEARNESS).map(|n| n.0),
                }
            }
        };
        Ok(match pick {
            Some(id) => self.live_topic_ref(id)?,
            None => None,
        })
    }

    /// The topic of `ids` whose name and aliases are nearest `text`, with its nearness. None without
    /// the model.
    fn nearest_seed(&self, text: &str, ids: &[i64]) -> rusqlite::Result<Option<(i64, f64)>> {
        let Ok(note) = self.embed_passage(text) else { return Ok(None) };
        let mut best: Option<(i64, f64)> = None;
        for &id in ids {
            let read = || {
                self.conn
                    .query_row("SELECT vec FROM topic_seed WHERE topic_id = ?1", [id], |r| r.get::<_, Option<Vec<u8>>>(0))
                    .optional()
                    .map(Option::flatten)
            };
            let mut blob = read()?;
            if blob.is_none() {
                // Made while the model was not there.
                self.refresh_seed_vec(id);
                blob = read()?;
            }
            let Some(seed) = blob.map(|b| unblob(&b)).filter(|v| v.len() == EMBEDDING_DIM) else { continue };
            let near = cos(&note, &seed);
            if best.is_none_or(|b| near > b.1) {
                best = Some((id, near));
            }
        }
        Ok(best)
    }

    pub fn leave_note_unfiled(&self, note_id: &str, now_ms: i64) -> Result<(), NoteError> {
        let tx = self.note_tx()?;
        require_note(&tx, note_id)?;
        let n = tx.execute(
            "INSERT OR IGNORE INTO note_topic (note_id, topic_key, present, updated_ms) VALUES (?1, ?2, 0, ?3)",
            params![note_id, LEFT_UNFILED, now_ms],
        )?;
        if n > 0 {
            self.queue_note_link(&tx, note_id, LEFT_UNFILED)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// One transaction. A name that exists (ignoring capitals and spaces) files under that topic, `existed` true.
    pub fn create_topic_and_file(&self, name: &str, note_id: &str, now_ms: i64) -> Result<FiledTopic, NoteError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(NoteError::EmptyName);
        }
        let tx = self.note_tx()?;
        require_note(&tx, note_id)?;
        let wanted = same_name(name);
        let mut named: Vec<TopicRef> =
            self.live_topic_refs()?.into_iter().map(|(t, _)| t).filter(|t| same_name(&t.name) == wanted).collect();
        // Two that differ only by spaces: the one typed exactly, if there is one.
        named.sort_by_key(|t| t.name.to_lowercase() != name.to_lowercase());
        let found = named.into_iter().next();
        let existed = found.is_some();
        let (topic, made) = match found {
            Some(topic) => (topic, None),
            None => {
                let id = self.insert_seed_topic(&tx, name, &[], None)?;
                let topic = self.live_topic_ref(id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                (topic, Some(id))
            }
        };
        #[cfg(test)]
        if FAIL_AFTER_TOPIC.with(|f| f.get()) {
            return Err(NoteError::Db(rusqlite::Error::InvalidQuery));
        }
        file_in(self, &tx, note_id, &topic.key, now_ms)?;
        tx.commit()?;
        if let Some(id) = made {
            self.refresh_seed_vec(id);
        }
        Ok(FiledTopic { topic, existed })
    }

    /// Newest edit first, and the total.
    pub fn topic_notes(&self, topic_id: i64, limit: usize) -> Result<(Vec<NoteSummary>, i64), NoteError> {
        let key = self.topic_key(topic_id)?.ok_or(NoteError::UnknownTopic)?;
        // A deleted topic has no notes to show, though the links are kept.
        let live = live_by_key(self)?;
        let topic = live.get(&key).ok_or(NoteError::UnknownTopic)?;
        Ok(self.notes_of_topic(&topic.key, limit)?)
    }

    /// [`Store::topic_notes`] by the live topic's key.
    pub(crate) fn notes_of_topic(&self, key: &str, limit: usize) -> rusqlite::Result<(Vec<NoteSummary>, i64)> {
        let keys = serde_json::to_string(&crate::client_forget::merge_chain(&self.conn, key)?).map_err(crate::json_to_sql_error)?;
        const FILED: &str = "FROM note WHERE deleted = 0 AND id IN \
             (SELECT note_id FROM note_topic WHERE present = 1 AND topic_key IN (SELECT value FROM json_each(?1)))";
        let total: i64 = self.conn.query_row(&format!("SELECT COUNT(*) {FILED}"), [&keys], |r| r.get(0))?;
        let mut notes: Vec<NoteSummary> = self
            .conn
            .prepare(&format!("SELECT {SUMMARY_COLUMNS} {FILED} ORDER BY edited_ms DESC, id LIMIT ?2"))?
            .query_map(params![keys, i64::try_from(limit).unwrap_or(i64::MAX)], summary)?
            .collect::<rusqlite::Result<_>>()?;
        add_topic_keys(self, &mut notes)?;
        Ok((notes, total))
    }
}

#[cfg(test)]
#[path = "filing_tests.rs"]
mod tests;
