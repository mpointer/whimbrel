//! Rows a pull meets that this library already holds, though no sync map says so.
//!
//! After a restore is undone ("Go back to what I had") the computer runs under a new device id, so everything it sent
//! under the old one now looks like a peer's. The library still holds those rows, as the author wrote them, with no
//! `sync_row_map` or `sync_meeting_map` entry: applied as a peer's, each would be added a second time.
//!
//! A row is the same one when its author and sequence match. A meeting, run or alert is named by the author's own local
//! id, which means something here only when the author's library was this one: the same `sync_entity_epoch`.

use rusqlite::{params, OptionalExtension};

use crate::Store;

/// The ids this computer had before a restore that was undone (a JSON list; both apps write it).
pub const FORMER_DEVICE_IDS_KEY: &str = "backup:former_device_ids";

impl Store {
    /// Whether `device_id` is an id this computer had before.
    pub fn is_former_device(&self, device_id: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM kv_meta k, json_each(CASE WHEN json_valid(k.value) THEN k.value ELSE '[]' END) f \
             WHERE k.key = ?1 AND f.value = ?2)",
            [FORMER_DEVICE_IDS_KEY, device_id],
            |r| r.get(0),
        )
    }

    /// Before the first pull of a former id of this computer: start after everything this library has numbered, all of
    /// which it wrote itself. Without it the whole history is downloaded again, and what was deleted here since comes back.
    /// An id that has a position keeps it. Reads first: nearly every library has no former id, and a write each round could
    /// be refused by a busy database.
    pub fn start_former_devices_at_own_seq(&self) -> rusqlite::Result<()> {
        let new: Vec<String> = self
            .conn
            .prepare(
                "SELECT f.value FROM kv_meta k, json_each(CASE WHEN json_valid(k.value) THEN k.value ELSE '[]' END) f \
                 WHERE k.key = ?1 AND f.type = 'text' AND f.value NOT IN (SELECT peer_device_id FROM sync_cursor)",
            )?
            .query_map([FORMER_DEVICE_IDS_KEY], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in new {
            self.conn.execute(
                "INSERT OR IGNORE INTO sync_cursor (peer_device_id, last_pulled_seq) \
                 SELECT ?1, next_seq - 1 FROM sync_local_seq_counter WHERE id = 1",
                [id],
            )?;
        }
        Ok(())
    }

    /// Whose rows this computer sends, its own id first: the ids it had before, and during a Start fresh every author in
    /// the library. Each row goes up under the id that wrote it, so every computer knows it by one name.
    pub fn push_authors(&self, own: &str) -> rusqlite::Result<Vec<String>> {
        let mut authors = vec![own.to_string()];
        let others: Vec<String> = self
            .conn
            .prepare(
                "SELECT f.value FROM kv_meta k, json_each(CASE WHEN json_valid(k.value) THEN k.value ELSE '[]' END) f \
                 WHERE k.key = ?1 AND f.type = 'text' \
                 UNION SELECT device_id FROM items WHERE EXISTS (SELECT 1 FROM kv_meta WHERE key = ?2) \
                 UNION SELECT device_id FROM meeting WHERE EXISTS (SELECT 1 FROM kv_meta WHERE key = ?2)",
            )?
            .query_map([FORMER_DEVICE_IDS_KEY, crate::start_fresh::PUSH_ALL_AUTHORS_KEY], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        authors.extend(others.into_iter().filter(|a| a != own));
        Ok(authors)
    }

    /// The id and library `author` knows meeting `id` by, for a row sent under that author. A second copy of a meeting this
    /// library wrote (builds before the go-back fix) becomes a meeting of its own here: sent as the original it would
    /// overwrite it on every other computer. `(None, None)`: another computer's meeting pulled from a build that sent no id,
    /// so only its number names it.
    pub fn meeting_name_for_author(&self, author: &str, id: i64) -> rusqlite::Result<(Option<i64>, Option<String>)> {
        let mapped: Option<(i64, String)> = self
            .conn
            .query_row(
                "SELECT source_meeting_id, origin_epoch FROM sync_meeting_map WHERE local_meeting_id = ?1 AND peer_device_id = ?2",
                params![id, author],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        match mapped {
            Some((source, epoch)) if source != id => {
                if self.held_meeting_seq(author, Some(&epoch), source)?.is_none() {
                    return Ok((Some(source), (!epoch.is_empty()).then_some(epoch)));
                }
                self.record_sync_meeting_map_with_epoch(author, source, source, Some(&epoch))?;
                self.record_sync_meeting_map_with_epoch(author, id, id, Some(&epoch))?;
                Ok((Some(id), Some(epoch)))
            }
            Some((_, epoch)) if !epoch.is_empty() => Ok((Some(id), Some(epoch))),
            _ if self.is_former_device(author)? || self.own_device_id().as_deref() == Some(author) => {
                Ok((Some(id), Some(self.sync_entity_epoch()?)))
            }
            Some(_) => Ok((Some(id), None)),
            None => Ok((None, None)),
        }
    }

    /// The number another computer's meeting goes up under, when it is sent for its author (Start fresh). An edit made here
    /// gave it a number of this computer's; under the author's id that could be a row the author wrote, and would move
    /// every reader past the author's next rows. `None`: made here from a meeting of theirs (a split), so not theirs to send.
    pub fn author_meeting_seq(&self, author: &str, id: i64, local_seq: i64) -> rusqlite::Result<Option<i64>> {
        if self.is_former_device(author)? || self.own_device_id().as_deref() == Some(author) {
            return Ok(Some(local_seq));
        }
        // A meeting that came from the author, or with a restore, is paired with the author's id for it.
        let paired: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_meeting_map WHERE peer_device_id = ?1 AND local_meeting_id = ?2)",
            params![author, id],
            |r| r.get(0),
        )?;
        let (exact, latest, top): (bool, Option<i64>, Option<i64>) = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sync_row_map WHERE device_id = ?1 AND row_type = 'meeting' AND local_id = ?2 AND local_seq = ?3), \
             (SELECT MAX(local_seq) FROM sync_row_map WHERE device_id = ?1 AND row_type = 'meeting' AND local_id = ?2), \
             (SELECT MAX(local_seq) FROM sync_row_map WHERE device_id = ?1)",
            params![author, id, local_seq],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(match (exact, latest, top) {
            (true, ..) => Some(local_seq),
            (false, Some(seq), _) => Some(seq),
            (false, None, Some(top)) if local_seq > top && !paired => None,
            _ => Some(local_seq),
        })
    }

    /// Whether `author`'s row number `local_seq` is already an item here.
    pub fn holds_item(&self, author: &str, local_seq: i64) -> rusqlite::Result<bool> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM items WHERE device_id = ?1 AND local_seq = ?2)",
                params![author, local_seq],
                |r| r.get(0),
            )
    }

    /// Whether the author's library was this one, so its local ids are ids here.
    fn same_library(&self, origin_epoch: Option<&str>) -> rusqlite::Result<bool> {
        match origin_epoch {
            Some(epoch) if !epoch.is_empty() => Ok(self.sync_entity_epoch()? == epoch),
            _ => Ok(false),
        }
    }

    /// The sequence of the version held of `author`'s meeting `source_id`, when that meeting is here under its own id. A
    /// restored library also holds later meetings of the same author, pulled under whatever id was free: those are mapped
    /// to another source, and are not it.
    pub fn held_meeting_seq(&self, author: &str, origin_epoch: Option<&str>, source_id: i64) -> rusqlite::Result<Option<i64>> {
        if !self.same_library(origin_epoch)? {
            return Ok(None);
        }
        self.conn
            .query_row(
                "SELECT COALESCE(local_seq, 0) FROM meeting WHERE id = ?1 AND device_id = ?2 AND NOT EXISTS \
                 (SELECT 1 FROM sync_meeting_map WHERE local_meeting_id = ?1 AND NOT (peer_device_id = ?2 AND source_meeting_id = ?1))",
                params![source_id, author],
                |r| r.get(0),
            )
            .optional()
    }

    /// The one meeting here that (`author`, `source_id`) names: the one written here under that id, else the one paired with
    /// it. A second copy from before the go-back fix is paired with its original's name, which stays the original's.
    pub fn meeting_named(&self, author: &str, source_id: i64) -> rusqlite::Result<Option<i64>> {
        if (self.is_former_device(author)? || self.own_device_id().as_deref() == Some(author))
            && self.held_meeting_seq(author, Some(&self.sync_entity_epoch()?), source_id)?.is_some()
        {
            return Ok(Some(source_id));
        }
        self.resolve_sync_meeting_map(author, source_id)
    }

    /// Whether a pulled transcript line is already in the meeting `source_id` it names. By time and text, not by number:
    /// a line that waited in the outbox is sent under a fresh number, and the library keeps the first one (#740).
    pub fn holds_transcript_line(&self, author: &str, origin_epoch: Option<&str>, source_id: i64, start_cs: i64, text: &str) -> rusqlite::Result<bool> {
        if self.held_meeting_seq(author, origin_epoch, source_id)?.is_none() {
            return Ok(false);
        }
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM transcript_segment WHERE meeting_id = ?1 AND start_cs = ?2 AND text = ?3)",
            params![source_id, start_cs, text],
            |r| r.get(0),
        )
    }

    /// [`Store::holds_transcript_line`] for a line sent as an item, which carries its time of day.
    pub fn holds_transcript_item(&self, author: &str, origin_epoch: Option<&str>, source_id: i64, item: &crate::AppliedItem) -> rusqlite::Result<bool> {
        if self.held_meeting_seq(author, origin_epoch, source_id)?.is_none() {
            return Ok(false);
        }
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM items WHERE thread_id = ?1 AND kind = 'transcript' AND ts_unix_ms = ?2 AND body_text = ?3)",
            params![source_id, item.ts_unix_ms, item.body_text],
            |r| r.get(0),
        )
    }

    /// Whether `author`'s pulled routine run is one this library made. Runs are sent without an epoch: the same id and time
    /// name it when the author is a former id of this computer, and otherwise the text must match too.
    pub fn holds_own_run(&self, author: &str, run: &crate::AppliedRoutineRun) -> rusqlite::Result<bool> {
        let former = self.is_former_device(author)?;
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM routine_run WHERE id = ?1 AND origin_device_id IS NULL AND ran_at_unix_ms = ?2 \
             AND (?4 OR output_summary = ?3))",
            params![run.source_run_id, run.ran_at_unix_ms, run.output_summary, former],
            |r| r.get(0),
        )
    }

    /// Whether a pulled live alert is one this library made. A library restored from an earlier day shares the epoch and
    /// may have used the id for another alert since, so the time must match too.
    pub fn holds_own_alert(&self, origin_epoch: Option<&str>, source_id: i64, created_at_unix_ms: i64) -> rusqlite::Result<bool> {
        if !self.same_library(origin_epoch)? {
            return Ok(false);
        }
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM live_alert WHERE id = ?1 AND origin_device_id IS NULL AND created_at_unix_ms = ?2)",
            params![source_id, created_at_unix_ms],
            |r| r.get(0),
        )
    }
}
