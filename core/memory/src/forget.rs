//! "Forget meeting" removes a meeting from every device
//! (docs/superpowers/specs/2026-11-05-deletion-sync-design.md).
//!
//! Forgetting deletes the meeting here, records its sync identity in `forgotten_meeting` and enqueues a
//! `meeting_forgotten` tombstone. A peer that pulls the tombstone runs `apply_meeting_forgotten`: the same
//! delete and record, no new tombstone. The identity is (origin device, origin database epoch, origin
//! meeting id); `''` is an unknown epoch, and an unknown epoch on either side matches any epoch, so only a
//! known, different epoch (a re-created database reusing ids) keeps a tombstone off a meeting. The recorder
//! itself always knows its epoch: it takes an unknown-epoch tombstone only when id, device and start match.
//! `pushed_meeting_row` remembers which server rows a meeting was pushed under, so the recording device
//! can delete them (sync-engine).

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::sync_outbox::{self, NewOutboxOperation, OutboxOperationKind};
use crate::{
    json_to_sql_error, now_unix_ms, DeletedMeetingFiles, Store, OUTBOX_CONNECTOR,
    OUTBOX_ROW_TYPE_ITEMS, OUTBOX_ROW_TYPE_LIVE_ALERT, OUTBOX_ROW_TYPE_MEETING,
    OUTBOX_ROW_TYPE_MEETING_FORGOTTEN, OUTBOX_ROW_TYPE_MEETING_SPEAKER, OUTBOX_ROW_TYPE_PERSON,
    OUTBOX_ROW_TYPE_PROFILE_SUGGESTION, OUTBOX_ROW_TYPE_ROUTINE_RUN,
};

/// A server row to delete: meeting id, `local_seq`, row type, the earliest it can have been created, the device id it was
/// sent under.
pub type ForgottenPushedRow = (i64, i64, String, i64, String);

/// A `meeting_forgotten` row on the wire, and the identity `forgotten_meeting` keeps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MeetingForgotten {
    pub origin_device_id: String,
    /// The recording database's `sync_entity_epoch`; `None` when unknown (a meeting pulled from a build
    /// that didn't send it).
    pub origin_epoch: Option<String>,
    /// The meeting's id on the recording device.
    pub source_meeting_id: i64,
    pub forgotten_at_unix_ms: i64,
    /// The meeting's start as the forgetting device has it. With an unknown epoch, the recorder takes the
    /// tombstone only if its own meeting with this id also starts here (a pre-release copy); absent from older
    /// builds' tombstones.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_start_unix_ms: Option<i64>,
}

/// Device + id match, and the epochs are equal or at least one is unknown (`''`). `?1` device, `?2` id,
/// `?3` epoch.
const SAME_MEETING: &str =
    "origin_device_id = ?1 AND source_meeting_id = ?2 AND (origin_epoch = '' OR ?3 = '' OR origin_epoch = ?3)";

/// Copies meeting `?1`'s delivered outbox rows (its `?2` row, its transcript items' `?3` rows, its live
/// alerts' `?4` rows and its `?5` speaker rows, named by one of the `?6` prefixes and the speaker) into
/// `pushed_meeting_row`. `+state` keeps the planner off the state index (delivered rows are never pruned)
/// and on `(row_type, aggregate_id)`.
const SNAPSHOT_DELIVERED_ROWS: &str = "INSERT OR IGNORE INTO pushed_meeting_row (meeting_id, local_seq, row_type, device_id) \
     SELECT ?1, local_seq, row_type, device_id FROM sync_outbox WHERE +state = 'delivered' AND ( \
     (row_type = ?2 AND aggregate_id = CAST(?1 AS TEXT)) \
     OR (row_type = ?3 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM items WHERE thread_id = ?1 AND kind = 'transcript')) \
     OR (row_type = ?4 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM live_alert WHERE meeting_id = ?1)) \
     OR (row_type = ?5 AND aggregate_id IN (SELECT p.value || speaker_id FROM meeting_speaker, json_each(?6) p WHERE meeting_id = ?1)))";

/// How long before a meeting's start one of its server rows may be stamped (an early join, a scheduled start
/// later than the recording's). ponytail: a fixed day; an earlier database's row at a reused `local_seq`
/// pushed within this day of the new meeting's start would still be deleted. Upgrade: record each row's
/// relay `created_at` when it is pushed.
const CLEANUP_CLOCK_MARGIN_MS: i64 = 24 * 60 * 60 * 1000;

/// For a meeting deleted without a forget (retention, merge, a duplicate fold, a plain delete): its
/// `pushed_meeting_row` records name server rows nothing will delete, so they go. Only that meeting's;
/// `meeting_server_cleanup` rows are never pruned (a row leased at a forget can be acknowledged and
/// recorded long after its cleanup looked finished).
pub(crate) fn prune_pushed_rows(conn: &Connection, meeting_id: i64) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM pushed_meeting_row WHERE meeting_id = ?1",
        params![meeting_id],
    )?;
    Ok(())
}

/// `s` as an SQL string literal.
fn sql_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

pub(crate) fn ensure_forget_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS forgotten_meeting (
            origin_device_id TEXT NOT NULL,
            origin_epoch TEXT NOT NULL DEFAULT '',
            source_meeting_id INTEGER NOT NULL,
            forgotten_at_unix_ms INTEGER NOT NULL,
            PRIMARY KEY (origin_device_id, source_meeting_id, origin_epoch)
        );
        CREATE TABLE IF NOT EXISTS pushed_meeting_row (
            meeting_id INTEGER NOT NULL,
            local_seq INTEGER NOT NULL,
            row_type TEXT NOT NULL,
            PRIMARY KEY (meeting_id, local_seq, row_type)
        );
        CREATE TABLE IF NOT EXISTS meeting_server_cleanup (
            meeting_id INTEGER PRIMARY KEY,
            not_before_unix_ms INTEGER NOT NULL,
            tag_deleted INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX IF NOT EXISTS idx_items_thread ON items(thread_id) WHERE thread_id IS NOT NULL;",
    )?;
    let has_epoch = conn
        .prepare("PRAGMA table_info(sync_meeting_map)")?
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .any(|c| c == "origin_epoch");
    if !has_epoch {
        conn.execute(
            "ALTER TABLE sync_meeting_map ADD COLUMN origin_epoch TEXT NOT NULL DEFAULT ''",
            [],
        )?;
    }
    let has_device = conn
        .prepare("SELECT 1 FROM pragma_table_info('meeting_server_cleanup') WHERE name = 'device_id'")?
        .exists([])?;
    if !has_device {
        conn.execute("ALTER TABLE meeting_server_cleanup ADD COLUMN device_id TEXT NOT NULL DEFAULT ''", [])?;
    }
    // The id each row was sent under; '' for one recorded before this column: the meeting's cleanup says which.
    let row_has_device = conn
        .prepare("SELECT 1 FROM pragma_table_info('pushed_meeting_row') WHERE name = 'device_id'")?
        .exists([])?;
    if !row_has_device {
        conn.execute("ALTER TABLE pushed_meeting_row ADD COLUMN device_id TEXT NOT NULL DEFAULT ''", [])?;
    }
    Ok(())
}

impl Store {
    /// Forgets meeting `id` everywhere: deletes it here (as `delete_meeting_returning_files`), cancels its
    /// unsent outbox rows, records it as forgotten and enqueues a tombstone naming its origin identity.
    /// Returns its files to remove, `None` if no such meeting. With no identity to name (no device id set,
    /// or a meeting pulled from a build that didn't send its source id) it is only deleted here.
    pub fn forget_meeting(&self, id: i64) -> rusqlite::Result<Option<DeletedMeetingFiles>> {
        Ok(self.forget_meeting_reporting(id)?.map(|(files, _)| files))
    }

    /// [`Self::forget_meeting`], also saying whether the tombstone went: `Queued`, `NoDeviceId` (this device has
    /// no sync id, so it is only deleted here) or `LocalOnly` (a meeting pulled with no identity to name, so
    /// other devices are not told). The client delete's receipt reports it.
    pub fn forget_meeting_reporting(
        &self,
        id: i64,
    ) -> rusqlite::Result<Option<(DeletedMeetingFiles, crate::TombstoneOutcome)>> {
        let Some((device_id, start_unix_ms)) = self
            .conn
            .query_row(
                "SELECT device_id, start_unix_ms FROM meeting WHERE id = ?1",
                params![id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let own = self.own_device_id();
        let mapped: Option<(String, i64, String)> = self
            .conn
            .query_row(
                "SELECT peer_device_id, source_meeting_id, origin_epoch FROM sync_meeting_map WHERE local_meeting_id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let now = now_unix_ms();
        let own_identity = |device_id: String| -> rusqlite::Result<MeetingForgotten> {
            Ok(MeetingForgotten {
                origin_device_id: device_id,
                origin_epoch: Some(self.sync_entity_epoch()?),
                source_meeting_id: id,
                forgotten_at_unix_ms: now,
                source_start_unix_ms: Some(start_unix_ms),
            })
        };
        // Written here, under this id or one the computer had before a restore that was undone.
        let written_here = own.as_deref() == Some(device_id.as_str()) || self.is_former_device(&device_id)?;
        let identity = match mapped {
            // A second copy of a meeting this library wrote (builds before the go-back fix): named as itself, or the
            // delete would take the original from every other computer.
            Some((origin, source_id, epoch))
                if written_here && source_id != id && self.held_meeting_seq(&origin, Some(&epoch), source_id)?.is_some() =>
            {
                Some(own_identity(device_id)?)
            }
            Some((origin_device_id, source_meeting_id, epoch)) => Some(MeetingForgotten {
                origin_device_id,
                origin_epoch: (!epoch.is_empty()).then_some(epoch),
                source_meeting_id,
                forgotten_at_unix_ms: now,
                source_start_unix_ms: Some(start_unix_ms),
            }),
            // The original, while its second copy stays: the copy carries the name on, so nothing is told.
            None if written_here && self.resolve_sync_meeting_map(&device_id, id)?.is_some_and(|copy| copy != id) => None,
            None if written_here => Some(own_identity(device_id)?),
            None => None,
        };
        let outcome = match (&identity, &own) {
            (_, None) => crate::TombstoneOutcome::NoDeviceId,
            (None, Some(_)) => crate::TombstoneOutcome::LocalOnly,
            (Some(_), Some(_)) => crate::TombstoneOutcome::Queued,
        };
        Ok(self.forget_tx(Some(id), identity.as_ref(), own.as_deref())?.map(|f| (f, outcome)))
    }

    /// The device id meeting `meeting_id`'s server rows were sent under, when its cleanup recorded one.
    pub fn server_cleanup_device(&self, meeting_id: i64) -> rusqlite::Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT device_id FROM meeting_server_cleanup WHERE meeting_id = ?1 AND device_id <> ''",
                [meeting_id],
                |r| r.get(0),
            )
            .optional()
    }

    /// Deletes meeting `id` on this device only, for a keep-for-N-months expiry (spec 4.3: retention stays per
    /// device): the same rows a forget removes here, but no tombstone, no `forgotten_meeting` record and no
    /// relay row recorded for deletion; its `pushed_meeting_row` records go, as retention's do. Delivered ops
    /// of it lose their local row (the payload holds its text). With `sync_on`, a meeting this device has not
    /// sent yet (own row past the push cursor, or any op about it not yet sent) is refused with
    /// [`crate::client_forget::UnsentOps`] and nothing changes; without sync, unsent ops are dropped. A meeting
    /// still recording is refused the same way. Returns its files, `None` when there is no such meeting.
    pub fn expire_meeting_here(&self, id: i64, sync_on: bool) -> rusqlite::Result<Option<DeletedMeetingFiles>> {
        use crate::client_forget::{drop_unsent_where, take_delivered_in, unsent_ops, Reach};
        let reach = Reach::ThisDevice { sync_on };
        let Some((device_id, local_seq, status)) = self
            .conn
            .query_row(
                "SELECT device_id, local_seq, status FROM meeting WHERE id = ?1",
                params![id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        if status == "recording" {
            return Err(unsent_ops());
        }
        let files = self.meeting_files(id)?;
        let own = self.own_device_id();
        let tx = self.conn.unchecked_transaction()?;
        if self.expiry_must_check_push(sync_on, &device_id)? {
            let cursor: i64 =
                tx.query_row("SELECT last_pushed_seq FROM sync_push_cursor WHERE id = 1", [], |r| r.get(0))?;
            if local_seq.is_some_and(|s| s > cursor) {
                return Err(unsent_ops());
            }
        }
        let at = now_unix_ms();
        let idt = id.to_string();
        // The ops about the meeting, by row type: unsent ones refused (or dropped), delivered ones' local rows go.
        let own_speakers = format!(":{id}:");
        let origin: Option<(String, i64)> = tx
            .query_row(
                "SELECT peer_device_id, source_meeting_id FROM sync_meeting_map WHERE local_meeting_id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        // Written here under an id the computer had before: its speaker rows name it by that one.
        let origin = match origin {
            None if self.is_former_device(&device_id)? => Some((device_id.clone(), id)),
            known => known,
        };
        // A second copy is paired with its original's name: those rows are the original's.
        let origin = match origin {
            Some((device, source)) if self.meeting_named(&device, source)? == Some(id) => Some((device, source)),
            _ => None,
        };
        let speakers = origin.as_ref().map_or(own_speakers.clone(), |(d, s)| format!("{d}:{s}:"));
        let by_type: [(&str, &str); 5] = [
            (OUTBOX_ROW_TYPE_MEETING, "aggregate_id = ?1"),
            (
                OUTBOX_ROW_TYPE_ITEMS,
                "aggregate_id IN (SELECT CAST(id AS TEXT) FROM items WHERE thread_id = CAST(?1 AS INTEGER) AND kind = 'transcript')",
            ),
            (
                OUTBOX_ROW_TYPE_LIVE_ALERT,
                "aggregate_id IN (SELECT CAST(id AS TEXT) FROM live_alert WHERE meeting_id = CAST(?1 AS INTEGER))",
            ),
            (
                OUTBOX_ROW_TYPE_PROFILE_SUGGESTION,
                "aggregate_id IN (SELECT CAST(id AS TEXT) FROM profile_suggestion WHERE source_meeting_id = CAST(?1 AS INTEGER))",
            ),
            (
                OUTBOX_ROW_TYPE_MEETING_SPEAKER,
                "aggregate_id IN (SELECT ?3 || speaker_id FROM meeting_speaker WHERE meeting_id = CAST(?1 AS INTEGER) \
                 UNION SELECT ?4 || speaker_id FROM meeting_speaker WHERE meeting_id = CAST(?1 AS INTEGER))",
            ),
        ];
        for (row_type, condition) in by_type {
            // `?3`/`?4` are bound by substitution: the prefixes are this device's own text, quoted.
            let condition = condition
                .replace("?3", &sql_quote(&own_speakers))
                .replace("?4", &sql_quote(&speakers));
            drop_unsent_where(&tx, reach, row_type, &condition, &idt)?;
            take_delivered_in(&tx, reach, row_type, &condition, &idt, at)?;
        }
        // Steps and step reads filed from it by source key (a pulled step may have no local source_id).
        let step_key = match &origin {
            Some((d, s)) => Some(format!("meeting:{d}:{s}")),
            None => own.as_ref().map(|o| format!("meeting:{o}:{id}")),
        };
        if let Some(key) = &step_key {
            for row_type in [crate::OUTBOX_ROW_TYPE_TOPIC_STEP, crate::OUTBOX_ROW_TYPE_TOPIC_EXTRACTION] {
                let condition = "json_extract(payload_json, '$.source_key') = ?1";
                drop_unsent_where(&tx, reach, row_type, condition, key)?;
                take_delivered_in(&tx, reach, row_type, condition, key, at)?;
            }
        }
        // Follow-ups and the runs they drafted; people only this meeting's speakers were.
        let runs: Vec<String> = tx
            .prepare("SELECT CAST(routine_run_id AS TEXT) FROM meeting_followup WHERE meeting_id = ?1 AND routine_run_id IS NOT NULL")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for run in runs {
            drop_unsent_where(&tx, reach, OUTBOX_ROW_TYPE_ROUTINE_RUN, "aggregate_id = ?1", &run)?;
            take_delivered_in(&tx, reach, OUTBOX_ROW_TYPE_ROUTINE_RUN, "aggregate_id = ?1", &run, at)?;
            tx.execute("DELETE FROM routine_run WHERE id = CAST(?1 AS INTEGER)", [&run])?;
        }
        let people: Vec<String> = tx
            .prepare("SELECT DISTINCT person_key FROM meeting_speaker WHERE meeting_id = ?1 AND person_key IS NOT NULL")?
            .query_map([id], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute("DELETE FROM meeting_followup WHERE meeting_id = ?1", [id])?;
        tx.execute("DELETE FROM kv_meta WHERE key = ?1", [format!("title_check:{id}")])?;
        if let Some(key) = &step_key {
            let (d, s) = key.trim_start_matches("meeting:").rsplit_once(':').unwrap_or_default();
            if let Ok(s) = s.parse::<i64>() {
                crate::topics::steps::delete_meeting_steps(&tx, d, s)?;
            }
        }
        Self::delete_meeting_rows_tx(&tx, id)?;
        for p in people {
            let used: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM meeting_speaker WHERE person_key = ?1) \
                 OR EXISTS (SELECT 1 FROM meeting_speaker_pending WHERE person_key = ?1)",
                [&p],
                |r| r.get(0),
            )?;
            if !used {
                drop_unsent_where(&tx, reach, OUTBOX_ROW_TYPE_PERSON, "aggregate_id = ?1", &p)?;
                take_delivered_in(&tx, reach, OUTBOX_ROW_TYPE_PERSON, "aggregate_id = ?1", &p, at)?;
                tx.execute("DELETE FROM person WHERE person_key = ?1", [&p])?;
            }
        }
        // As retention: no tombstone follows, so nothing will delete these server rows from here.
        prune_pushed_rows(&tx, id)?;
        tx.execute("DELETE FROM sync_meeting_map WHERE local_meeting_id = ?1", params![id])?;
        tx.commit()?;
        Ok(files)
    }

    /// Applies a peer's tombstone: deletes the local meeting it names, if any, and records it as forgotten
    /// so a row for it arriving later can be dropped. Never enqueues a tombstone. Returns the deleted
    /// meeting's files, `None` when no local meeting matched.
    pub fn apply_meeting_forgotten(
        &self,
        t: &MeetingForgotten,
    ) -> rusqlite::Result<Option<DeletedMeetingFiles>> {
        // As on the deleting device: deleted text overwritten, index pages cleaned later in the round
        // (`run_owed_client_cleanup`; X6 final review, Major 4).
        let secure_before = self.set_secure_delete(true).ok();
        let r = self.apply_meeting_forgotten_inner(t);
        if let Some(before) = secure_before {
            let _ = self.set_secure_delete(before);
        }
        r
    }

    fn apply_meeting_forgotten_inner(&self, t: &MeetingForgotten) -> rusqlite::Result<Option<DeletedMeetingFiles>> {
        let epoch = t.origin_epoch.as_deref().unwrap_or("");
        let local = if self.own_device_id().as_deref() == Some(t.origin_device_id.as_str()) {
            let own_epoch = self.sync_entity_epoch()?;
            // The recorder always knows its own epoch, so a different one never matches: a re-created database
            // reusing the id keeps its new meeting (and its server rows). An unknown epoch (a peer's pre-release
            // copy) matches only with the same start too; without a start, never.
            let start = if epoch == own_epoch {
                None
            } else if epoch.is_empty() && t.source_start_unix_ms.is_some() {
                t.source_start_unix_ms
            } else {
                return self.forget_tx(None, Some(t), None);
            };
            self.conn
                .query_row(
                    "SELECT id FROM meeting WHERE id = ?1 AND device_id = ?2 AND (?3 IS NULL OR start_unix_ms = ?3)",
                    params![t.source_meeting_id, t.origin_device_id, start],
                    |r| r.get(0),
                )
                .optional()?
        } else {
            let mapped: Option<i64> = self
                .conn
                .query_row(
                    "SELECT local_meeting_id FROM sync_meeting_map WHERE peer_device_id = ?1 AND source_meeting_id = ?2 \
                     AND (origin_epoch = '' OR ?3 = '' OR origin_epoch = ?3)",
                    params![t.origin_device_id, t.source_meeting_id, epoch],
                    |r| r.get(0),
                )
                .optional()?;
            // Written here under an id the computer had before (`held_rows`).
            let held = self
                .held_meeting_seq(&t.origin_device_id, t.origin_epoch.as_deref(), t.source_meeting_id)?
                .map(|_| t.source_meeting_id);
            if let (Some(copy), Some(original)) = (mapped, held) {
                // A second copy from before the go-back fix goes with it. One that was sent is a meeting of its own, with
                // a name of its own (`meeting_name_for_author`).
                if copy != original {
                    let of_copy = self.forget_tx(Some(copy), Some(t), None)?;
                    let files = self.forget_tx(Some(original), Some(t), None)?;
                    return Ok(match (files, of_copy) {
                        (Some(mut f), Some(c)) => {
                            f.snapshots_dir = f.snapshots_dir.or(c.snapshots_dir);
                            f.audio_paths.extend(c.audio_paths);
                            f.transcript_paths.extend(c.transcript_paths);
                            Some(f)
                        }
                        (f, c) => f.or(c),
                    });
                }
            }
            held.or(mapped)
        };
        self.forget_tx(local, Some(t), None)
    }

    /// Whether a tombstone names this meeting (see `SAME_MEETING` for how epochs match).
    pub fn is_meeting_forgotten(
        &self,
        origin_device_id: &str,
        origin_epoch: Option<&str>,
        source_meeting_id: i64,
    ) -> rusqlite::Result<bool> {
        self.conn.query_row(
            &format!("SELECT EXISTS (SELECT 1 FROM forgotten_meeting WHERE {SAME_MEETING})"),
            params![
                origin_device_id,
                source_meeting_id,
                origin_epoch.unwrap_or("")
            ],
            |r| r.get(0),
        )
    }

    /// Records that this device pushed a server row for its meeting `meeting_id`.
    pub fn record_pushed_meeting_row(
        &self,
        meeting_id: i64,
        local_seq: i64,
        row_type: &str,
    ) -> rusqlite::Result<()> {
        let own = self.own_device_id().unwrap_or_default();
        self.record_pushed_meeting_row_as(&own, meeting_id, local_seq, row_type)
    }

    /// [`Store::record_pushed_meeting_row`] for a row sent under `device_id` (an id the computer had before, or the author
    /// it was sent for).
    pub fn record_pushed_meeting_row_as(
        &self,
        device_id: &str,
        meeting_id: i64,
        local_seq: i64,
        row_type: &str,
    ) -> rusqlite::Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO pushed_meeting_row (meeting_id, local_seq, row_type, device_id) VALUES (?1, ?2, ?3, ?4)",
            params![meeting_id, local_seq, row_type, device_id],
        )?;
        Ok(())
    }

    /// `(local_seq, row_type)` of every server row this device pushed for its meeting `meeting_id`: the
    /// recorded ones, plus the delivered outbox rows (the meeting and its transcript items) that forgetting
    /// it snapshotted before the delete.
    pub fn pushed_meeting_rows(&self, meeting_id: i64) -> rusqlite::Result<Vec<(i64, String)>> {
        let mut stmt =
            self.conn.prepare("SELECT local_seq, row_type FROM pushed_meeting_row WHERE meeting_id = ?1 ORDER BY local_seq")?;
        let rows = stmt.query_map(params![meeting_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        rows.collect()
    }

    /// [`Store::record_pushed_meeting_row`] for many rows `(meeting_id, local_seq, row_type)`, in one transaction.
    pub fn record_pushed_meeting_rows(&self, rows: &[(i64, i64, &str)]) -> rusqlite::Result<()> {
        self.record_pushed_meeting_rows_as(&self.own_device_id().unwrap_or_default(), rows)
    }

    /// [`Store::record_pushed_meeting_rows`] for rows sent under `device_id`.
    pub fn record_pushed_meeting_rows_as(&self, device_id: &str, rows: &[(i64, i64, &str)]) -> rusqlite::Result<()> {
        if rows.is_empty() {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        for (meeting_id, local_seq, row_type) in rows {
            self.record_pushed_meeting_row_as(device_id, *meeting_id, *local_seq, row_type)?;
        }
        tx.commit()
    }

    /// Up to `limit` server rows `(meeting_id, local_seq, row_type)` this device pushed for its own meetings
    /// that a tombstone forgot (this device's forget, or a peer's naming this device's meeting in this
    /// database's epoch): what the recorder deletes from the relay. Kept until
    /// [`Store::clear_pushed_meeting_rows`], so a failed delete is retried, and a row delivered after the
    /// forget shows up here too.
    ///
    /// Each row comes with its meeting's `not_before_unix_ms`: a server row created earlier can't be this
    /// meeting's (it is an earlier database's row at a reused `local_seq`), so the delete must skip it. Last, the
    /// device id it was sent under.
    pub fn forgotten_pushed_meeting_rows(
        &self,
        limit: i64,
    ) -> rusqlite::Result<Vec<ForgottenPushedRow>> {
        // Only meetings this database actually had and deleted (`meeting_server_cleanup`), never re-derived from
        // `forgotten_meeting` by id: a tombstone alone must not reach a meeting it didn't delete here.
        let mut stmt = self.conn.prepare(
            "SELECT p.meeting_id, p.local_seq, p.row_type, c.not_before_unix_ms, \
             COALESCE(NULLIF(p.device_id, ''), NULLIF(c.device_id, ''), ?2) FROM meeting_server_cleanup c \
             JOIN pushed_meeting_row p ON p.meeting_id = c.meeting_id LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit, self.own_device_id().unwrap_or_default()], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?;
        rows.collect()
    }

    /// This device's forgotten meetings whose `meeting` server row is still to be deleted by its entity tag
    /// (covers versions pushed before `pushed_meeting_row` existed).
    pub fn meetings_awaiting_tag_delete(&self) -> rusqlite::Result<Vec<i64>> {
        let mut stmt = self
            .conn
            .prepare("SELECT meeting_id FROM meeting_server_cleanup WHERE tag_deleted = 0")?;
        let rows = stmt.query_map([], |r| r.get(0))?;
        rows.collect()
    }

    /// The tag delete for this meeting succeeded.
    pub fn mark_meeting_tag_deleted(&self, meeting_id: i64) -> rusqlite::Result<()> {
        self.conn.execute(
            "UPDATE meeting_server_cleanup SET tag_deleted = 1 WHERE meeting_id = ?1",
            params![meeting_id],
        )?;
        Ok(())
    }

    /// Drops these `pushed_meeting_row` records once their server rows are deleted.
    pub fn clear_pushed_meeting_rows(&self, rows: &[(i64, i64, String)]) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for (meeting_id, local_seq, row_type) in rows {
            tx.execute(
                "DELETE FROM pushed_meeting_row WHERE meeting_id = ?1 AND local_seq = ?2 AND row_type = ?3",
                params![meeting_id, local_seq, row_type],
            )?;
        }
        tx.commit()
    }

    /// Shared by forget and apply, in one transaction: snapshots meeting `local`'s delivered rows into
    /// `pushed_meeting_row`, cancels its unsent outbox rows, deletes it and its sync map entry, records
    /// `identity` as forgotten, and enqueues its tombstone when `enqueue_as` (this device's id) is given.
    fn forget_tx(
        &self,
        local: Option<i64>,
        identity: Option<&MeetingForgotten>,
        enqueue_as: Option<&str>,
    ) -> rusqlite::Result<Option<DeletedMeetingFiles>> {
        let files = match local {
            Some(id) => self.meeting_files(id)?,
            None => None,
        };
        let tx = self.conn.unchecked_transaction()?;
        if let (Some(id), Some(_)) = (local, &files) {
            let author: Option<String> =
                tx.query_row("SELECT device_id FROM meeting WHERE id = ?1", [id], |r| r.get(0)).optional()?;
            let former = match &author {
                Some(a) => self.is_former_device(a)?,
                None => false,
            };
            // A speaker row is named `<origin>:<source id>:<speaker>`: an empty origin for this device's own meeting, its
            // recorder's for a pulled one, the old id for one written here before a restore that was undone.
            let mut prefixes = vec![format!(":{id}:")];
            prefixes.extend(identity.map(|t| format!("{}:{}:", t.origin_device_id, t.source_meeting_id)));
            let mut names: Vec<(String, i64)> = tx
                .prepare("SELECT peer_device_id, source_meeting_id FROM sync_meeting_map WHERE local_meeting_id = ?1")?
                .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            names.extend(author.iter().filter(|_| former).map(|a| (a.clone(), id)));
            for (device, source) in names {
                // Only a name that is this meeting's: a second copy is paired with its original's.
                if self.meeting_named(&device, source)? == Some(id) {
                    prefixes.push(format!("{device}:{source}:"));
                }
            }
            let speaker_prefixes = serde_json::to_string(&prefixes).map_err(json_to_sql_error)?;
            // Before the delete: the transcript items' ids name their outbox rows.
            tx.execute(
                SNAPSHOT_DELIVERED_ROWS,
                params![
                    id,
                    OUTBOX_ROW_TYPE_MEETING,
                    OUTBOX_ROW_TYPE_ITEMS,
                    OUTBOX_ROW_TYPE_LIVE_ALERT,
                    OUTBOX_ROW_TYPE_MEETING_SPEAKER,
                    speaker_prefixes,
                ],
            )?;
            // This device's own meeting, deleted here: its server rows are the recorder's to remove (kept, so a
            // row delivered after the forget is removed too; ids are AUTOINCREMENT, never reused).
            if let Some(own) = self.own_device_id() {
                tx.execute(
                    "INSERT OR IGNORE INTO meeting_server_cleanup (meeting_id, not_before_unix_ms, device_id) \
                     SELECT id, start_unix_ms - ?3, device_id FROM meeting WHERE id = ?1 AND device_id = ?2",
                    params![id, own, CLEANUP_CLOCK_MARGIN_MS],
                )?;
                // So are those it sent under an id it had before a restore that was undone. The tag is this meeting's only
                // when the tombstone names it: a restored library may hold another meeting of that author under this number.
                // And those it sent for another author (Start fresh): by their exact keys only, the tag is the author's. While
                // it is still sending, a row can be on its way that is recorded only once it arrived.
                let sending = former || self.start_fresh_repush_running()?;
                if let (Some(author), Some(t)) = (author.filter(|a| *a != own), identity) {
                    let named = former && t.origin_device_id == author && t.source_meeting_id == id;
                    tx.execute(
                        "INSERT OR IGNORE INTO meeting_server_cleanup (meeting_id, not_before_unix_ms, device_id, tag_deleted) \
                         SELECT id, start_unix_ms - ?2, device_id, ?3 FROM meeting WHERE id = ?1 \
                         AND (?4 OR EXISTS (SELECT 1 FROM pushed_meeting_row WHERE meeting_id = ?1))",
                        params![id, CLEANUP_CLOCK_MARGIN_MS, !named, sending],
                    )?;
                }
            }
            // Every unsent row about the meeting.
            tx.execute(
                "DELETE FROM sync_outbox WHERE state IN ('pending', 'blocked') AND ( \
                 (row_type = ?2 AND aggregate_id = CAST(?1 AS TEXT)) \
                 OR (row_type = ?3 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM items WHERE thread_id = ?1 AND kind = 'transcript')) \
                 OR (row_type = ?4 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM live_alert WHERE meeting_id = ?1)) \
                 OR (row_type = ?5 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM profile_suggestion WHERE source_meeting_id = ?1)) \
                 OR (row_type = ?6 AND aggregate_id IN (SELECT p.value || speaker_id FROM meeting_speaker, json_each(?7) p WHERE meeting_id = ?1)))",
                params![
                    id,
                    OUTBOX_ROW_TYPE_MEETING,
                    OUTBOX_ROW_TYPE_ITEMS,
                    OUTBOX_ROW_TYPE_LIVE_ALERT,
                    OUTBOX_ROW_TYPE_PROFILE_SUGGESTION,
                    OUTBOX_ROW_TYPE_MEETING_SPEAKER,
                    speaker_prefixes,
                ],
            )?;
            // The delivered rows' payloads hold its text. The meeting's, its transcript items', live alerts' and
            // speakers' relay rows were snapshotted above; its profile suggestions' and its follow-up runs' are
            // recorded for deletion here.
            let at = now_unix_ms();
            crate::client_forget::take_delivered(
                &tx,
                OUTBOX_ROW_TYPE_PROFILE_SUGGESTION,
                "aggregate_id IN (SELECT CAST(id AS TEXT) FROM profile_suggestion WHERE source_meeting_id = CAST(?1 AS INTEGER))",
                &id.to_string(),
                at,
            )?;
            let runs: Vec<String> = tx
                .prepare("SELECT CAST(routine_run_id AS TEXT) FROM meeting_followup WHERE meeting_id = ?1 AND routine_run_id IS NOT NULL")?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            for run in runs {
                crate::client_forget::cancel_unsent(&tx, OUTBOX_ROW_TYPE_ROUTINE_RUN, &run)?;
                crate::client_forget::take_delivered_aggregate(&tx, OUTBOX_ROW_TYPE_ROUTINE_RUN, &run, at)?;
                tx.execute("DELETE FROM routine_run WHERE id = CAST(?1 AS INTEGER)", [&run])?;
            }
            tx.execute(
                "DELETE FROM sync_outbox WHERE +state = 'delivered' AND ( \
                 (row_type = ?2 AND aggregate_id = CAST(?1 AS TEXT)) \
                 OR (row_type = ?3 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM items WHERE thread_id = ?1 AND kind = 'transcript')) \
                 OR (row_type = ?4 AND aggregate_id IN (SELECT CAST(id AS TEXT) FROM live_alert WHERE meeting_id = ?1)) \
                 OR (row_type = ?5 AND aggregate_id IN (SELECT p.value || speaker_id FROM meeting_speaker, json_each(?6) p WHERE meeting_id = ?1)))",
                params![
                    id,
                    OUTBOX_ROW_TYPE_MEETING,
                    OUTBOX_ROW_TYPE_ITEMS,
                    OUTBOX_ROW_TYPE_LIVE_ALERT,
                    OUTBOX_ROW_TYPE_MEETING_SPEAKER,
                    speaker_prefixes,
                ],
            )?;
            // The people its speakers were: kept unless no other meeting names them (below).
            let people: Vec<String> = tx
                .prepare("SELECT DISTINCT person_key FROM meeting_speaker WHERE meeting_id = ?1 AND person_key IS NOT NULL")?
                .query_map([id], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            tx.execute("DELETE FROM meeting_followup WHERE meeting_id = ?1", [id])?;
            tx.execute("DELETE FROM kv_meta WHERE key = ?1", [format!("title_check:{id}")])?;
            Self::delete_meeting_rows_tx(&tx, id)?;
            // A person only this meeting's speakers were: their name goes too (voice prints went with the
            // speakers). Another device's copy stays until that device forgets it: `person` has no tombstone.
            for p in people {
                let used: bool = tx.query_row(
                    "SELECT EXISTS (SELECT 1 FROM meeting_speaker WHERE person_key = ?1) \
                     OR EXISTS (SELECT 1 FROM meeting_speaker_pending WHERE person_key = ?1)",
                    [&p],
                    |r| r.get(0),
                )?;
                if !used {
                    tx.execute(
                        "DELETE FROM sync_outbox WHERE row_type = ?1 AND aggregate_id = ?2 AND state IN ('pending', 'blocked')",
                        params![OUTBOX_ROW_TYPE_PERSON, p],
                    )?;
                    crate::client_forget::take_delivered_aggregate(&tx, OUTBOX_ROW_TYPE_PERSON, &p, at)?;
                    tx.execute("DELETE FROM person WHERE person_key = ?1", [&p])?;
                }
            }
        }
        // Even when the meeting row is already gone, its map entry must not outlive the forget.
        if let Some(id) = local {
            tx.execute(
                "DELETE FROM sync_meeting_map WHERE local_meeting_id = ?1",
                params![id],
            )?;
        }
        if let Some(t) = identity {
            // The last copy of a meeting whose original was deleted here before: the original's server rows go now.
            if self.is_former_device(&t.origin_device_id)? {
                tx.execute(
                    "INSERT OR IGNORE INTO meeting_server_cleanup (meeting_id, not_before_unix_ms, device_id) \
                     SELECT ?1, ?2 - ?3, ?4 WHERE ?2 IS NOT NULL AND NOT EXISTS (SELECT 1 FROM meeting WHERE id = ?1) \
                     AND EXISTS (SELECT 1 FROM pushed_meeting_row WHERE meeting_id = ?1)",
                    params![t.source_meeting_id, t.source_start_unix_ms, CLEANUP_CLOCK_MARGIN_MS, t.origin_device_id],
                )?;
            }
            tx.execute(
                "INSERT OR IGNORE INTO forgotten_meeting (origin_device_id, origin_epoch, source_meeting_id, forgotten_at_unix_ms) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![t.origin_device_id, t.origin_epoch.as_deref().unwrap_or(""), t.source_meeting_id, t.forgotten_at_unix_ms],
            )?;
            // Its steps by source key: pulled ones may have no local source_id. A tombstone for this
            // device's meeting id that matched no meeting here names an earlier database's meeting.
            if local.is_some()
                || self.own_device_id().as_deref() != Some(t.origin_device_id.as_str())
            {
                crate::topics::steps::delete_meeting_steps(
                    &tx,
                    &t.origin_device_id,
                    t.source_meeting_id,
                )?;
            }
            // Rows that reached this device before their meeting and wait for it: it never comes now.
            tx.execute(
                "DELETE FROM meeting_speaker_pending WHERE origin_device_id = ?1 AND source_meeting_id = ?2",
                params![t.origin_device_id, t.source_meeting_id],
            )?;
            // The edits kept for it from other computers: its title and summary go with it.
            tx.execute(
                "DELETE FROM meeting_edit WHERE origin_device_id = ?1 AND source_meeting_id = ?2",
                params![t.origin_device_id, t.source_meeting_id],
            )?;
            tx.execute(
                "DELETE FROM live_alert WHERE meeting_id IS NULL AND origin_device_id = ?1 AND source_meeting_id = ?2",
                params![t.origin_device_id, t.source_meeting_id],
            )?;
            if let Some(own) = enqueue_as {
                let local_seq = Self::next_local_seq_tx(&tx)?;
                sync_outbox::enqueue_outbox_tx(
                    &tx,
                    NewOutboxOperation {
                        device_id: own.to_string(),
                        local_seq,
                        row_type: OUTBOX_ROW_TYPE_MEETING_FORGOTTEN.to_string(),
                        aggregate_type: OUTBOX_ROW_TYPE_MEETING_FORGOTTEN.to_string(),
                        // The dispatcher's identity is `<row_type>:<aggregate_id>`: `meeting_forgotten:<device>:<id>`.
                        aggregate_id: format!("{}:{}", t.origin_device_id, t.source_meeting_id),
                        operation_kind: OutboxOperationKind::Tombstone,
                        payload_json: serde_json::to_string(t).map_err(json_to_sql_error)?,
                        connector: OUTBOX_CONNECTOR.to_string(),
                    },
                    now_unix_ms(),
                )?;
            }
        }
        // A peer's forget applied here (a meeting removed, nothing to send): the index clean-up is owed, recorded
        // in this transaction so the returned file list never depends on a later write (14a review, Minor 5).
        if files.is_some() && identity.is_some() && enqueue_as.is_none() {
            crate::client_forget::owe_client_cleanup(&tx)?;
        }
        tx.commit()?;
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MeetingStatus, MeetingTrigger, NewMeeting, NewTranscriptSegment, RetentionPolicy};

    fn meeting(store: &Store, device_id: &str, start_unix_ms: i64) -> i64 {
        store
            .insert_meeting(&NewMeeting {
                device_id: device_id.into(),
                start_unix_ms,
                end_unix_ms: None,
                title: "Standup".into(),
                attendees: Vec::new(),
                trigger: MeetingTrigger::Manual,
                audio_path: Some("/tmp/a.m4a".into()),
                status: MeetingStatus::Recording,
            })
            .unwrap()
    }

    fn segments(store: &Store, meeting_id: i64) {
        let seg = |start_cs: i64| NewTranscriptSegment {
            meeting_id,
            start_cs,
            speaker_label: "Me".into(),
            text: "hi".into(),
        };
        store
            .insert_transcript_segments(&[seg(100), seg(200)])
            .unwrap();
    }

    /// `(row_type, aggregate_type, aggregate_id, operation_kind, state, device_id, payload)` of every outbox row.
    #[allow(clippy::type_complexity)]
    fn outbox(store: &Store) -> Vec<(String, String, String, String, String, String, String)> {
        let mut stmt = store
            .conn
            .prepare(
                "SELECT row_type, aggregate_type, aggregate_id, operation_kind, state, device_id, payload_json \
                 FROM sync_outbox ORDER BY local_seq",
            )
            .unwrap();
        stmt.query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect()
    }

    fn tombstones(store: &Store) -> Vec<(String, String, String, MeetingForgotten)> {
        outbox(store)
            .into_iter()
            .filter(|r| r.0 == OUTBOX_ROW_TYPE_MEETING_FORGOTTEN)
            .map(|r| (r.1, r.2, r.3, serde_json::from_str(&r.6).unwrap()))
            .collect()
    }

    fn forgotten_count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM forgotten_meeting", [], |r| r.get(0))
            .unwrap()
    }

    /// Final pass 3: without its own device id the store can't tell its meetings from a peer's, so it hands
    /// back no audio or transcript path at all; an empty id counts as none.
    #[test]
    fn without_an_own_device_id_no_paths_are_handed_back() {
        for own in [None, Some("")] {
            let store = Store::open_in_memory().unwrap();
            if let Some(own) = own {
                store.set_own_device_id(own);
            }
            assert_eq!(store.own_device_id(), None);
            let id = meeting(&store, "dev-a", 5000);
            store
                .conn
                .execute(
                    "UPDATE meeting SET transcript_path = '/r/transcript-A.txt' WHERE id = ?1",
                    [id],
                )
                .unwrap();
            let files = store
                .delete_meeting_returning_files(id)
                .unwrap()
                .expect("deleted");
            assert_eq!((files.audio_path, files.transcript_path), (None, None));
            assert!(files.audio_paths.is_empty() && files.transcript_paths.is_empty());
        }
    }

    #[test]
    fn a_pulled_meetings_synced_transcript_path_is_never_handed_back_for_deletion() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-b");
        let local = meeting(&store, "dev-a", 5000);
        store.conn.execute("UPDATE meeting SET audio_path = NULL, transcript_path = '/etc/hosts' WHERE id = ?1", [local]).unwrap();
        store
            .record_sync_meeting_map_with_epoch("dev-a", 42, local, Some("epoch-a"))
            .unwrap();
        let t = MeetingForgotten {
            origin_device_id: "dev-a".into(),
            origin_epoch: Some("epoch-a".into()),
            source_meeting_id: 42,
            forgotten_at_unix_ms: 1,
            source_start_unix_ms: None,
        };

        let files = store.apply_meeting_forgotten(&t).unwrap().expect("deleted");
        assert_eq!(files.transcript_path, None, "a peer wrote that path");
        assert!(files.transcript_paths.is_empty() && files.audio_paths.is_empty());
        assert!(store.get_meeting(local).unwrap().is_none());
        // The index clean-up is owed with it (written in the forget's own transaction), and runs once.
        assert!(store.run_owed_client_cleanup().unwrap());
        assert!(!store.run_owed_client_cleanup().unwrap());
    }

    #[test]
    fn forget_own_meeting_enqueues_tombstone_with_epoch() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        store
            .complete_meeting(id, 6000, Some("/tmp/a.m4a"))
            .unwrap();
        let epoch = store.sync_entity_epoch().unwrap();

        let files = store
            .forget_meeting(id)
            .unwrap()
            .expect("files of the deleted meeting");
        assert_eq!(files.audio_path.as_deref(), Some("/tmp/a.m4a"));
        assert!(store.get_meeting(id).unwrap().is_none());

        let t = tombstones(&store);
        assert_eq!(t.len(), 1);
        let (aggregate_type, aggregate_id, kind, payload) = &t[0];
        assert_eq!(aggregate_type, "meeting_forgotten");
        assert_eq!(aggregate_id, &format!("dev-a:{id}"));
        assert_eq!(kind, "tombstone");
        assert_eq!(payload.origin_device_id, "dev-a");
        assert_eq!(payload.origin_epoch.as_deref(), Some(epoch.as_str()));
        assert_eq!(payload.source_meeting_id, id);
        assert!(store
            .is_meeting_forgotten("dev-a", Some(&epoch), id)
            .unwrap());
        assert!(
            store.forget_meeting(id).unwrap().is_none(),
            "a second forget finds nothing"
        );
        assert_eq!(tombstones(&store).len(), 1);
    }

    #[test]
    fn forget_pulled_meeting_uses_origin_identity() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-b");
        let local = meeting(&store, "dev-a", 5000);
        store
            .record_sync_meeting_map_with_epoch("dev-a", 42, local, Some("epoch-a"))
            .unwrap();
        store.record_sync_meeting_map("dev-a", 42, local).unwrap(); // no epoch: keeps the known one

        assert!(store.forget_meeting(local).unwrap().is_some());

        let t = tombstones(&store);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].1, "dev-a:42");
        assert_eq!(
            t[0].3,
            MeetingForgotten {
                origin_device_id: "dev-a".into(),
                origin_epoch: Some("epoch-a".into()),
                source_meeting_id: 42,
                forgotten_at_unix_ms: t[0].3.forgotten_at_unix_ms,
                source_start_unix_ms: Some(5000),
            }
        );
        assert_eq!(
            outbox(&store).last().unwrap().5,
            "dev-b",
            "this device pushes the tombstone"
        );
        assert_eq!(store.resolve_sync_meeting_map("dev-a", 42).unwrap(), None);
        assert!(store
            .is_meeting_forgotten("dev-a", Some("epoch-a"), 42)
            .unwrap());
        assert!(
            !store
                .is_meeting_forgotten("dev-a", Some("epoch-a"), local)
                .unwrap(),
            "not the local id"
        );
    }

    #[test]
    fn forget_cancels_pending_outbox_ops() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        let other = meeting(&store, "dev-a", 7000);
        segments(&store, other);
        store.complete_meeting(other, 8000, None).unwrap();
        assert_eq!(outbox(&store).len(), 6);

        store.forget_meeting(id).unwrap();

        let left: Vec<(String, String)> = outbox(&store).into_iter().map(|r| (r.0, r.4)).collect();
        assert_eq!(
            left,
            vec![
                ("items".to_string(), "pending".to_string()),
                ("items".to_string(), "pending".to_string()),
                ("meeting".to_string(), "pending".to_string()),
                ("meeting_forgotten".to_string(), "pending".to_string()),
            ],
            "only the other meeting's rows and the tombstone remain"
        );
    }

    #[test]
    fn retention_delete_emits_no_tombstone() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let old = meeting(&store, "dev-a", 5000);
        store.complete_meeting(old, 6000, None).unwrap();
        let deleted = meeting(&store, "dev-a", 5000);
        let policy = RetentionPolicy {
            meeting_days: Some(1),
            ..Default::default()
        };

        assert!(store
            .delete_meeting_returning_files(deleted)
            .unwrap()
            .is_some());
        assert_eq!(
            store
                .apply_retention(&policy, 10 * 86_400_000)
                .unwrap()
                .meetings_deleted,
            1
        );

        assert!(tombstones(&store).is_empty());
        assert_eq!(forgotten_count(&store), 0);
    }

    /// A peer that only knows a pre-release meeting (map epoch '') forgets it: the tombstone carries the
    /// meeting's start, and the recorder takes an unknown epoch only when id, device and start all match.
    #[test]
    fn an_unknown_epoch_tombstone_reaches_the_recorder_only_with_the_same_start() {
        let peer = Store::open_in_memory().unwrap();
        peer.set_own_device_id("dev-b");
        let copy = meeting(&peer, "dev-a", 5000);
        peer.record_sync_meeting_map("dev-a", 7, copy).unwrap();
        peer.forget_meeting(copy).unwrap().unwrap();
        let sent = &tombstones(&peer)[0].3;
        assert_eq!(
            (sent.origin_epoch.as_deref(), sent.source_start_unix_ms),
            (None, Some(5000))
        );

        let recorder = Store::open_in_memory().unwrap();
        recorder.set_own_device_id("dev-a");
        let own = meeting(&recorder, "dev-a", 5000);
        let at = |start: Option<i64>| MeetingForgotten {
            source_meeting_id: own,
            source_start_unix_ms: start,
            ..sent.clone()
        };
        assert!(
            recorder
                .apply_meeting_forgotten(&at(None))
                .unwrap()
                .is_none(),
            "no start: never"
        );
        assert!(
            recorder
                .apply_meeting_forgotten(&at(Some(5001)))
                .unwrap()
                .is_none(),
            "another start: another meeting"
        );
        assert!(recorder.get_meeting(own).unwrap().is_some());
        assert!(recorder
            .apply_meeting_forgotten(&at(Some(5000)))
            .unwrap()
            .is_some());
        assert!(recorder.get_meeting(own).unwrap().is_none());
        assert_eq!(
            recorder.meetings_awaiting_tag_delete().unwrap(),
            vec![own],
            "its server rows go next"
        );
    }

    #[test]
    fn tombstone_does_not_match_new_epoch() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let own = meeting(&store, "dev-a", 5000);
        let pulled = meeting(&store, "dev-c", 5000);
        store
            .record_sync_meeting_map_with_epoch("dev-c", 9, pulled, Some("new-epoch"))
            .unwrap();
        let stale = |device: &str, source_meeting_id: i64, epoch: Option<&str>| MeetingForgotten {
            origin_device_id: device.into(),
            origin_epoch: epoch.map(String::from),
            source_meeting_id,
            forgotten_at_unix_ms: 1,
            source_start_unix_ms: None,
        };

        // A tombstone from an earlier database (same device, same ids, other epoch) deletes nothing.
        assert!(store
            .apply_meeting_forgotten(&stale("dev-a", own, Some("old-epoch")))
            .unwrap()
            .is_none());
        assert!(store
            .apply_meeting_forgotten(&stale("dev-c", 9, Some("old-epoch")))
            .unwrap()
            .is_none());
        assert!(store.get_meeting(own).unwrap().is_some());
        assert!(store.get_meeting(pulled).unwrap().is_some());
        assert!(!store
            .is_meeting_forgotten("dev-c", Some("new-epoch"), 9)
            .unwrap());
        assert!(store
            .is_meeting_forgotten("dev-c", Some("old-epoch"), 9)
            .unwrap());
        assert!(
            store.is_meeting_forgotten("dev-c", None, 9).unwrap(),
            "an unknown epoch matches"
        );

        // The recorder never takes an unknown epoch for its own meeting (its own epoch is always known).
        assert!(store
            .apply_meeting_forgotten(&stale("dev-a", own, None))
            .unwrap()
            .is_none());
        assert!(store.get_meeting(own).unwrap().is_some());

        // The same epoch, or an unknown one from a peer, does match; applying never enqueues a tombstone.
        let epoch = store.sync_entity_epoch().unwrap();
        assert!(store
            .apply_meeting_forgotten(&stale("dev-a", own, Some(&epoch)))
            .unwrap()
            .is_some());
        assert!(store
            .apply_meeting_forgotten(&stale("dev-c", 9, None))
            .unwrap()
            .is_some());
        assert!(store.get_meeting(own).unwrap().is_none());
        assert!(store.get_meeting(pulled).unwrap().is_none());
        assert!(tombstones(&store).is_empty());
        // Recorded once per identity, however often it arrives.
        let before = forgotten_count(&store);
        store
            .apply_meeting_forgotten(&stale("dev-c", 9, None))
            .unwrap();
        assert_eq!(forgotten_count(&store), before);
    }

    /// Claims every due outbox row as worker "w" and acknowledges it.
    fn deliver_all(store: &Store) -> Vec<crate::ClaimedOutboxOperation> {
        let ops = store
            .claim_due_outbox_batch(OUTBOX_CONNECTOR, "w", i64::MAX / 2, i64::MAX / 2 + 1, 100)
            .unwrap();
        for op in &ops {
            assert!(store
                .acknowledge_outbox_operation(&op.operation_id, "w", "ok", i64::MAX / 2)
                .unwrap());
        }
        ops
    }

    /// `(local_seq, row_type)` of the delivered `ops` about meeting `id`: its meeting row and its items.
    fn rows_of(
        store: &Store,
        ops: &[crate::ClaimedOutboxOperation],
        id: i64,
    ) -> Vec<(i64, String)> {
        let items: Vec<String> = {
            let mut stmt = store
                .conn
                .prepare("SELECT CAST(id AS TEXT) FROM items WHERE thread_id = ?1")
                .unwrap();
            stmt.query_map(params![id], |r| r.get(0))
                .unwrap()
                .map(Result::unwrap)
                .collect()
        };
        let mut rows: Vec<(i64, String)> = ops
            .iter()
            .filter(|op| {
                (op.row_type == OUTBOX_ROW_TYPE_MEETING && op.aggregate_id == id.to_string())
                    || (op.row_type == OUTBOX_ROW_TYPE_ITEMS && items.contains(&op.aggregate_id))
            })
            .map(|op| (op.local_seq, op.row_type.clone()))
            .collect();
        rows.sort();
        rows
    }

    #[test]
    fn pushed_rows_include_delivered_outbox_rows() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        let ops = deliver_all(&store);
        let mut expected = rows_of(&store, &ops, id);
        assert_eq!(expected.len(), 3, "two items and the meeting");
        store
            .record_pushed_meeting_row(id, 999, "transcript_segment")
            .unwrap();
        store
            .record_pushed_meeting_row(id, 999, "transcript_segment")
            .unwrap();
        assert_eq!(
            store.pushed_meeting_rows(id).unwrap(),
            vec![(999, "transcript_segment".to_string())]
        );

        store.forget_meeting(id).unwrap();
        expected.push((999, "transcript_segment".into()));
        expected.sort();
        assert_eq!(
            store.pushed_meeting_rows(id).unwrap(),
            expected,
            "snapshotted before the delete"
        );
    }

    /// Perf review item 36: a delivered meeting's and transcript line's payload is emptied, and a forget still
    /// finds every one of its delivered rows (by `aggregate_id`). Other row types keep their payload.
    #[test]
    fn a_forget_finds_delivered_rows_whose_payload_was_dropped() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        store.upsert_person("sam@x.com", "Sam", Some("sam@x.com")).unwrap();
        let ops = deliver_all(&store);
        let expected = rows_of(&store, &ops, id);
        assert_eq!(expected.len(), 3, "two items and the meeting");
        let payload = |row_type: &str| -> Vec<String> {
            let mut stmt = store.conn.prepare("SELECT payload_json FROM sync_outbox WHERE row_type = ?1 AND state = 'delivered'").unwrap();
            stmt.query_map([row_type], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        assert!(payload(OUTBOX_ROW_TYPE_MEETING).iter().all(String::is_empty));
        assert!(payload(OUTBOX_ROW_TYPE_ITEMS).iter().all(String::is_empty));
        let person = payload(crate::OUTBOX_ROW_TYPE_PERSON);
        assert!(!person.is_empty() && person.iter().all(|p| p.contains("Sam")), "a person row keeps its text: {person:?}");

        store.forget_meeting(id).unwrap();
        assert_eq!(store.pushed_meeting_rows(id).unwrap(), expected, "every delivered row is still found");
    }

    /// Rows delivered before payloads were dropped are emptied by the sweep, once.
    #[test]
    fn the_sweep_empties_payloads_delivered_before() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        deliver_all(&store);
        store.conn.execute("UPDATE sync_outbox SET payload_json = '{\"old\":1}'", []).unwrap();
        assert_eq!(store.drop_delivered_outbox_payloads().unwrap(), 3);
        assert_eq!(store.drop_delivered_outbox_payloads().unwrap(), 0);
    }

    fn pushed_count(store: &Store) -> i64 {
        store
            .conn
            .query_row("SELECT COUNT(*) FROM pushed_meeting_row", [], |r| r.get(0))
            .unwrap()
    }

    /// Final pass 7: retention, merge and a plain delete (the split's discard) leave no `pushed_meeting_row`
    /// behind for the meeting they delete, and only for it.
    #[test]
    fn other_meeting_deletes_prune_pushed_rows() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let old = meeting(&store, "dev-a", 5000);
        store.complete_meeting(old, 6000, None).unwrap();
        let kept = meeting(&store, "dev-a", 20 * 86_400_000);
        for m in [old, kept] {
            store.record_pushed_meeting_row(m, 1, "items").unwrap();
        }
        let policy = RetentionPolicy {
            meeting_days: Some(1),
            ..Default::default()
        };
        assert_eq!(
            store
                .apply_retention(&policy, 10 * 86_400_000)
                .unwrap()
                .meetings_deleted,
            1
        );
        assert!(
            store.pushed_meeting_rows(old).unwrap().is_empty(),
            "retention"
        );
        assert_eq!(store.pushed_meeting_rows(kept).unwrap().len(), 1);

        assert!(store
            .delete_meeting_returning_files(kept)
            .unwrap()
            .is_some());
        assert_eq!(pushed_count(&store), 0, "a plain delete");
    }

    #[test]
    fn a_merge_prunes_the_merged_meetings_pushed_rows() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let into = meeting(&store, "dev-a", 5000);
        store.complete_meeting(into, 6000, None).unwrap();
        let from = meeting(&store, "dev-a", 7000);
        store.complete_meeting(from, 8000, None).unwrap();
        store.record_pushed_meeting_row(from, 1, "items").unwrap();
        assert_eq!(
            store.previous_mergeable_meeting(from, "dev-a").unwrap(),
            Some(into)
        );
        store.merge_into_previous(into, from).unwrap();
        assert!(store.get_meeting(from).unwrap().is_none());
        assert_eq!(pushed_count(&store), 0);
    }

    /// Final pass 2: the meeting's delivered live alerts and own speaker rows are snapshotted too.
    #[test]
    fn pushed_rows_include_delivered_alert_and_speaker_rows() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        let other = meeting(&store, "dev-a", 7000);
        for m in [id, other] {
            store
                .insert_live_alert(&crate::live_alert::NewLiveAlert {
                    meeting_id: m,
                    meeting_title: "T".into(),
                    quote: "q".into(),
                    restatement: "r".into(),
                    asker: None,
                    at_cs: 0,
                    created_at_unix_ms: 1,
                })
                .unwrap();
            store.complete_meeting(m, 8000, None).unwrap();
            store.upsert_person("sam@x.com", "Sam", None).unwrap();
            store
                .set_meeting_speaker(m, 0, Some("sam@x.com"), None)
                .unwrap();
        }
        let ops = deliver_all(&store);
        let alert_id: String = store
            .conn
            .query_row(
                "SELECT CAST(id AS TEXT) FROM live_alert WHERE meeting_id = ?1",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        let mut extra: Vec<(i64, String)> = ops
            .iter()
            .filter(|op| {
                (op.row_type == OUTBOX_ROW_TYPE_LIVE_ALERT && op.aggregate_id == alert_id)
                    || (op.row_type == OUTBOX_ROW_TYPE_MEETING_SPEAKER
                        && op.aggregate_id == format!(":{id}:0"))
            })
            .map(|op| (op.local_seq, op.row_type.clone()))
            .collect();
        assert_eq!(extra.len(), 2, "{ops:?}");
        store
            .conn
            .execute("DELETE FROM pushed_meeting_row", [])
            .unwrap(); // only the snapshot names them now

        store.forget_meeting(id).unwrap();
        let mut expected = rows_of(&store, &ops, id);
        expected.append(&mut extra);
        expected.sort();
        assert_eq!(store.pushed_meeting_rows(id).unwrap(), expected);
    }

    /// The snapshot takes the delivered meeting and transcript rows of that meeting only, on apply too.
    #[test]
    fn forget_snapshots_only_that_meetings_delivered_rows() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        let other = meeting(&store, "dev-a", 7000);
        segments(&store, other);
        store.complete_meeting(other, 8000, None).unwrap();
        let ops = deliver_all(&store);
        let expected = rows_of(&store, &ops, id);
        assert_eq!(expected.len(), 3);

        let epoch = store.sync_entity_epoch().unwrap();
        let t = MeetingForgotten {
            origin_device_id: "dev-a".into(),
            origin_epoch: Some(epoch),
            source_meeting_id: id,
            forgotten_at_unix_ms: 1,
            source_start_unix_ms: None,
        };
        assert!(store.apply_meeting_forgotten(&t).unwrap().is_some());

        assert_eq!(store.pushed_meeting_rows(id).unwrap(), expected);
        assert!(store.pushed_meeting_rows(other).unwrap().is_empty());
        let all: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM pushed_meeting_row", [], |r| r.get(0))
            .unwrap();
        assert_eq!(all, 3);
    }

    /// The snapshot's outbox and items lookups are index seeks, not table scans.
    #[test]
    fn snapshot_lookups_use_indexes() {
        let store = Store::open_in_memory().unwrap();
        let mut stmt = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {SNAPSHOT_DELIVERED_ROWS}"))
            .unwrap();
        let p = stmt
            .query_map(
                params![
                    1,
                    OUTBOX_ROW_TYPE_MEETING,
                    OUTBOX_ROW_TYPE_ITEMS,
                    OUTBOX_ROW_TYPE_LIVE_ALERT,
                    OUTBOX_ROW_TYPE_MEETING_SPEAKER,
                    "[]",
                ],
                |r| r.get::<_, String>(3),
            )
            .unwrap()
            .map(Result::unwrap)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(p.contains("idx_sync_outbox_aggregate"), "{p}");
        assert!(p.contains("idx_items_thread"), "{p}");
        assert!(p.contains("idx_live_alert_meeting"), "{p}");
        assert!(p.contains("meeting_speaker"), "{p}");
        assert!(
            !p.contains("SCAN sync_outbox")
                && !p.contains("SCAN items")
                && !p.contains("SCAN live_alert")
                && !p.contains("SCAN meeting_speaker"),
            "{p}"
        );
    }

    #[test]
    fn forget_without_identity_records_nothing() {
        // No device id set: deleted here only.
        let store = Store::open_in_memory().unwrap();
        let id = meeting(&store, "dev-a", 5000);
        assert!(store.forget_meeting(id).unwrap().is_some());
        assert_eq!(forgotten_count(&store), 0);
        assert!(tombstones(&store).is_empty());

        // A peer's meeting with no map entry (a build that didn't send its source id): same.
        store.set_own_device_id("dev-b");
        let legacy = meeting(&store, "dev-a", 5000);
        assert!(store.forget_meeting(legacy).unwrap().is_some());
        assert!(store.get_meeting(legacy).unwrap().is_none());
        assert_eq!(forgotten_count(&store), 0);
        assert!(tombstones(&store).is_empty());
    }

    #[test]
    fn applying_clears_the_map_entry_of_a_meeting_already_gone() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-b");
        let local = meeting(&store, "dev-a", 5000);
        store
            .record_sync_meeting_map_with_epoch("dev-a", 42, local, Some("e"))
            .unwrap();
        store.delete_meeting(local).unwrap();
        let t = MeetingForgotten {
            origin_device_id: "dev-a".into(),
            origin_epoch: Some("e".into()),
            source_meeting_id: 42,
            forgotten_at_unix_ms: 1,
            source_start_unix_ms: None,
        };

        assert!(store.apply_meeting_forgotten(&t).unwrap().is_none());
        assert_eq!(store.resolve_sync_meeting_map("dev-a", 42).unwrap(), None);
        assert!(store.is_meeting_forgotten("dev-a", Some("e"), 42).unwrap());
    }

    #[test]
    fn forget_cancels_blocked_ops_and_keeps_leased_ones() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        segments(&store, id);
        store.complete_meeting(id, 6000, None).unwrap();
        let ops = store
            .claim_due_outbox_batch(OUTBOX_CONNECTOR, "w", i64::MAX / 2, i64::MAX / 2 + 1, 100)
            .unwrap();
        assert_eq!(ops.len(), 3);
        for op in &ops[..2] {
            store
                .release_outbox_after_failure(
                    &op.operation_id,
                    "w",
                    crate::DeliveryFailureClass::NeedsAuthentication,
                    "auth",
                    "",
                    None,
                    i64::MAX / 2,
                )
                .unwrap();
        }
        let states: Vec<String> = outbox(&store).into_iter().map(|r| r.4).collect();
        assert_eq!(states, ["blocked", "blocked", "leased"]);

        store.forget_meeting(id).unwrap();

        let left: Vec<(String, String)> = outbox(&store).into_iter().map(|r| (r.0, r.4)).collect();
        assert_eq!(
            left,
            vec![
                (ops[2].row_type.clone(), "leased".to_string()),
                ("meeting_forgotten".to_string(), "pending".to_string())
            ]
        );
    }

    #[test]
    fn origin_epoch_column_is_added_to_an_existing_map() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE items (id INTEGER PRIMARY KEY, thread_id INTEGER);
             CREATE TABLE sync_meeting_map (peer_device_id TEXT NOT NULL, source_meeting_id INTEGER NOT NULL, \
             local_meeting_id INTEGER NOT NULL, PRIMARY KEY (peer_device_id, source_meeting_id));
             INSERT INTO sync_meeting_map VALUES ('dev-a', 42, 7);",
        )
        .unwrap();
        ensure_forget_tables(&conn).unwrap();
        ensure_forget_tables(&conn).unwrap();
        let epoch: String = conn
            .query_row("SELECT origin_epoch FROM sync_meeting_map", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(epoch, "");
    }

    /// Start fresh sends a peer's meeting; it is deleted while its row is on the way, and the row is recorded after.
    #[test]
    fn a_row_that_arrives_after_the_forget_during_a_repush_is_still_cleaned_up() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-b", 5000);
        store.record_sync_meeting_map_with_epoch("dev-b", 70, id, Some("epoch-b")).unwrap();
        store.begin_start_fresh_repush().unwrap();
        store.forget_meeting(id).unwrap().unwrap();
        store.record_pushed_meeting_row_as("dev-b", id, 9, "meeting").unwrap();
        let rows = store.forgotten_pushed_meeting_rows(10).unwrap();
        assert_eq!(rows, [(id, 9, "meeting".to_string(), 5000 - CLEANUP_CLOCK_MARGIN_MS, "dev-b".to_string())]);
        assert!(store.meetings_awaiting_tag_delete().unwrap().is_empty(), "by its exact key only");
    }

    /// A restored library gave the old computer's later meeting 2 a free id, and has another meeting under id 2.
    #[test]
    fn a_name_finds_the_meeting_it_belongs_to() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-new");
        store.set_meta("backup:former_device_ids", "[\"dev-a\"]").unwrap();
        let (one, two, three) = (meeting(&store, "dev-a", 1), meeting(&store, "dev-a", 2), meeting(&store, "dev-a", 3));
        store.record_sync_meeting_map_with_epoch("dev-a", two, three, None).unwrap();
        store.record_sync_meeting_map_with_epoch("dev-a", 90, two, None).unwrap();
        assert_eq!(store.meeting_named("dev-a", one).unwrap(), Some(one), "written here");
        assert_eq!(store.meeting_named("dev-a", two).unwrap(), Some(three), "paired, not the one that has the number");
        assert_eq!(store.meeting_named("dev-a", 90).unwrap(), Some(two));
        assert_eq!(store.meeting_named("dev-b", one).unwrap(), None);
    }

    #[test]
    fn cleanup_lists_only_own_meetings_forgotten_in_this_epoch() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = meeting(&store, "dev-a", 5000);
        store
            .record_pushed_meeting_rows(&[(id, 7, "meeting"), (id, 8, "items")])
            .unwrap();
        store
            .record_pushed_meeting_rows(&[(id + 1, 9, "meeting")])
            .unwrap();
        let tombstone = |device: &str, epoch: Option<&str>| MeetingForgotten {
            origin_device_id: device.into(),
            origin_epoch: epoch.map(Into::into),
            source_meeting_id: id,
            forgotten_at_unix_ms: 1,
            source_start_unix_ms: None,
        };
        store
            .apply_meeting_forgotten(&tombstone("dev-b", None))
            .unwrap();
        store
            .apply_meeting_forgotten(&tombstone("dev-a", Some("an-older-database")))
            .unwrap();
        store
            .apply_meeting_forgotten(&tombstone("dev-a", None))
            .unwrap();
        assert!(store.get_meeting(id).unwrap().is_some());
        assert!(
            store.forgotten_pushed_meeting_rows(10).unwrap().is_empty(),
            "another device's, another epoch's, or an unknown epoch's"
        );

        store
            .apply_meeting_forgotten(&tombstone(
                "dev-a",
                Some(&store.sync_entity_epoch().unwrap()),
            ))
            .unwrap();
        let rows = store.forgotten_pushed_meeting_rows(10).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter().all(|r| r.3 == 5000 - CLEANUP_CLOCK_MARGIN_MS),
            "bounded by the meeting's start"
        );
        let keys: Vec<(i64, i64, String)> = rows.into_iter().map(|r| (r.0, r.1, r.2)).collect();
        store.clear_pushed_meeting_rows(&keys).unwrap();
        assert!(store.forgotten_pushed_meeting_rows(10).unwrap().is_empty());
        assert_eq!(store.meetings_awaiting_tag_delete().unwrap(), vec![id]);
        store.mark_meeting_tag_deleted(id).unwrap();
        assert!(store.meetings_awaiting_tag_delete().unwrap().is_empty());
        assert_eq!(
            store.pushed_meeting_rows(id + 1).unwrap().len(),
            1,
            "another meeting's record stays"
        );
    }

    /// Forgetting a meeting (here or by a peer's tombstone) takes the people only it knew, its follow-ups and
    /// the runs they drafted; a person another meeting knows stays.
    /// A keep-for-N-months expiry deletes the meeting here only (spec 4.3): the rows a forget removes here
    /// go, but nothing is queued, recorded as forgotten or recorded for relay deletion.
    #[test]
    fn an_expiry_deletes_the_meeting_here_only() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let gone = meeting(&store, "dev-a", 1_000);
        let kept = meeting(&store, "dev-a", 2_000);
        segments(&store, gone);
        store.conn.execute("UPDATE meeting SET status = 'completed'", []).unwrap();
        store.upsert_person("only", "Pat", None).unwrap();
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO meeting_speaker (meeting_id, speaker_id, person_key, updated_at_unix_ms) VALUES ({gone}, 0, 'only', 1);
                 INSERT INTO routine (id, name, template, schedule_hhmm, created_at_unix_ms) VALUES (1, 'r', 't', '09:00', 1);
                 INSERT INTO routine_run (id, routine_id, ran_at_unix_ms, status, output_summary, output_json) VALUES (7, 1, 1, 'ok', 'draft', '{{}}');
                 INSERT INTO meeting_followup (meeting_id, text, routine_run_id, created_at_unix_ms) VALUES ({gone}, 'reply', 7, 1);
                 INSERT INTO pushed_meeting_row (meeting_id, local_seq, row_type) VALUES ({gone}, 3, 'meeting');"
            ))
            .unwrap();
        let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        // Not pushed yet: with sync on, the expiry waits and changes nothing.
        let err = store.expire_meeting_here(gone, true).unwrap_err();
        assert!(crate::client_forget::is_unsent_ops(&err));
        assert_eq!(count("SELECT COUNT(*) FROM meeting"), 2);
        store.set_sync_push_cursor(i64::MAX).unwrap();
        store
            .conn
            .execute("UPDATE sync_outbox SET state = 'delivered', delivered_at_unix_ms = 5, remote_receipt = 'sync_row:x'", [])
            .unwrap();
        for (seq, m) in [(901, gone), (902, kept)] {
            store
                .conn
                .execute(
                    "INSERT INTO sync_outbox (operation_id, device_id, local_seq, row_type, aggregate_type, aggregate_id, \
                     operation_kind, payload_json, connector, state, next_attempt_at_unix_ms, created_at_unix_ms, \
                     updated_at_unix_ms, delivered_at_unix_ms, remote_receipt) \
                     VALUES (?1, 'dev-a', ?2, 'meeting', 'meeting', ?3, 'upsert', '{}', 'c', 'delivered', 0, 0, 0, 5, 'sync_row:x')",
                    params![format!("op{seq}"), seq, m.to_string()],
                )
                .unwrap();
        }

        assert!(store.expire_meeting_here(gone, true).unwrap().is_some());
        assert_eq!(count(&format!("SELECT COUNT(*) FROM meeting WHERE id = {gone}")), 0);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM meeting WHERE id = {kept}")), 1);
        assert_eq!(count(&format!("SELECT COUNT(*) FROM transcript_segment WHERE meeting_id = {gone}")), 0);
        assert_eq!(count("SELECT COUNT(*) FROM person WHERE person_key = 'only'"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM meeting_followup"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM routine_run"), 0);
        for table in ["forgotten_meeting", "meeting_server_cleanup", "pushed_meeting_row", "client_relay_cleanup"] {
            assert_eq!(count(&format!("SELECT COUNT(*) FROM {table}")), 0, "{table}");
        }
        assert_eq!(count("SELECT COUNT(*) FROM sync_outbox WHERE operation_kind = 'tombstone'"), 0);
        let op = |m: i64| count(&format!("SELECT COUNT(*) FROM sync_outbox WHERE row_type = 'meeting' AND aggregate_id = '{m}'"));
        assert_eq!(op(gone), 0, "the expired meeting's delivered op goes here");
        assert!(op(kept) >= 1, "the kept meeting's op stays");
        assert!(store.expire_meeting_here(gone, true).unwrap().is_none(), "a re-run finds it gone");
    }

    #[test]
    fn forgetting_takes_its_only_people_followups_and_their_runs() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let gone = meeting(&store, "dev-a", 1_000);
        let kept = meeting(&store, "dev-a", 2_000);
        store.upsert_person("only", "Pat", None).unwrap();
        store.upsert_person("both", "Sam", None).unwrap();
        for (m, s, p) in [(gone, 0, "only"), (gone, 1, "both"), (kept, 0, "both")] {
            store
                .conn
                .execute(
                    "INSERT INTO meeting_speaker (meeting_id, speaker_id, person_key, updated_at_unix_ms) VALUES (?1, ?2, ?3, 1)",
                    params![m, s, p],
                )
                .unwrap();
        }
        store
            .conn
            .execute_batch(&format!(
                "INSERT INTO routine (id, name, template, schedule_hhmm, created_at_unix_ms) VALUES (1, 'r', 't', '09:00', 1);
                 INSERT INTO routine_run (id, routine_id, ran_at_unix_ms, status, output_summary, output_json) VALUES (7, 1, 1, 'ok', 'draft', '{{}}');
                 INSERT INTO meeting_followup (meeting_id, text, routine_run_id, created_at_unix_ms) VALUES ({gone}, 'reply', 7, 1);"
            ))
            .unwrap();
        store.forget_meeting(gone).unwrap().unwrap();
        let count = |sql: &str| -> i64 { store.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM person WHERE person_key = 'only'"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM person WHERE person_key = 'both'"), 1);
        assert_eq!(count("SELECT COUNT(*) FROM meeting_followup"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM routine_run"), 0);
    }

    /// A peer applying the tombstone does the same widened clean-up for its copy of the meeting: the person
    /// only it knew, its follow-up and drafted run, and the delivered speaker op it sent under the origin's
    /// prefix (`<origin>:<source id>:<speaker>`).
    #[test]
    fn a_peer_applying_the_tombstone_takes_the_same_rows() {
        let a = Store::open_in_memory().unwrap();
        a.set_own_device_id("dev-a");
        let b = Store::open_in_memory().unwrap();
        b.set_own_device_id("dev-b");
        let source = meeting(&a, "dev-a", 1_000);
        // B's copy, pulled from A.
        let copy = meeting(&b, "dev-a", 1_000);
        b.conn
            .execute(
                "INSERT INTO sync_meeting_map (peer_device_id, source_meeting_id, local_meeting_id, origin_epoch) VALUES ('dev-a', ?1, ?2, '')",
                params![source, copy],
            )
            .unwrap();
        b.upsert_person("only", "Pat", None).unwrap();
        b.conn
            .execute_batch(&format!(
                "INSERT INTO meeting_speaker (meeting_id, speaker_id, person_key, updated_at_unix_ms) VALUES ({copy}, 0, 'only', 1);
                 INSERT INTO routine (id, name, template, schedule_hhmm, created_at_unix_ms) VALUES (1, 'r', 't', '09:00', 1);
                 INSERT INTO routine_run (id, routine_id, ran_at_unix_ms, status, output_summary, output_json) VALUES (7, 1, 1, 'ok', 'draft', '{{}}');
                 INSERT INTO meeting_followup (meeting_id, text, routine_run_id, created_at_unix_ms) VALUES ({copy}, 'reply', 7, 1);
                 UPDATE sync_outbox SET state = 'delivered', delivered_at_unix_ms = 5, remote_receipt = 'sync_row:x';"
            ))
            .unwrap();
        // B's own speaker op about A's meeting, delivered, named under the origin's prefix.
        b.conn
            .execute(
                "INSERT INTO sync_outbox (operation_id, device_id, local_seq, row_type, aggregate_type, aggregate_id, \
                 operation_kind, payload_json, state, connector, next_attempt_at_unix_ms, created_at_unix_ms, updated_at_unix_ms, \
                 delivered_at_unix_ms, remote_receipt) \
                 VALUES ('op-spk', 'dev-b', 900, ?1, ?1, ?2, 'upsert', '{\"person_key\":\"only\"}', 'delivered', 'c', 0, 1, 1, 5, 'sync_row:x')",
                params![OUTBOX_ROW_TYPE_MEETING_SPEAKER, format!("dev-a:{source}:0")],
            )
            .unwrap();
        let tombstone = MeetingForgotten {
            origin_device_id: "dev-a".into(),
            origin_epoch: None,
            source_meeting_id: source,
            forgotten_at_unix_ms: 9,
            source_start_unix_ms: Some(1_000),
        };
        assert!(b.apply_meeting_forgotten(&tombstone).unwrap().is_some());
        let count = |sql: &str| -> i64 { b.conn.query_row(sql, [], |r| r.get(0)).unwrap() };
        assert_eq!(count("SELECT COUNT(*) FROM person"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM meeting_followup"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM routine_run"), 0);
        assert_eq!(count("SELECT COUNT(*) FROM sync_outbox WHERE row_type IN ('meeting_speaker', 'person')"), 0);
    }
}
