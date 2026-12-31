//! Notes across computers (issue 1402, task 3): the rows, how two versions are joined, purges, and what
//! is queued to be sent. The rules are in the plan's Task 3 design note.
//!
//! The one rule: a text is dropped only when the write that replaces it had seen it. Otherwise it is kept
//! as a conflict copy. Nothing here logs, and no error or `Debug` output holds a note's text.

use std::collections::BTreeSet;
use std::fmt;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{check, check_device, drop_mirror, read_note, stored_text, write_mirror, Note, NoteError, NoteVersion, NOTE_SOURCE};
use crate::client_forget::{is_forgotten, record_forgotten, take_delivered, FORGOTTEN_SEED_KIND};
use crate::sync_outbox::{enqueue_outbox_tx, NewOutboxOperation, OutboxOperationKind};
use crate::{ClaimedOutboxOperation, Store};

pub const OUTBOX_ROW_TYPE_NOTE: &str = "note";
pub const OUTBOX_ROW_TYPE_NOTE_TOPIC: &str = "note_topic";
pub const OUTBOX_ROW_TYPE_NOTE_PURGED: &str = "note_purged";
/// The `forgotten_client_item` kind of a purged note.
const FORGOTTEN_NOTE_KIND: &str = "note";

/// How long after a save a note waits to be sent: typing that goes on replaces the waiting row.
pub const NOTE_SEND_DELAY_MS: i64 = 10_000;

/// kv: `{"own": device id, "peers": [...]}` while the gate is open; absent while it is closed.
const GATE_KEY: &str = "notes_sync:state";
/// kv: this computer's device id, as the last round knew it (a purge is queued while the gate is closed).
const OWN_KEY: &str = "notes_sync:own";
/// kv: the devices holding notes back (a JSON list of ids).
const WAITING_KEY: &str = "notes_sync:waiting";
/// kv: a topic arrived, so notes filed under it may have a new membership.
const REFILE_KEY: &str = "notes_sync:refile";

/// The `note` row as it is sent and joined.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteRow {
    pub id: String,
    pub body: String,
    pub created_ms: i64,
    pub edited_ms: i64,
    pub author_device_id: String,
    /// Every edit this version knows of.
    pub version: NoteVersion,
    /// The version at which `body` was written: what its writer had seen.
    #[serde(default)]
    pub text_version: NoteVersion,
    #[serde(default)]
    pub conflict_of: Option<String>,
    #[serde(default)]
    pub deleted: bool,
}

/// Never prints the text.
impl fmt::Debug for NoteRow {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("NoteRow")
            .field("id", &self.id)
            .field("edited_ms", &self.edited_ms)
            .field("version", &self.version)
            .field("deleted", &self.deleted)
            .finish_non_exhaustive()
    }
}

/// One `note_topic` row: a link, or with an empty key the "Leave unfiled" marker.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NoteTopicRow {
    pub note_id: String,
    pub topic_key: String,
    pub present: bool,
    pub updated_ms: i64,
}

/// The `note_purged` row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotePurgedRow {
    pub id: String,
    pub forgotten_at_unix_ms: i64,
}

/// What [`Store::save_note_from`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedFrom {
    Saved(Note),
    /// The text typed is what is stored.
    Unchanged(Note),
    /// Nothing was typed since it was loaded, and the stored text has changed: show this one.
    Newer(Note),
    /// Something was typed and the stored text had changed too. Both are kept: `note` holds what was typed,
    /// `copy` is the other text, a new note marked as a conflict copy of this one.
    Conflict { note: Note, copy: Note },
}

/// What [`Store::delete_note_if_unchanged`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeleteOutcome {
    Deleted(Note),
    /// The text changed since the person saw it, so it stays.
    Changed(Note),
}

static CHANGED: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

fn changed(id: &str) {
    CHANGED.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string());
}

/// The notes that rows from other computers changed or removed since the last call, so an open editor or
/// list reads them again. Call after each sync round.
pub fn take_changed_note_ids() -> Vec<String> {
    std::mem::take(&mut *CHANGED.lock().unwrap_or_else(|e| e.into_inner())).into_iter().collect()
}

#[derive(Serialize, Deserialize)]
struct Gate {
    own: String,
    peers: BTreeSet<String>,
}

pub(super) fn ensure_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS note_text (note_id TEXT PRIMARY KEY, version TEXT NOT NULL);")
}

fn json<T: Serialize>(v: &T) -> rusqlite::Result<String> {
    serde_json::to_string(v).map_err(crate::json_to_sql_error)
}

fn covers(a: &NoteVersion, b: &NoteVersion) -> bool {
    b.iter().all(|(k, n)| a.get(k).copied().unwrap_or(0) >= *n)
}

fn joined(a: &NoteVersion, b: &NoteVersion) -> NoteVersion {
    let mut out = a.clone();
    for (k, n) in b {
        let e = out.entry(k.clone()).or_insert(0);
        *e = (*e).max(*n);
    }
    out
}

fn hash(parts: &[&str]) -> String {
    let mut h = Sha256::new();
    for p in parts {
        h.update((p.len() as u64).to_le_bytes());
        h.update(p.as_bytes());
    }
    hex::encode(h.finalize())
}

/// Which of two texts neither of which supersedes the other is kept: text before a delete, then the later
/// edit, then the hash.
fn rank(r: &NoteRow) -> (bool, i64, String) {
    let tv = json(&r.text_version).unwrap_or_default();
    (!r.deleted, r.edited_ms, hash(&[&r.body, &r.author_device_id, &tv]))
}

/// Joins two versions of one note. The second value is the text that loses without having been seen by
/// the winner's writer: it must be kept as a conflict copy.
pub(super) fn join(l: &NoteRow, r: &NoteRow) -> (NoteRow, Option<NoteRow>) {
    let higher = |a: &NoteRow, b: &NoteRow| rank(a) >= rank(b);
    let same = l.body == r.body && l.deleted == r.deleted;
    let l_wins = if same {
        higher(l, r)
    } else {
        match (covers(&l.version, &r.text_version), covers(&r.version, &l.text_version)) {
            (true, false) => true,
            (false, true) => false,
            _ => higher(l, r),
        }
    };
    let (winner, loser) = if l_wins { (l, r) } else { (r, l) };
    let seen = covers(&winner.text_version, &loser.text_version) && winner.text_version != loser.text_version;
    let mut out = winner.clone();
    out.version = joined(&l.version, &r.version);
    out.created_ms = l.created_ms.min(r.created_ms);
    out.conflict_of = match (&l.conflict_of, &r.conflict_of) {
        (Some(a), Some(b)) => Some(a.min(b).clone()),
        (a, b) => a.clone().or_else(|| b.clone()),
    };
    let lost = (!same && !loser.deleted && !seen).then(|| loser.clone());
    (out, lost)
}

/// The conflict copy of a losing text. Everything in it comes from that text, so every computer makes the
/// same one.
fn copy_of(lost: &NoteRow, created_ms: i64) -> rusqlite::Result<NoteRow> {
    let root = lost.conflict_of.clone().unwrap_or_else(|| lost.id.clone());
    let id = hash(&["note-conflict", &lost.id, &json(&lost.text_version)?, &lost.body]);
    Ok(NoteRow {
        id: id[..32].to_string(),
        body: lost.body.clone(),
        created_ms,
        edited_ms: lost.edited_ms,
        author_device_id: lost.author_device_id.clone(),
        version: lost.text_version.clone(),
        text_version: lost.text_version.clone(),
        conflict_of: Some(root),
        deleted: false,
    })
}

pub(super) fn read_row(conn: &Connection, id: &str) -> rusqlite::Result<Option<NoteRow>> {
    conn.query_row(
        "SELECT n.id, n.body, n.created_ms, n.edited_ms, n.author_device_id, n.version, n.conflict_of, n.deleted, t.version \
         FROM note n LEFT JOIN note_text t ON t.note_id = n.id WHERE n.id = ?1",
        [id],
        |r| {
            let version: NoteVersion = serde_json::from_str(&r.get::<_, String>(5)?).map_err(crate::json_to_sql_error)?;
            let text_version = match r.get::<_, Option<String>>(8)? {
                Some(t) => serde_json::from_str(&t).map_err(crate::json_to_sql_error)?,
                None => version.clone(),
            };
            Ok(NoteRow {
                id: r.get(0)?,
                body: r.get(1)?,
                created_ms: r.get(2)?,
                edited_ms: r.get(3)?,
                author_device_id: r.get(4)?,
                version,
                text_version,
                conflict_of: r.get(6)?,
                deleted: r.get(7)?,
            })
        },
    )
    .optional()
}

/// Writes a joined or pulled row, its search copy and its topic memberships.
fn write_row(tx: &Connection, row: &NoteRow) -> rusqlite::Result<()> {
    tx.execute(
        "INSERT INTO note (id, body, created_ms, edited_ms, author_device_id, version, conflict_of, deleted) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) ON CONFLICT(id) DO UPDATE SET body = excluded.body, \
           created_ms = excluded.created_ms, edited_ms = excluded.edited_ms, author_device_id = excluded.author_device_id, \
           version = excluded.version, conflict_of = excluded.conflict_of, deleted = excluded.deleted",
        params![row.id, row.body, row.created_ms, row.edited_ms, row.author_device_id, json(&row.version)?, row.conflict_of, row.deleted],
    )?;
    if row.text_version == row.version {
        tx.execute("DELETE FROM note_text WHERE note_id = ?1", [&row.id])?;
    } else {
        tx.execute(
            "INSERT INTO note_text (note_id, version) VALUES (?1, ?2) ON CONFLICT(note_id) DO UPDATE SET version = excluded.version",
            params![row.id, json(&row.text_version)?],
        )?;
    }
    if row.deleted {
        // Deleted on another computer: what this one sent of the text goes from the server too.
        take_delivered(tx, OUTBOX_ROW_TYPE_NOTE, "aggregate_id = ?1", &row.id, crate::now_unix_ms())?;
        drop_mirror(tx, &row.id)
    } else {
        write_mirror(tx, &row.id, &row.body, row.edited_ms, &row.author_device_id)?;
        super::filing::refile(tx, &row.id)
    }
}

/// Removes note `id` and every conflict copy of it, keeping nothing of their text, and records them so
/// that no later row brings one back. Its sent relay rows are recorded for deletion. Returns the ids.
pub(crate) fn purge_note(conn: &Connection, id: &str, at: i64) -> rusqlite::Result<Vec<String>> {
    let mut ids = vec![id.to_string()];
    let copies: Vec<String> = conn
        .prepare("SELECT id FROM note WHERE conflict_of = ?1 AND id != ?1")?
        .query_map([id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    ids.extend(copies);
    for id in &ids {
        record_forgotten(conn, FORGOTTEN_NOTE_KIND, id, at)?;
        // Up to now, not to `at`: this computer may have sent the note again before it heard of the purge, and the
        // purging computer's clock may be behind.
        drop_sent_rows(conn, id, crate::now_unix_ms())?;
        conn.execute(
            "DELETE FROM sync_outbox WHERE state != 'delivered' AND ((row_type = 'note' AND aggregate_id = ?1) \
             OR (row_type = 'note_topic' AND substr(aggregate_id, 1, length(?1) + 1) = ?1 || '|'))",
            [id],
        )?;
        conn.execute("DELETE FROM note_topic WHERE note_id = ?1", [id])?;
        conn.execute("DELETE FROM note_text WHERE note_id = ?1", [id])?;
        conn.execute("DELETE FROM note WHERE id = ?1", [id])?;
        drop_mirror(conn, id)?;
        changed(id);
    }
    Ok(ids)
}

/// This library's sent rows of note `id` and its links go from the server, as a forgotten meeting's do.
fn drop_sent_rows(conn: &Connection, id: &str, at: i64) -> rusqlite::Result<()> {
    take_delivered(conn, OUTBOX_ROW_TYPE_NOTE, "aggregate_id = ?1", id, at)?;
    take_delivered(conn, OUTBOX_ROW_TYPE_NOTE_TOPIC, "substr(aggregate_id, 1, length(?1) + 1) = ?1 || '|'", id, at)
}

/// The deleted notes filed only under the topics `keys`: a purge of those topics takes them for good.
pub(crate) fn deleted_notes_only_under(conn: &Connection, keys: &[String]) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
        "SELECT n.id FROM note n WHERE n.deleted = 1 \
         AND EXISTS (SELECT 1 FROM note_topic l WHERE l.note_id = n.id AND l.present = 1 AND l.topic_key IN (SELECT value FROM json_each(?1))) \
         AND NOT EXISTS (SELECT 1 FROM note_topic o JOIN topic_seed s ON s.key = o.topic_key AND s.deleted = 0 \
             WHERE o.note_id = n.id AND o.present = 1 AND o.topic_key NOT IN (SELECT value FROM json_each(?1)))",
    )?
    .query_map([json(&keys)?], |r| r.get(0))?
    .collect()
}

impl Store {
    /// The key this library counts its edits under. Not the device id alone: Delete everything keeps
    /// that, and a count begun again would make new text look already seen.
    pub(super) fn note_writer(&self, device_id: &str) -> rusqlite::Result<String> {
        Ok(format!("{device_id}.{}", self.sync_entity_epoch()?))
    }

    fn notes_gate(&self) -> rusqlite::Result<Option<Gate>> {
        Ok(self.get_meta(GATE_KEY)?.and_then(|v| serde_json::from_str(&v).ok()))
    }

    fn enqueue_note_op(&self, tx: &Transaction<'_>, own: &str, row_type: &str, aggregate_id: &str, payload: String, delay_ms: i64) -> rusqlite::Result<()> {
        // A newer version replaces the waiting one. One already picked up for sending stays.
        tx.execute(
            "DELETE FROM sync_outbox WHERE row_type = ?1 AND aggregate_id = ?2 AND state IN ('pending', 'blocked')",
            params![row_type, aggregate_id],
        )?;
        let now = crate::now_unix_ms();
        let id = enqueue_outbox_tx(
            tx,
            NewOutboxOperation {
                device_id: own.to_string(),
                local_seq: Self::next_local_seq_tx(tx)?,
                row_type: row_type.to_string(),
                aggregate_type: row_type.to_string(),
                aggregate_id: aggregate_id.to_string(),
                operation_kind: match row_type {
                    OUTBOX_ROW_TYPE_NOTE_PURGED => OutboxOperationKind::Tombstone,
                    _ => OutboxOperationKind::Upsert,
                },
                payload_json: payload,
                connector: crate::OUTBOX_CONNECTOR.to_string(),
            },
            now,
        )?;
        if delay_ms > 0 {
            tx.execute("UPDATE sync_outbox SET next_attempt_at_unix_ms = ?1 WHERE operation_id = ?2", params![now + delay_ms, id])?;
            crate::sync_outbox::count_local_write_at(now + delay_ms);
        }
        Ok(())
    }

    /// Queues note `id` to be sent after `delay_ms`, while the gate is open. The row holds the id only.
    pub(super) fn queue_note(&self, tx: &Transaction<'_>, id: &str, delay_ms: i64) -> rusqlite::Result<()> {
        let Some(gate) = self.notes_gate()? else { return Ok(()) };
        let own = self.own_device_id().unwrap_or(gate.own);
        self.enqueue_note_op(tx, &own, OUTBOX_ROW_TYPE_NOTE, id, "{}".to_string(), delay_ms)
    }

    pub(super) fn queue_note_link(&self, tx: &Transaction<'_>, note_id: &str, topic_key: &str) -> rusqlite::Result<()> {
        let Some(gate) = self.notes_gate()? else { return Ok(()) };
        let own = self.own_device_id().unwrap_or(gate.own);
        self.enqueue_note_op(tx, &own, OUTBOX_ROW_TYPE_NOTE_TOPIC, &format!("{note_id}|{topic_key}"), "{}".to_string(), 0)
    }

    /// A purge does not wait for the gate. Without a device id it goes with the next full send.
    pub(crate) fn queue_note_purge(&self, tx: &Transaction<'_>, id: &str, at: i64) -> rusqlite::Result<()> {
        let Some(own) = self.own_device_id().map_or_else(|| self.get_meta(OWN_KEY), |o| Ok(Some(o)))? else {
            return Ok(());
        };
        let payload = json(&NotePurgedRow { id: id.to_string(), forgotten_at_unix_ms: at })?;
        self.enqueue_note_op(tx, &own, OUTBOX_ROW_TYPE_NOTE_PURGED, id, payload, 0)
    }

    /// What a waiting `note` or `note_topic` row sends: the row as it stands now. `None`: it is gone.
    pub fn note_outbox_payload(&self, row_type: &str, aggregate_id: &str) -> rusqlite::Result<Option<String>> {
        match row_type {
            OUTBOX_ROW_TYPE_NOTE => read_row(&self.conn, aggregate_id)?.map(|r| json(&r)).transpose(),
            OUTBOX_ROW_TYPE_NOTE_TOPIC => {
                let Some((note_id, topic_key)) = aggregate_id.split_once('|') else { return Ok(None) };
                self.conn
                    .query_row(
                        "SELECT present, updated_ms FROM note_topic WHERE note_id = ?1 AND topic_key = ?2",
                        params![note_id, topic_key],
                        |r| Ok(NoteTopicRow { note_id: note_id.into(), topic_key: topic_key.into(), present: r.get(0)?, updated_ms: r.get(1)? }),
                    )
                    .optional()?
                    .map(|r| json(&r))
                    .transpose()
            }
            _ => Ok(None),
        }
    }

    /// Whether outbox op `op` is about a purged note.
    pub(crate) fn note_op_forgotten(&self, op: &ClaimedOutboxOperation) -> rusqlite::Result<bool> {
        let id = op.aggregate_id.split('|').next().unwrap_or_default();
        is_forgotten(&self.conn, FORGOTTEN_NOTE_KIND, id)
    }

    /// After a note row was delivered: the older rows this library sent for the same thing are recorded
    /// for deletion. The new one holds everything they did.
    pub fn drop_superseded_note_rows(&self, op: &ClaimedOutboxOperation) -> rusqlite::Result<()> {
        if op.row_type != OUTBOX_ROW_TYPE_NOTE && op.row_type != OUTBOX_ROW_TYPE_NOTE_TOPIC {
            return Ok(());
        }
        let older = format!("aggregate_id = ?1 AND local_seq < {}", op.local_seq);
        take_delivered(&self.conn, &op.row_type, &older, &op.aggregate_id, crate::now_unix_ms())
    }

    /// The editor closed: a waiting save of note `id` goes now.
    pub fn note_editor_closed(&self, id: &str) -> rusqlite::Result<()> {
        let now = crate::now_unix_ms();
        let n = self.conn.execute(
            "UPDATE sync_outbox SET next_attempt_at_unix_ms = ?1 WHERE row_type = 'note' AND aggregate_id = ?2 \
             AND state = 'pending' AND next_attempt_at_unix_ms > ?1",
            params![now, id],
        )?;
        if n > 0 {
            crate::sync_outbox::count_local_write_at(now);
        }
        Ok(())
    }

    /// Whether notes are going out from this library as device `own`.
    pub fn notes_sync_open(&self, own: &str) -> rusqlite::Result<bool> {
        Ok(self.notes_gate()?.is_some_and(|g| g.own == own))
    }

    /// Sets the gate, once a round (the sync engine). `released`: notes are released in this build.
    /// `capable`: the other devices that announced the notes marker. `waiting`: those that have not and
    /// were not removed.
    pub fn set_notes_sync_gate(&self, own: &str, released: bool, capable: &[String], waiting: &[String]) -> rusqlite::Result<()> {
        let tx = self.note_tx()?;
        self.set_meta(OWN_KEY, own)?;
        self.set_meta(WAITING_KEY, &json(&if released { waiting } else { &[] })?)?;
        if !released || !waiting.is_empty() {
            // Nothing is queued while closed; all of it is queued again on opening. A purge waits only for release.
            tx.execute(
                "DELETE FROM sync_outbox WHERE state IN ('pending', 'blocked') AND (row_type IN ('note', 'note_topic') \
                 OR (row_type = 'note_purged' AND ?1))",
                [!released],
            )?;
            self.delete_meta(GATE_KEY)?;
        } else {
            let before = self.notes_gate()?.filter(|g| g.own == own);
            let newcomer = before.as_ref().is_none_or(|g| capable.iter().any(|p| !g.peers.contains(p)));
            let mut peers = before.map(|g| g.peers).unwrap_or_default();
            peers.extend(capable.iter().cloned());
            self.set_meta(GATE_KEY, &json(&Gate { own: own.to_string(), peers })?)?;
            if newcomer {
                self.queue_all_notes(&tx)?;
            }
        }
        tx.commit()
    }

    /// Every note (deleted ones too), link and purge the library holds.
    fn queue_all_notes(&self, tx: &Transaction<'_>) -> rusqlite::Result<()> {
        let ids: Vec<String> = tx.prepare("SELECT id FROM note ORDER BY id")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in ids {
            self.queue_note(tx, &id, 0)?;
        }
        let links: Vec<(String, String)> = tx
            .prepare("SELECT note_id, topic_key FROM note_topic ORDER BY note_id, topic_key")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, key) in links {
            self.queue_note_link(tx, &id, &key)?;
        }
        let purged: Vec<(String, i64)> = tx
            .prepare("SELECT opaque_id, forgotten_at_unix_ms FROM forgotten_client_item WHERE kind = ?1 ORDER BY opaque_id")?
            .query_map([FORGOTTEN_NOTE_KIND], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        for (id, at) in purged {
            self.queue_note_purge(tx, &id, at)?;
        }
        Ok(())
    }

    /// A new sync copy (Start fresh, or joining one): the next open round sends everything again.
    pub(crate) fn reset_notes_sync(&self) -> rusqlite::Result<()> {
        self.delete_meta(GATE_KEY)
    }

    /// The ids of the devices notes are waiting for. "Remove this device" takes one of them.
    pub fn notes_waiting_device_ids(&self) -> rusqlite::Result<Vec<String>> {
        Ok(self.get_meta(WAITING_KEY)?.and_then(|v| serde_json::from_str(&v).ok()).unwrap_or_default())
    }

    pub(crate) fn drop_notes_waiting_device(&self, id: &str) -> rusqlite::Result<()> {
        let mut waiting = self.notes_waiting_device_ids()?;
        waiting.retain(|d| d != id);
        self.set_meta(WAITING_KEY, &json(&waiting)?)
    }

    /// Whether note `id` was deleted for good (a client delete). An editor that had it open must not save
    /// its text as a new note.
    pub fn note_was_purged(&self, id: &str) -> rusqlite::Result<bool> {
        is_forgotten(&self.conn, FORGOTTEN_NOTE_KIND, id)
    }

    /// Applies a `note` row another computer sent.
    pub fn apply_synced_note(&self, row: &NoteRow) -> rusqlite::Result<()> {
        // A row without a text version (or a delete) was written at its own version.
        let mut row = row.clone();
        if row.text_version.is_empty() {
            row.text_version = row.version.clone();
        }
        let tx = self.note_tx()?;
        self.join_row(&tx, &row, true)?;
        tx.commit()
    }

    /// Joins `row` into the library. `from_peer`: it came off the relay, so it is sent on only if the
    /// result differs from it.
    fn join_row(&self, tx: &Transaction<'_>, row: &NoteRow, from_peer: bool) -> rusqlite::Result<()> {
        if is_forgotten(tx, FORGOTTEN_NOTE_KIND, &row.id)? {
            return Ok(());
        }
        if let Some(root) = &row.conflict_of {
            if is_forgotten(tx, FORGOTTEN_NOTE_KIND, root)? {
                purge_note(tx, &row.id, crate::now_unix_ms())?;
                return Ok(());
            }
        }
        let Some(local) = read_row(tx, &row.id)? else {
            write_row(tx, row)?;
            changed(&row.id);
            if !from_peer {
                self.queue_note(tx, &row.id, 0)?;
            }
            return Ok(());
        };
        let (out, lost) = join(&local, row);
        if let Some(lost) = lost {
            self.keep_copy(tx, &lost, out.created_ms)?;
        }
        if out != local {
            write_row(tx, &out)?;
            changed(&out.id);
            if !from_peer || out != *row {
                self.queue_note(tx, &out.id, 0)?;
            }
        }
        Ok(())
    }

    /// Stores the conflict copy of `lost`, filed as the note it came from.
    pub(super) fn keep_copy(&self, tx: &Transaction<'_>, lost: &NoteRow, created_ms: i64) -> rusqlite::Result<String> {
        let copy = copy_of(lost, created_ms)?;
        let new = read_row(tx, &copy.id)?.is_none();
        if new && !is_forgotten(tx, FORGOTTEN_NOTE_KIND, &copy.id)? {
            tx.execute(
                "INSERT OR IGNORE INTO note_topic (note_id, topic_key, present, updated_ms) \
                 SELECT ?1, topic_key, present, updated_ms FROM note_topic WHERE note_id = ?2",
                params![copy.id, lost.id],
            )?;
        }
        self.join_row(tx, &copy, false)?;
        if new {
            let keys: Vec<String> = tx
                .prepare("SELECT topic_key FROM note_topic WHERE note_id = ?1")?
                .query_map([&copy.id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for key in keys {
                self.queue_note_link(tx, &copy.id, &key)?;
            }
        }
        Ok(copy.id)
    }

    /// Applies a `note_topic` row: the last change wins, and filed wins a tie. Kept though the note or
    /// its topic has not arrived.
    pub fn apply_synced_note_topic(&self, row: &NoteTopicRow) -> rusqlite::Result<()> {
        let tx = self.note_tx()?;
        if is_forgotten(&tx, FORGOTTEN_NOTE_KIND, &row.note_id)? || is_forgotten(&tx, FORGOTTEN_SEED_KIND, &row.topic_key)? {
            return Ok(());
        }
        let n = tx.execute(
            "INSERT INTO note_topic (note_id, topic_key, present, updated_ms) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(note_id, topic_key) DO UPDATE SET present = excluded.present, updated_ms = excluded.updated_ms \
             WHERE (excluded.updated_ms, excluded.present) > (note_topic.updated_ms, note_topic.present)",
            params![row.note_id, row.topic_key, row.present, row.updated_ms],
        )?;
        if n > 0 {
            super::filing::refile(&tx, &row.note_id)?;
            changed(&row.note_id);
        }
        tx.commit()
    }

    /// Applies a `note_purged` row. Never queues anything.
    pub fn apply_note_purged(&self, row: &NotePurgedRow) -> rusqlite::Result<()> {
        let secure_before = self.set_secure_delete(true).ok();
        let r = (|| {
            let tx = self.note_tx()?;
            purge_note(&tx, &row.id, row.forgotten_at_unix_ms)?;
            crate::client_forget::owe_client_cleanup(&tx)?;
            tx.commit()
        })();
        if let Some(before) = secure_before {
            let _ = self.set_secure_delete(before);
        }
        r
    }

    /// A topic arrived from another computer: notes already linked to it join it at the end of the pull.
    pub fn owe_note_refile(&self) -> rusqlite::Result<()> {
        self.set_meta(REFILE_KEY, "1")
    }

    /// Files notes under topics that arrived since, at the end of a pull.
    pub fn refile_notes_if_owed(&self) -> rusqlite::Result<()> {
        if self.get_meta(REFILE_KEY)?.is_none() {
            return Ok(());
        }
        let tx = self.note_tx()?;
        let ids: Vec<String> =
            tx.prepare("SELECT id FROM note WHERE deleted = 0")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in ids {
            super::filing::refile(&tx, &id)?;
        }
        self.delete_meta(REFILE_KEY)?;
        tx.commit()
    }

    /// Makes the search copies and topic memberships agree with `note` and `note_topic`, after a restore. Copies are updated in place, as saved citations hold their id.
    pub fn rebuild_note_index(&self) -> rusqlite::Result<()> {
        let tx = self.note_tx()?;
        tx.execute(
            "DELETE FROM items WHERE kind = 'note' AND source = ?1 AND external_id NOT IN (SELECT id FROM note WHERE deleted = 0)",
            [NOTE_SOURCE],
        )?;
        let ids: Vec<String> =
            tx.prepare("SELECT id FROM note WHERE deleted = 0")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for id in ids {
            let Some(row) = read_row(&tx, &id)? else { continue };
            write_mirror(&tx, &id, &row.body, row.edited_ms, &row.author_device_id)?;
            super::filing::refile(&tx, &id)?;
        }
        self.delete_meta(REFILE_KEY)?;
        tx.commit()
    }

    /// Saves an editor's text, where `loaded` is the text it loaded or last saved. If another computer
    /// changed the note since, both texts are kept. An editor saves with this, not [`Store::save_note`].
    /// `NotFound`: the note was deleted while open (see [`Store::note_was_purged`]).
    pub fn save_note_from(&self, id: &str, loaded: &str, body: &str, device_id: &str, now_ms: i64) -> Result<SavedFrom, NoteError> {
        let body = stored_text(body);
        let loaded = stored_text(loaded);
        check(&body, device_id)?;
        let tx = self.note_tx()?;
        let note = read_note(&tx, id, false)?.ok_or(NoteError::NotFound)?;
        if note.body == body {
            return Ok(SavedFrom::Unchanged(note));
        }
        if body == loaded {
            return Ok(SavedFrom::Newer(note));
        }
        let copy = match note.body == loaded {
            true => None,
            false => {
                let other = read_row(&tx, id)?.ok_or(NoteError::NotFound)?;
                Some(self.keep_copy(&tx, &other, other.created_ms)?)
            }
        };
        let note = self.write_text(&tx, note, &body, device_id, now_ms)?;
        let copy = match copy {
            Some(copy) => read_note(&tx, &copy, false)?,
            None => None,
        };
        tx.commit()?;
        Ok(match copy {
            Some(copy) => SavedFrom::Conflict { note, copy },
            None => SavedFrom::Saved(note),
        })
    }

    /// Deletes note `id` only if its text is still `seen`, what the person was looking at: an edit they
    /// have not seen beats their delete.
    pub fn delete_note_if_unchanged(&self, id: &str, seen: &str, device_id: &str, now_ms: i64) -> Result<DeleteOutcome, NoteError> {
        check_device(device_id)?;
        let tx = self.note_tx()?;
        let note = read_note(&tx, id, false)?.ok_or(NoteError::NotFound)?;
        if note.body != stored_text(seen) {
            return Ok(DeleteOutcome::Changed(note));
        }
        self.delete_in(&tx, &note, device_id, now_ms)?;
        tx.commit()?;
        Ok(DeleteOutcome::Deleted(note))
    }

    /// One delete, in the caller's transaction.
    pub(super) fn delete_in(&self, tx: &Transaction<'_>, note: &Note, device_id: &str, now_ms: i64) -> rusqlite::Result<()> {
        let mut version = note.version.clone();
        *version.entry(self.note_writer(device_id)?).or_insert(0) += 1;
        tx.execute(
            "UPDATE note SET body = '', edited_ms = ?1, author_device_id = ?2, version = ?3, deleted = 1 WHERE id = ?4",
            params![now_ms.max(note.edited_ms + 1), device_id, json(&version)?, note.id],
        )?;
        tx.execute("DELETE FROM note_text WHERE note_id = ?1", [&note.id])?;
        drop_mirror(tx, &note.id)?;
        take_delivered(tx, OUTBOX_ROW_TYPE_NOTE, "aggregate_id = ?1", &note.id, crate::now_unix_ms())?;
        self.queue_note(tx, &note.id, 0)
    }

    /// One new text, in the caller's transaction. Returns the note as stored.
    pub(super) fn write_text(&self, tx: &Transaction<'_>, mut note: Note, body: &str, device_id: &str, now_ms: i64) -> Result<Note, NoteError> {
        *note.version.entry(self.note_writer(device_id)?).or_insert(0) += 1;
        // Always after the last edit, even when the clock was set back.
        note.edited_ms = now_ms.max(note.edited_ms + 1);
        note.body = body.to_string();
        note.author_device_id = device_id.to_string();
        tx.execute(
            "UPDATE note SET body = ?1, edited_ms = ?2, author_device_id = ?3, version = ?4, deleted = 0 WHERE id = ?5",
            params![note.body, note.edited_ms, note.author_device_id, json(&note.version)?, note.id],
        )?;
        tx.execute("DELETE FROM note_text WHERE note_id = ?1", [&note.id])?;
        #[cfg(test)]
        super::fail_before_mirror()?;
        write_mirror(tx, &note.id, body, note.edited_ms, device_id)?;
        self.queue_note(tx, &note.id, NOTE_SEND_DELAY_MS)?;
        Ok(note)
    }
}
