//! Edits to a meeting another computer recorded (#1420).
//!
//! A meeting has one author, and every device takes the author's latest snapshot of it whole. A computer that
//! holds someone else's meeting (a library restored onto a new computer, or one that went through Start fresh)
//! can't send a snapshot under the author's id: the author may still be running and numbering its own rows,
//! and two writers under one id lose rows on the relay. So an edit made here to a meeting another computer
//! recorded goes up as a `meeting_edit` row under this computer's own id, naming the meeting the way every
//! device knows it (author, author's library epoch, author's meeting id).
//!
//! Only the title and the summary are edited this way. The newest edit of each wins, on every device: each
//! meeting keeps when its title and its summary were last edited (`title_edited_at_unix_ms`,
//! `summary_edited_at_unix_ms`), every snapshot carries those times, and neither a snapshot nor an edit row
//! replaces a newer edit. Every device keeps the edit rows it pulls (`meeting_edit`), so one that arrives
//! before its meeting is applied once the meeting does.

use rusqlite::{params, Connection, OptionalExtension};

use crate::Store;

/// The two fields an edit row carries, as named in `meeting_edit.field` and in an edit row's `aggregate_id`.
pub const FIELD_TITLE: &str = "title";
pub const FIELD_SUMMARY: &str = "summary";

/// A rewritten summary, as `update_meeting_summary` stores it.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeetingEditSummary {
    pub tldr: String,
    pub decisions: Vec<String>,
    pub action_items: Vec<String>,
    pub open_questions: Vec<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
}

/// A `meeting_edit` row's wire payload: one field of another computer's meeting, as edited on the sender.
/// Field names are the wire format.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct MeetingEdit {
    /// The computer that recorded the meeting.
    pub origin_device_id: String,
    /// The recording library's `sync_entity_epoch`; `None` when the sender didn't know it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin_epoch: Option<String>,
    /// The meeting's id on the recording computer.
    pub source_meeting_id: i64,
    pub edited_at_unix_ms: i64,
    /// Exactly one of `title` and `summary` is set; a row with neither is ignored.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<MeetingEditSummary>,
}

impl MeetingEdit {
    fn field(&self) -> Option<&'static str> {
        match (&self.title, &self.summary) {
            (Some(_), _) => Some(FIELD_TITLE),
            (None, Some(_)) => Some(FIELD_SUMMARY),
            (None, None) => None,
        }
    }
}

fn has_column(conn: &Connection, table: &str, column: &str) -> rusqlite::Result<bool> {
    Ok(conn
        .prepare(&format!("PRAGMA table_info({table})"))?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .any(|c| c == column))
}

/// The edit-time columns on `meeting` and the table of pulled edits.
pub(crate) fn ensure_meeting_edit_tables(conn: &Connection) -> rusqlite::Result<()> {
    for column in ["title_edited_at_unix_ms", "summary_edited_at_unix_ms"] {
        if !has_column(conn, "meeting", column)? {
            conn.execute(&format!("ALTER TABLE meeting ADD COLUMN {column} INTEGER"), [])?;
        }
    }
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS meeting_edit (
            origin_device_id TEXT NOT NULL,
            origin_epoch TEXT NOT NULL DEFAULT '',
            source_meeting_id INTEGER NOT NULL,
            field TEXT NOT NULL,
            edited_at_unix_ms INTEGER NOT NULL,
            payload TEXT NOT NULL,
            PRIMARY KEY (origin_device_id, source_meeting_id, field, origin_epoch)
        );",
    )
}

fn edited_at_column(field: &str) -> &'static str {
    if field == FIELD_TITLE {
        "title_edited_at_unix_ms"
    } else {
        "summary_edited_at_unix_ms"
    }
}

/// Puts `edit` on meeting `id` unless the meeting already shows a newer edit of that field. Never stamps
/// `local_seq`: the edit's own row reaches the other devices, and the author's next snapshot carries it.
fn apply_edit_tx(conn: &Connection, id: i64, edit: &MeetingEdit) -> rusqlite::Result<bool> {
    let changed = match (&edit.title, &edit.summary) {
        (Some(title), _) => conn.execute(
            "UPDATE meeting SET title = ?1, title_edited_at_unix_ms = ?2 \
             WHERE id = ?3 AND COALESCE(title_edited_at_unix_ms, 0) < ?2",
            params![title, edit.edited_at_unix_ms, id],
        )?,
        (None, Some(s)) => conn.execute(
            "UPDATE meeting SET summary_prompt_version = CASE WHEN summary_tldr IS ?1 THEN summary_prompt_version END, \
             summary_tldr = ?1, summary_decisions_json = ?2, summary_action_items_json = ?3, \
             summary_open_questions_json = ?4, summary_provider = ?5, summary_model = ?6, summary_edited_at_unix_ms = ?7 \
             WHERE id = ?8 AND COALESCE(summary_edited_at_unix_ms, 0) < ?7",
            params![
                s.tldr,
                serde_json::to_string(&s.decisions).unwrap_or_else(|_| "[]".to_string()),
                serde_json::to_string(&s.action_items).unwrap_or_else(|_| "[]".to_string()),
                serde_json::to_string(&s.open_questions).unwrap_or_else(|_| "[]".to_string()),
                s.provider,
                s.model,
                edit.edited_at_unix_ms,
                id,
            ],
        )?,
        (None, None) => 0,
    };
    Ok(changed > 0)
}

impl Store {
    /// How the other devices know meeting `id`, when an edit to it here goes up as a `meeting_edit` row: another
    /// computer recorded it. `None` for this computer's own meeting, or one written under an id it had before
    /// (their snapshots go up under that id and carry the edit), and for one with no map row (applied from a
    /// build that sent no meeting id, so it can't be named and its edit stays here).
    fn edited_meeting_name_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: i64,
    ) -> rusqlite::Result<Option<(String, i64, Option<String>)>> {
        let Some(author) = tx
            .query_row("SELECT device_id FROM meeting WHERE id = ?1", [id], |r| r.get::<_, String>(0))
            .optional()?
        else {
            return Ok(None);
        };
        if self.own_device_id().as_deref() == Some(author.as_str()) || self.is_former_device(&author)? {
            return Ok(None);
        }
        // Only the meetings of the computer this library was restored from: they are this computer's own history. An
        // edit to any other computer's meeting stays here, as it always did, so nothing written here in the background
        // (a title check, a summary written again) replaces that computer's text everywhere.
        if self.restored_from_device_id()?.as_deref() != Some(author.as_str()) {
            return Ok(None);
        }
        Ok(tx
            .query_row(
                "SELECT peer_device_id, source_meeting_id, origin_epoch FROM sync_meeting_map \
                 WHERE local_meeting_id = ?1 AND peer_device_id = ?2",
                params![id, author],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?)),
            )
            .optional()?
            .map(|(origin, source, epoch)| (origin, source, epoch.filter(|e| !e.is_empty()))))
    }

    /// The `local_seq` a title or summary writer stamps on meeting `id`: `fresh`, unless the edit goes up as its
    /// own row. Then the meeting keeps its number: a new one would have it sent whole under its author's id with
    /// a number of this computer's (Start fresh sends every author's meetings), which could be a row the author
    /// wrote.
    pub(crate) fn meeting_edit_seq_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: i64,
        fresh: i64,
    ) -> rusqlite::Result<i64> {
        if self.edited_meeting_name_tx(tx, id)?.is_none() {
            return Ok(fresh);
        }
        Ok(tx
            .query_row("SELECT local_seq FROM meeting WHERE id = ?1", [id], |r| r.get::<_, Option<i64>>(0))
            .optional()?
            .flatten()
            .unwrap_or(fresh))
    }

    /// Called by every writer of a meeting's title or summary, in its transaction: stamps when the field was
    /// edited and, when another computer recorded the meeting, queues the edit for the others. The time never
    /// goes back, so an edit made here after one pulled from a computer whose clock runs ahead still wins.
    pub(crate) fn record_meeting_edit_tx(
        &self,
        tx: &rusqlite::Transaction<'_>,
        id: i64,
        field: &'static str,
    ) -> rusqlite::Result<()> {
        let column = edited_at_column(field);
        let edited_at: Option<i64> = tx
            .query_row(
                &format!(
                    "UPDATE meeting SET {column} = MAX(?1, COALESCE({column}, 0) + 1) WHERE id = ?2 RETURNING {column}"
                ),
                params![crate::now_unix_ms(), id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(edited_at) = edited_at else {
            return Ok(());
        };
        let Some((origin, source_meeting_id, origin_epoch)) = self.edited_meeting_name_tx(tx, id)? else {
            return Ok(());
        };
        let mut edit = MeetingEdit {
            origin_device_id: origin,
            origin_epoch,
            source_meeting_id,
            edited_at_unix_ms: edited_at,
            title: None,
            summary: None,
        };
        if field == FIELD_TITLE {
            edit.title = Some(tx.query_row("SELECT title FROM meeting WHERE id = ?1", [id], |r| r.get(0))?);
        } else {
            edit.summary = Some(tx.query_row(
                "SELECT COALESCE(summary_tldr, ''), summary_decisions_json, summary_action_items_json, \
                 summary_open_questions_json, summary_provider, summary_model FROM meeting WHERE id = ?1",
                [id],
                |r| {
                    let list = |s: Option<String>| -> Vec<String> {
                        s.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
                    };
                    Ok(MeetingEditSummary {
                        tldr: r.get(0)?,
                        decisions: list(r.get(1)?),
                        action_items: list(r.get(2)?),
                        open_questions: list(r.get(3)?),
                        provider: r.get(4)?,
                        model: r.get(5)?,
                    })
                },
            )?);
        }
        let aggregate_id = format!(
            "{}:{}:{}:{field}",
            edit.origin_device_id,
            edit.origin_epoch.as_deref().unwrap_or(""),
            edit.source_meeting_id
        );
        self.enqueue_upsert_tx(tx, crate::OUTBOX_ROW_TYPE_MEETING_EDIT, aggregate_id, &edit)
    }

    /// The meeting here that (`origin`, `epoch`, `source_meeting_id`) names, if it has arrived. Epochs must match
    /// when both are known.
    fn meeting_edit_target(
        &self,
        conn: &Connection,
        origin: &str,
        epoch: &str,
        source_meeting_id: i64,
    ) -> rusqlite::Result<Option<i64>> {
        if self.own_device_id().as_deref() == Some(origin) {
            if !epoch.is_empty() && self.sync_entity_epoch()? != epoch {
                return Ok(None);
            }
            return conn
                .query_row(
                    "SELECT id FROM meeting WHERE id = ?1 AND device_id = ?2",
                    params![source_meeting_id, origin],
                    |r| r.get(0),
                )
                .optional();
        }
        conn.query_row(
            "SELECT m.local_meeting_id FROM sync_meeting_map m JOIN meeting ON meeting.id = m.local_meeting_id \
             WHERE m.peer_device_id = ?1 AND m.source_meeting_id = ?2 \
             AND (COALESCE(m.origin_epoch, '') = '' OR ?3 = '' OR m.origin_epoch = ?3)",
            params![origin, source_meeting_id, epoch],
            |r| r.get(0),
        )
        .optional()
    }

    /// Applies an edit row pulled from another device, and keeps it for a meeting that hasn't arrived yet. Never
    /// enqueued. Returns whether the meeting here changed.
    pub fn apply_synced_meeting_edit(&self, edit: &MeetingEdit) -> rusqlite::Result<bool> {
        let Some(field) = edit.field() else {
            return Ok(false);
        };
        let epoch = edit.origin_epoch.as_deref().unwrap_or("");
        let payload = serde_json::to_string(edit).map_err(crate::json_to_sql_error)?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO meeting_edit (origin_device_id, origin_epoch, source_meeting_id, field, edited_at_unix_ms, payload) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT (origin_device_id, source_meeting_id, field, origin_epoch) DO UPDATE SET \
             edited_at_unix_ms = excluded.edited_at_unix_ms, payload = excluded.payload \
             WHERE excluded.edited_at_unix_ms > meeting_edit.edited_at_unix_ms",
            params![edit.origin_device_id, epoch, edit.source_meeting_id, field, edit.edited_at_unix_ms, payload],
        )?;
        let changed = match self.meeting_edit_target(&tx, &edit.origin_device_id, epoch, edit.source_meeting_id)? {
            Some(id) => apply_edit_tx(&tx, id, edit)?,
            None => false,
        };
        tx.commit()?;
        Ok(changed)
    }

    /// After a snapshot of `origin`'s meeting `source_meeting_id` is applied here as `local_id`: the edits kept
    /// for it that are newer than what the snapshot carried go back on top.
    pub fn reapply_meeting_edits(
        &self,
        origin: &str,
        origin_epoch: Option<&str>,
        source_meeting_id: i64,
        local_id: i64,
    ) -> rusqlite::Result<()> {
        let epoch = origin_epoch.unwrap_or("");
        let payloads: Vec<String> = self
            .conn
            .prepare(
                "SELECT payload FROM meeting_edit WHERE origin_device_id = ?1 AND source_meeting_id = ?2 \
                 AND (origin_epoch = '' OR ?3 = '' OR origin_epoch = ?3)",
            )?
            .query_map(params![origin, source_meeting_id, epoch], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for payload in payloads {
            if let Ok(edit) = serde_json::from_str::<MeetingEdit>(&payload) {
                apply_edit_tx(&self.conn, local_id, &edit)?;
            }
        }
        Ok(())
    }
}
