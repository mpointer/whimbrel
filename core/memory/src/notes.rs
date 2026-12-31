//! Notes the person writes without a recording (issue 1402), on one computer.
//!
//! `note` holds what was typed (line ends stored as `\n`). Each save also writes the note's one `items` row (kind
//! [`NOTE_KIND`]), so search, embeddings and client exclusion read it as they read every other item. That
//! row is a copy: it is updated in place (saved citations hold its id), it carries no sync number, and
//! secrets are redacted in it, never in `note`. A save is one transaction, so there is never a note
//! without its copy or a copy without its note.
//!
//! No function here logs, and no error or `Debug` output holds a note's text.

use std::collections::BTreeMap;
use std::fmt;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use crate::Store;

mod filing;
mod sync;
#[cfg(test)]
mod sync_tests;
pub(crate) use filing::sync_note_source;
pub(crate) use sync::{deleted_notes_only_under, purge_note};
pub use sync::{
    take_changed_note_ids, DeleteOutcome, NotePurgedRow, NoteRow, NoteTopicRow, SavedFrom, NOTE_SEND_DELAY_MS,
    OUTBOX_ROW_TYPE_NOTE, OUTBOX_ROW_TYPE_NOTE_PURGED, OUTBOX_ROW_TYPE_NOTE_TOPIC,
};
pub use filing::{FiledTopic, NoteSummary};

/// The `items.kind` of every note's copy.
pub const NOTE_KIND: &str = "note";
/// The `items.source` of every note's copy.
pub const NOTE_SOURCE: &str = "whimbrel.note";
/// The longest note, in [`note_chars`].
pub const MAX_NOTE_CHARS: usize = 100_000;
/// The longest title taken from a first line, in characters.
const TITLE_CHARS: usize = 200;

/// A note's length as the limit counts it: Unicode scalar values. The apps ask core (or count the same
/// unit: `[...text].length` in TypeScript, `unicodeScalars.count` in Swift), because the native lengths
/// of the two languages differ from it and from each other.
pub fn note_chars(body: &str) -> usize {
    body.chars().count()
}

/// The first line with something in it, trimmed and cut: what the apps show as the title.
pub fn note_title(body: &str) -> String {
    let line = body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    match line.char_indices().nth(TITLE_CHARS) {
        Some((end, _)) => format!("{}\u{2026}", line[..end].trim_end()),
        None => line.to_string(),
    }
}

/// How many edits each device has made to a note, by device id.
pub type NoteVersion = BTreeMap<String, u64>;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub id: String,
    pub body: String,
    pub created_ms: i64,
    pub edited_ms: i64,
    pub author_device_id: String,
    pub version: NoteVersion,
    /// The note this one is the other copy of, after two computers edited it at once.
    pub conflict_of: Option<String>,
}

/// Never prints the text.
impl fmt::Debug for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Note").field("id", &self.id).field("chars", &note_chars(&self.body)).field("edited_ms", &self.edited_ms).finish_non_exhaustive()
    }
}

/// A note's copy as search, Ask and the exports read it. `id` is its `items.id`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteHit {
    pub id: i64,
    pub note_id: String,
    pub title: String,
    /// The text, with secrets redacted.
    pub text: String,
    /// When it was last edited.
    pub ts_unix_ms: i64,
}

/// Never prints the title or the text.
impl fmt::Debug for NoteHit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NoteHit").field("id", &self.id).field("ts_unix_ms", &self.ts_unix_ms).finish_non_exhaustive()
    }
}

/// One line of `notes.jsonl`: the text as typed.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct NoteExportRow {
    /// Its `items.id`: the page cursor, not exported.
    #[serde(skip)]
    pub row_id: i64,
    pub id: String,
    pub created_unix_ms: i64,
    pub edited_unix_ms: i64,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveOutcome {
    Saved,
    /// The text is what is stored: nothing was written.
    Unchanged,
}

#[derive(Debug)]
pub enum NoteError {
    /// Nothing but white space. What is stored stays; the app offers to delete the note.
    Empty,
    /// Over [`MAX_NOTE_CHARS`]. Nothing is cut and nothing is written.
    TooLong { chars: usize },
    /// No such note, or it was deleted.
    NotFound,
    /// The caller gave no device id. Two computers sharing a stand-in id would count each other's edits
    /// as their own, and one text would silently replace the other.
    NoDevice,
    /// No live topic has that key.
    UnknownTopic,
    /// A new topic needs a name.
    EmptyName,
    Db(rusqlite::Error),
}

impl fmt::Display for NoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            NoteError::Empty => f.write_str("the note is empty"),
            NoteError::TooLong { chars } => write!(f, "the note is too long ({chars} of {MAX_NOTE_CHARS} characters)"),
            NoteError::NotFound => f.write_str("no such note"),
            NoteError::NoDevice => f.write_str("no device id"),
            NoteError::UnknownTopic => f.write_str("no such topic"),
            NoteError::EmptyName => f.write_str("a topic needs a name"),
            NoteError::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for NoteError {}

impl From<rusqlite::Error> for NoteError {
    fn from(e: rusqlite::Error) -> Self {
        NoteError::Db(e)
    }
}

/// Whether the apps show notes. The one switch both computers and the phones read: false in every release until notes are
/// finished everywhere, so no release shows them on one system only. A debug build turns them on with `WHIMBREL_NOTES=1`.
/// It hides the screens, Claude's note tools, and notes in the Obsidian folder and the exports; the calls here work either way.
pub fn notes_enabled() -> bool {
    enabled_with(crate::DEV_SWITCHES, std::env::var("WHIMBREL_NOTES").ok().as_deref())
}

const RELEASED: bool = false;

fn enabled_with(debug: bool, var: Option<&str>) -> bool {
    RELEASED || (debug && var == Some("1"))
}

/// `body` as it is stored: `\n` line ends, so one text is one text on every system, and no NUL, which would cut it short in
/// a C string. Nothing is trimmed.
fn stored_text(body: &str) -> String {
    body.replace("\r\n", "\n").replace('\0', "")
}

pub(crate) fn ensure_note_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS note (
            id TEXT PRIMARY KEY,
            body TEXT NOT NULL,
            created_ms INTEGER NOT NULL,
            edited_ms INTEGER NOT NULL,
            author_device_id TEXT NOT NULL,
            version TEXT NOT NULL,
            conflict_of TEXT,
            deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_note_edited ON note(deleted, edited_ms);
        CREATE TABLE IF NOT EXISTS note_topic (
            note_id TEXT NOT NULL,
            topic_key TEXT NOT NULL,
            present INTEGER NOT NULL,
            updated_ms INTEGER NOT NULL,
            PRIMARY KEY (note_id, topic_key)
        );
        CREATE INDEX IF NOT EXISTS idx_note_topic_key ON note_topic(topic_key);",
    )?;
    sync::ensure_tables(conn)
}

#[cfg(test)]
thread_local! {
    /// Fails a save between the note and its copy.
    static FAIL_BEFORE_MIRROR: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn fail_before_mirror() -> Result<(), NoteError> {
    match FAIL_BEFORE_MIRROR.with(|f| f.get()) {
        true => Err(NoteError::Db(rusqlite::Error::InvalidQuery)),
        false => Ok(()),
    }
}

fn check(body: &str, device_id: &str) -> Result<(), NoteError> {
    if body.trim().is_empty() {
        return Err(NoteError::Empty);
    }
    let chars = note_chars(body);
    if chars > MAX_NOTE_CHARS {
        return Err(NoteError::TooLong { chars });
    }
    check_device(device_id)
}

fn check_device(device_id: &str) -> Result<(), NoteError> {
    let device = device_id.trim();
    if device.is_empty() || device == crate::mcp_items::LOCAL_DEVICE_ID {
        return Err(NoteError::NoDevice);
    }
    Ok(())
}

fn new_note_id() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::rngs::OsRng.fill_bytes(&mut b);
    hex::encode(b)
}

const NOTE_COLUMNS: &str = "id, body, created_ms, edited_ms, author_device_id, version, conflict_of";

fn note_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<Note> {
    let version: String = r.get(5)?;
    Ok(Note {
        id: r.get(0)?,
        body: r.get(1)?,
        created_ms: r.get(2)?,
        edited_ms: r.get(3)?,
        author_device_id: r.get(4)?,
        // An unreadable version is an error, not "no edits": an edit counted from zero would lose to an older one.
        version: serde_json::from_str(&version).map_err(crate::json_to_sql_error)?,
        conflict_of: r.get(6)?,
    })
}

/// Writes the one `items` row of note `id`, in place when it exists. The only writer of rows of this kind.
fn write_mirror(tx: &Connection, id: &str, body: &str, edited_ms: i64, device_id: &str) -> rusqlite::Result<()> {
    let text = crate::redact::redact_secrets(body);
    tx.execute(
        "INSERT INTO items (device_id, kind, source, ts_unix_ms, title, body_text, external_id) \
         VALUES (?1, 'note', ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT(kind, source, external_id) WHERE external_id IS NOT NULL DO UPDATE SET \
            device_id = excluded.device_id, ts_unix_ms = excluded.ts_unix_ms, title = excluded.title, body_text = excluded.body_text",
        params![device_id, NOTE_SOURCE, edited_ms, note_title(&text), text, id],
    )?;
    Store::ensure_reindex_sweep_job_seeded(tx)
}

fn drop_mirror(tx: &Connection, id: &str) -> rusqlite::Result<()> {
    tx.execute("DELETE FROM items WHERE kind = 'note' AND source = ?1 AND external_id = ?2", params![NOTE_SOURCE, id])?;
    Ok(())
}

pub(crate) fn note_id_of_item(conn: &Connection, item_id: i64) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT external_id FROM items WHERE id = ?1 AND kind = 'note'", [item_id], |r| r.get(0)).optional()
}

const HIT_SELECT: &str = "SELECT id, external_id, coalesce(title, ''), body_text, ts_unix_ms FROM items WHERE kind = 'note'";

fn hit_row(r: &rusqlite::Row<'_>) -> rusqlite::Result<NoteHit> {
    Ok(NoteHit { id: r.get(0)?, note_id: r.get(1)?, title: r.get(2)?, text: r.get(3)?, ts_unix_ms: r.get(4)? })
}

impl Store {
    fn note_tx(&self) -> rusqlite::Result<Transaction<'_>> {
        Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)
    }

    /// Stores a new note and returns it. `device_id` is this computer's own id.
    pub fn create_note(&self, body: &str, device_id: &str, now_ms: i64) -> Result<Note, NoteError> {
        let body = stored_text(body);
        let body = body.as_str();
        check(body, device_id)?;
        let writer = self.note_writer(device_id)?;
        let note = Note {
            id: new_note_id(),
            body: body.to_string(),
            created_ms: now_ms,
            edited_ms: now_ms,
            author_device_id: device_id.to_string(),
            version: NoteVersion::from([(writer, 1)]),
            conflict_of: None,
        };
        let version = serde_json::to_string(&note.version).map_err(crate::json_to_sql_error)?;
        let tx = self.note_tx()?;
        tx.execute(
            "INSERT INTO note (id, body, created_ms, edited_ms, author_device_id, version) VALUES (?1, ?2, ?3, ?3, ?4, ?5)",
            params![note.id, note.body, now_ms, device_id, version],
        )?;
        #[cfg(test)]
        fail_before_mirror()?;
        write_mirror(&tx, &note.id, body, now_ms, device_id)?;
        self.queue_note(&tx, &note.id, NOTE_SEND_DELAY_MS)?;
        tx.commit()?;
        Ok(note)
    }

    /// Stores `body` as note `id`'s text, over whatever is stored. Text that is already stored writes nothing.
    /// Only for a caller that holds no loaded text (tools, tests): it cannot tell that another computer changed
    /// the note meanwhile. An editor uses [`Store::save_note_from`].
    pub fn save_note(&self, id: &str, body: &str, device_id: &str, now_ms: i64) -> Result<SaveOutcome, NoteError> {
        self.write_note(id, body, device_id, now_ms, false)
    }

    /// Undoes [`Store::delete_note`]: puts `body` (what it returned) back under the same id, as a newer edit.
    pub fn restore_note(&self, id: &str, body: &str, device_id: &str, now_ms: i64) -> Result<SaveOutcome, NoteError> {
        self.write_note(id, body, device_id, now_ms, true)
    }

    fn write_note(&self, id: &str, body: &str, device_id: &str, now_ms: i64, deleted: bool) -> Result<SaveOutcome, NoteError> {
        let body = stored_text(body);
        let body = body.as_str();
        check(body, device_id)?;
        let tx = self.note_tx()?;
        let note = read_note(&tx, id, deleted)?.ok_or(NoteError::NotFound)?;
        if !deleted && note.body == body {
            return Ok(SaveOutcome::Unchanged);
        }
        self.write_text(&tx, note, body, device_id, now_ms)?;
        tx.commit()?;
        Ok(SaveOutcome::Saved)
    }

    /// Note `id`, unless it was deleted.
    pub fn get_note(&self, id: &str) -> rusqlite::Result<Option<Note>> {
        read_note(&self.conn, id, false)
    }

    /// Deletes note `id` and returns it, for Undo ([`Store::restore_note`]). Its row stays with no text and one more edit
    /// counted, and its topic links stay, so an undone delete is filed as before.
    pub fn delete_note(&self, id: &str, device_id: &str, now_ms: i64) -> Result<Note, NoteError> {
        let tx = self.note_tx()?;
        let note = read_note(&tx, id, false)?.ok_or(NoteError::NotFound)?;
        check_device(device_id)?;
        self.delete_in(&tx, &note, device_id, now_ms)?;
        tx.commit()?;
        Ok(note)
    }

    /// Whether note `id` was deleted, here or for good. False for a note this library never held.
    pub fn note_was_deleted(&self, id: &str) -> rusqlite::Result<bool> {
        Ok(self.note_was_purged(id)? || read_note(&self.conn, id, true)?.is_some())
    }

    /// The copy of a note by its `items` id, as a prompt would carry it.
    pub fn note_hit(&self, item_id: i64) -> rusqlite::Result<Option<NoteHit>> {
        self.conn.query_row(&format!("{HIT_SELECT} AND id = ?1"), [item_id], hit_row).optional()
    }

    /// Notes last edited in `[start, end)`, newest first.
    pub fn notes_in_window(&self, start_unix_ms: i64, end_unix_ms: i64, limit: usize) -> rusqlite::Result<Vec<NoteHit>> {
        self.conn
            .prepare(&format!("{HIT_SELECT} AND ts_unix_ms >= ?1 AND ts_unix_ms < ?2 ORDER BY ts_unix_ms DESC, id DESC LIMIT ?3"))?
            .query_map(params![start_unix_ms, end_unix_ms, i64::try_from(limit).unwrap_or(i64::MAX)], hit_row)?
            .collect()
    }

    /// The notes filed under topic `key` or a topic merged into it: `(items.id, last edit, the name of another live topic it is
    /// also filed under)`.
    pub fn notes_filed_under(&self, key: &str) -> rusqlite::Result<Vec<(i64, i64, Option<String>)>> {
        let keys = serde_json::to_string(&crate::client_forget::merge_chain(&self.conn, key)?).map_err(crate::json_to_sql_error)?;
        self.conn
            .prepare(
                "SELECT i.id, i.ts_unix_ms, (SELECT t.name FROM note_topic o JOIN topic_seed s ON s.key = o.topic_key AND s.deleted = 0 \
                     JOIN topic t ON t.id = s.topic_id \
                     WHERE o.note_id = i.external_id AND o.present = 1 AND o.topic_key NOT IN (SELECT value FROM json_each(?1)) \
                     ORDER BY o.topic_key LIMIT 1) \
                 FROM items i WHERE i.kind = 'note' AND i.external_id IN \
                     (SELECT note_id FROM note_topic WHERE present = 1 AND topic_key IN (SELECT value FROM json_each(?1))) \
                 ORDER BY i.ts_unix_ms DESC, i.id DESC",
            )?
            .query_map([keys], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
            .collect()
    }

    /// Notes after `items` id `after`, for the exports, with the text as typed.
    pub fn export_notes_page(&self, after: i64, limit: usize) -> rusqlite::Result<Vec<NoteExportRow>> {
        self.export_notes("i.id > ?1 ORDER BY i.id LIMIT ?2", params![after, i64::try_from(limit).unwrap_or(i64::MAX)])
    }

    /// The export line of the note whose copy is `items` row `item_id`.
    pub fn export_note_row(&self, item_id: i64) -> rusqlite::Result<Option<NoteExportRow>> {
        Ok(self.export_notes("i.id = ?1", params![item_id])?.pop())
    }

    fn export_notes(&self, tail: &str, p: &[&dyn rusqlite::ToSql]) -> rusqlite::Result<Vec<NoteExportRow>> {
        self.conn
            .prepare(&format!(
                "SELECT i.id, n.id, n.created_ms, n.edited_ms, n.body FROM items i JOIN note n ON n.id = i.external_id \
                 WHERE i.kind = 'note' AND n.deleted = 0 AND {tail}"
            ))?
            .query_map(p, |r| {
                Ok(NoteExportRow { row_id: r.get(0)?, id: r.get(1)?, created_unix_ms: r.get(2)?, edited_unix_ms: r.get(3)?, text: r.get(4)? })
            })?
            .collect()
    }
}

fn read_note(conn: &Connection, id: &str, deleted: bool) -> rusqlite::Result<Option<Note>> {
    conn.query_row(&format!("SELECT {NOTE_COLUMNS} FROM note WHERE id = ?1 AND deleted = ?2"), params![id, deleted], note_row).optional()
}

#[cfg(test)]
mod tests {
    use super::*;

    const DEV: &str = "pc-1";

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let s = Store::open(&dir.path().join("n.sqlite"), dir.path()).unwrap();
        (dir, s)
    }

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn item_id(s: &Store, note: &str) -> i64 {
        s.conn.query_row("SELECT id FROM items WHERE kind = 'note' AND external_id = ?1", [note], |r| r.get(0)).unwrap()
    }

    #[test]
    fn a_note_and_its_copy_are_saved_together_and_the_copy_keeps_its_id() {
        let (_d, s) = store();
        let n = s.create_note("\n  Planning the offsite  \nVenue near the airport", DEV, 1_000).unwrap();
        assert_eq!(s.get_note(&n.id).unwrap().unwrap(), n);
        assert_eq!(n.version, NoteVersion::from([(s.note_writer(DEV).unwrap(), 1)]), "counted per device and library");
        let id = item_id(&s, &n.id);
        let hit = s.note_hit(id).unwrap().unwrap();
        assert_eq!((hit.title.as_str(), hit.text.as_str(), hit.ts_unix_ms), ("Planning the offsite", n.body.as_str(), 1_000));

        assert_eq!(s.save_note(&n.id, "Budget for the offsite", DEV, 2_000).unwrap(), SaveOutcome::Saved);
        assert_eq!(item_id(&s, &n.id), id, "saved answers cite the copy by this id");
        assert_eq!(s.note_hit(id).unwrap().unwrap().ts_unix_ms, 2_000);
        assert_eq!(s.search_notes("venue", false, 5).unwrap(), vec![], "the old words are gone from search");
        assert_eq!(s.search_notes("budget", false, 5).unwrap().len(), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM jobs WHERE job_type = 'reindex_sweep' AND status = 'pending'"), 1);
    }

    #[test]
    fn a_failure_between_the_note_and_its_copy_writes_neither() {
        let (_d, s) = store();
        let n = s.create_note("first text", DEV, 1_000).unwrap();
        FAIL_BEFORE_MIRROR.with(|f| f.set(true));
        assert!(s.create_note("never stored", DEV, 2_000).is_err());
        assert!(s.save_note(&n.id, "second text", DEV, 2_000).is_err());
        FAIL_BEFORE_MIRROR.with(|f| f.set(false));
        assert_eq!(s.get_note(&n.id).unwrap().unwrap(), n);
        assert_eq!(s.note_hit(item_id(&s, &n.id)).unwrap().unwrap().text, "first text");
        assert_eq!(count(&s, "SELECT COUNT(*) FROM note"), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM items"), 1);
        assert_eq!(s.save_note(&n.id, "second text", DEV, 3_000).unwrap(), SaveOutcome::Saved, "and the store still saves");
    }

    #[test]
    fn unchanged_text_writes_nothing() {
        let (_d, s) = store();
        let n = s.create_note("same", DEV, 1_000).unwrap();
        let before = s.conn.total_changes();
        assert_eq!(s.save_note(&n.id, "same", DEV, 9_000).unwrap(), SaveOutcome::Unchanged);
        assert_eq!(s.conn.total_changes(), before);
        assert_eq!(s.get_note(&n.id).unwrap().unwrap(), n);
    }

    #[test]
    fn line_ends_are_stored_one_way_and_nothing_is_trimmed() {
        let (_d, s) = store();
        let n = s.create_note("  a\r\nb\0c \n", DEV, 1).unwrap();
        assert_eq!(n.body, "  a\nbc \n");
        assert_eq!(s.get_note(&n.id).unwrap().unwrap(), n);
        assert_eq!(s.save_note(&n.id, "  a\r\nbc \r\n", DEV, 2).unwrap(), SaveOutcome::Unchanged);
        assert!(matches!(s.create_note("\0 \r\n", DEV, 1), Err(NoteError::Empty)));
    }

    #[test]
    fn notes_are_hidden_in_a_release_whatever_the_variable_says() {
        assert!(!enabled_with(false, Some("1")) && !enabled_with(false, None));
        assert!(enabled_with(true, Some("1")));
        assert!(!enabled_with(true, None) && !enabled_with(true, Some("0")));
    }

    #[test]
    fn an_empty_note_is_never_stored_and_never_replaces_text() {
        let (_d, s) = store();
        assert!(matches!(s.create_note(" \n\t", DEV, 1), Err(NoteError::Empty)));
        let n = s.create_note("keep me", DEV, 1).unwrap();
        assert!(matches!(s.save_note(&n.id, "", DEV, 2), Err(NoteError::Empty)));
        assert_eq!(s.get_note(&n.id).unwrap().unwrap().body, "keep me");
    }

    #[test]
    fn the_limit_counts_characters_not_bytes_and_nothing_is_cut() {
        let (_d, s) = store();
        // One character, four bytes, two UTF-16 units.
        let of = |n: usize| "\u{1F600}".repeat(n);
        for n in [MAX_NOTE_CHARS - 1, MAX_NOTE_CHARS] {
            let note = s.create_note(&of(n), DEV, 1).unwrap();
            assert_eq!(note_chars(&s.get_note(&note.id).unwrap().unwrap().body), n);
        }
        assert!(matches!(s.create_note(&of(MAX_NOTE_CHARS + 1), DEV, 1), Err(NoteError::TooLong { chars }) if chars == MAX_NOTE_CHARS + 1));
        assert_eq!(count(&s, "SELECT COUNT(*) FROM note"), 2);
        // A Windows line break counts as one: this is exactly the limit once stored.
        let lines = format!("{}\r\nb", "a".repeat(MAX_NOTE_CHARS - 2));
        assert_eq!(note_chars(&s.create_note(&lines, DEV, 1).unwrap().body), MAX_NOTE_CHARS);
    }

    #[test]
    fn each_device_counts_its_own_edits_and_a_stand_in_id_is_refused() {
        let (_d, s) = store();
        let n = s.create_note("a", DEV, 5_000).unwrap();
        s.save_note(&n.id, "b", "mac-1", 6_000).unwrap();
        // The clock was set back: the edit is still the newest.
        s.save_note(&n.id, "c", DEV, 10).unwrap();
        let got = s.get_note(&n.id).unwrap().unwrap();
        let writer = |d: &str| s.note_writer(d).unwrap();
        assert_eq!(got.version, NoteVersion::from([(writer(DEV), 2), (writer("mac-1"), 1)]));
        assert_eq!((got.edited_ms, got.author_device_id.as_str()), (6_001, DEV), "after the last edit");
        for bad in ["", "  ", crate::mcp_items::LOCAL_DEVICE_ID] {
            assert!(matches!(s.create_note("x", bad, 1), Err(NoteError::NoDevice)));
            assert!(matches!(s.save_note(&n.id, "x", bad, 1), Err(NoteError::NoDevice)));
            assert!(matches!(s.delete_note(&n.id, bad, 1), Err(NoteError::NoDevice)));
        }
    }

    #[test]
    fn delete_leaves_no_text_and_undo_brings_it_back() {
        let (_d, s) = store();
        let n = s.create_note("secret plans", DEV, 1_000).unwrap();
        s.conn.execute("INSERT INTO note_topic VALUES (?1, 'k', 1, 1)", [&n.id]).unwrap();
        let gone = s.delete_note(&n.id, DEV, 2_000).unwrap();
        assert_eq!(gone.body, "secret plans");
        assert!(s.get_note(&n.id).unwrap().is_none() && s.list_notes(None, 0, 10).unwrap().is_empty());
        assert_eq!(count(&s, "SELECT COUNT(*) FROM items"), 0);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM note WHERE body = '' AND deleted = 1"), 1);
        // A late autosave does not bring a deleted note back; only Undo does.
        assert!(matches!(s.save_note(&n.id, "late", DEV, 3_000), Err(NoteError::NotFound)));
        s.restore_note(&n.id, &gone.body, DEV, 3_000).unwrap();
        let back = s.get_note(&n.id).unwrap().unwrap();
        assert_eq!((back.body.as_str(), back.version[&s.note_writer(DEV).unwrap()]), ("secret plans", 3));
        assert_eq!(s.search_notes("plans", false, 5).unwrap().len(), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM note_topic"), 1);
    }

    #[test]
    fn a_client_delete_takes_the_note_and_not_only_its_copy() {
        let (_d, s) = store();
        let n = s.create_note("about them", DEV, 1).unwrap();
        s.conn.execute("INSERT INTO note_topic VALUES (?1, 'k', 1, 1)", [&n.id]).unwrap();
        let id = item_id(&s, &n.id).to_string();
        let kind = crate::ClientItemKind::Note;
        assert!(s.client_item_exists(Some(kind), &id).unwrap());
        assert_eq!(s.delete_client_item(kind, &id).unwrap(), Some(crate::client_forget::TombstoneOutcome::LocalOnly));
        for t in ["note", "note_topic", "items"] {
            assert_eq!(count(&s, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t}");
        }
        assert!(crate::client_forget::is_forgotten(&s.conn, "note", &n.id).unwrap());
        assert_eq!(count(&s, "SELECT COUNT(*) FROM sync_outbox"), 0, "nothing is queued without a device id");
        assert!(!s.client_item_exists(Some(kind), &id).unwrap());
    }

    /// A library from a build before notes gets the tables, and the triggers that keep an excluded client's notes out.
    #[test]
    fn an_older_library_gains_notes_on_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("n.sqlite");
        let open = || Store::open(&path, dir.path()).unwrap();
        let triggers = |s: &Store| count(s, "SELECT COUNT(*) FROM sqlite_master WHERE type = 'trigger' AND tbl_name = 'note_topic'");
        let s = open();
        let expected = triggers(&s);
        assert!(expected > 0);
        s.conn.execute_batch("DROP TABLE note; DROP TABLE note_topic; PRAGMA user_version = 12345;").unwrap();
        assert_eq!(triggers(&s), 0);
        drop(s);
        let s = open();
        assert_eq!(triggers(&s), expected);
        s.create_note("works", DEV, 1).unwrap();
    }

    #[test]
    fn undo_cannot_bring_back_a_note_whose_client_was_deleted() {
        let (_d, s) = store();
        let a = s.create_seed_topic("Acme", &[], None).unwrap();
        let n = s.create_note("about them", DEV, 1).unwrap();
        s.conn.execute("INSERT INTO note_topic VALUES (?1, ?2, 1, 1)", [&n.id, &a.key]).unwrap();
        let gone = s.delete_note(&n.id, DEV, 2).unwrap();
        crate::client_forget::purge_seed_tx(&s.conn, &a.key, 3).unwrap();
        assert!(matches!(s.restore_note(&n.id, &gone.body, DEV, 3), Err(NoteError::NotFound)));
        assert_eq!(count(&s, "SELECT COUNT(*) FROM note"), 0);
    }

    #[test]
    fn the_copy_hides_secrets_and_the_note_keeps_them() {
        let (_d, s) = store();
        let secret = concat!("sk-ant-", "api03-AbCdEfGhIjKlMnOpQrStUvWxYz0123456789AbCdEfGh");
        let body = format!("key for the printer\n{secret}");
        let n = s.create_note(&body, DEV, 1).unwrap();
        assert_eq!(s.get_note(&n.id).unwrap().unwrap().body, body);
        assert!(!s.note_hit(item_id(&s, &n.id)).unwrap().unwrap().text.contains(secret));
        assert_eq!(s.save_note(&n.id, &body, DEV, 2).unwrap(), SaveOutcome::Unchanged, "compared with what was typed");
    }

    #[test]
    fn library_search_lists_and_finds_notes() {
        use crate::find::{FindFilter, FindOrder};
        let (_d, s) = store();
        let n = s.create_note("Wigeon trip\nferry at nine", DEV, 5_000).unwrap();
        let of = |q: &str, f: &FindFilter| s.find(q, f, FindOrder::Rank, 0, 10).unwrap();
        let dates = FindFilter { start_unix_ms: Some(1), end_unix_ms: Some(9_000), ..Default::default() };
        for page in [of("ferry", &Default::default()), of("ferry", &dates), of("", &dates)] {
            let card = page.results.iter().find(|c| c.kind == "note").expect("the note is found");
            assert_eq!((card.title.as_str(), card.note_id.as_deref(), card.ts_unix_ms), ("Wigeon trip", Some(n.id.as_str()), Some(5_000)));
        }
        let app = FindFilter { app_bundle_id: Some("com.apple.Safari".into()), ..Default::default() };
        assert!(of("ferry", &app).results.is_empty(), "a note has no app");
        let later = FindFilter { start_unix_ms: Some(6_000), ..Default::default() };
        assert!(of("ferry", &later).results.is_empty());
    }

    #[test]
    fn the_items_sync_neither_sends_nor_takes_a_note() {
        let (_d, s) = store();
        s.set_own_device_id(DEV);
        s.create_note("mine", DEV, 1).unwrap();
        assert_eq!(count(&s, "SELECT COUNT(*) FROM items WHERE local_seq IS NOT NULL"), 0);
        assert!(s.unpushed_item_rows(DEV, 0).unwrap().is_empty() && s.unpushed_item_rows_unowned(DEV, 0).unwrap().is_empty());
        let peer = crate::AppliedItem {
            kind: NOTE_KIND.into(),
            source: Some(NOTE_SOURCE.into()),
            ts_unix_ms: 1,
            actors: None,
            title: None,
            body_text: "theirs".into(),
            refs: None,
            flags: None,
            hash: None,
            external_id: Some("x".into()),
            app_bundle_id: None,
            url: None,
        };
        assert!(s.apply_synced_item("mac-1", 1, None, &peer).is_err());
    }

    #[test]
    fn retention_at_its_shortest_keeps_notes() {
        let (_d, s) = store();
        let n = s.create_note("kept for years", DEV, 1).unwrap();
        let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: Some(1), conversation_days: Some(1) };
        s.apply_retention(&policy, 400 * 24 * 60 * 60 * 1000).unwrap();
        assert!(s.get_note(&n.id).unwrap().is_some());
        assert_eq!(s.search_notes("years", false, 5).unwrap().len(), 1);
    }

    #[test]
    fn debug_and_errors_never_hold_the_text() {
        let (_d, s) = store();
        let n = s.create_note("quokkasecret", DEV, 1).unwrap();
        let hit = s.note_hit(item_id(&s, &n.id)).unwrap().unwrap();
        assert!(!format!("{n:?} {hit:?}").contains("quokkasecret"));
        let long = "quokkasecret ".repeat(MAX_NOTE_CHARS);
        let e = s.create_note(&long, DEV, 1).unwrap_err();
        assert!(!format!("{e} {e:?}").contains("quokkasecret"));
    }
}
