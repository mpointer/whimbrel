//! Raw database access for backups (`core/backup`): the pieces that need this crate's private
//! connection handling. Nothing here knows the backup format.
//!
//! * [`open_raw`] opens a library file on its own connection with no schema step and no registration,
//!   so a snapshot reader never writes to the live file and never runs migrations on it.
//! * [`vacuum_into`] makes a consistent copy in one read transaction. In WAL mode a reader does not
//!   block the app's writer, so the app keeps working while the copy is made. On a keyed (SQLCipher)
//!   file the copy is encrypted under the same key, so no plaintext copy of the library is ever on disk.
//! * [`create_empty_library`] makes a new library file with the current schema, which a restore then
//!   fills.

use std::path::Path;

use rusqlite::Connection;

use crate::{DbKey, KeyedOpenError, KeyedOpenOptions, Store};

/// Opens `path` (plain, or keyed when `key` is given) without running `Store::init`. The connection is
/// meant for reading a copy, or for loading rows into a file `create_empty_library` just made.
pub fn open_raw(path: &Path, key: Option<&DbKey>) -> Result<Connection, KeyedOpenError> {
    open_raw_with(path, key, &[])
}

/// [`open_raw`] with extra pragmas run right after the key (before the first read).
pub fn open_raw_with(path: &Path, key: Option<&DbKey>, extra: &[String]) -> Result<Connection, KeyedOpenError> {
    crate::ensure_vec_extension_registered();
    let conn = Connection::open(path).map_err(KeyedOpenError::Other)?;
    conn.busy_timeout(crate::OPEN_BUSY_TIMEOUT).map_err(KeyedOpenError::Other)?;
    match key {
        None => {
            // A plain build opens a keyed file without error but cannot read it; fail now.
            conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| r.get::<_, i64>(0))
                .map_err(|e| KeyedOpenError::KeyRejected(e.to_string()))?;
        }
        Some(key) => apply_key(&conn, key, extra)?,
    }
    Ok(conn)
}

#[cfg(feature = "sqlcipher")]
fn apply_key(conn: &Connection, key: &DbKey, extra: &[String]) -> Result<(), KeyedOpenError> {
    crate::keyed::apply_key_with(conn, key, &KeyedOpenOptions::default(), extra)
}

#[cfg(not(feature = "sqlcipher"))]
fn apply_key(_conn: &Connection, _key: &DbKey, _extra: &[String]) -> Result<(), KeyedOpenError> {
    Err(KeyedOpenError::BuiltWithoutSqlcipher)
}

/// `VACUUM INTO out`: a consistent, compacted copy of everything `conn` can see, taken in one read
/// transaction. `out` must not exist.
pub fn vacuum_into(conn: &Connection, out: &Path) -> rusqlite::Result<()> {
    let out = out
        .to_str()
        .ok_or_else(|| rusqlite::Error::InvalidParameterName("non-UTF-8 backup path".into()))?;
    conn.execute("VACUUM INTO ?1", [out]).map(|_| ())
}

/// A consistent copy of the library `live` is connected to, at `out` (which must not exist), in the
/// same encryption as the source: plain `VACUUM INTO` for a plain library; for a keyed one,
/// `sqlcipher_export` into an attached file under the same key and cipher settings (a keyed
/// `VACUUM INTO` does not write a file this build can reopen). Either way one read transaction, so the
/// app keeps writing, and no plaintext copy of an encrypted library is ever on disk.
pub fn copy_library(live: &Connection, key: Option<&DbKey>, out: &Path) -> Result<(), KeyedOpenError> {
    let Some(key) = key else {
        return vacuum_into(live, out).map_err(KeyedOpenError::Other);
    };
    let out_str = out
        .to_str()
        .ok_or_else(|| KeyedOpenError::Other(rusqlite::Error::InvalidParameterName("non-UTF-8 backup path".into())))?;
    export_keyed(live, key, out_str)
}

#[cfg(feature = "sqlcipher")]
fn export_keyed(live: &Connection, key: &DbKey, out: &str) -> Result<(), KeyedOpenError> {
    use crate::{KEYED_HMAC_ALGORITHM, KEYED_PAGE_SIZE};
    let other = KeyedOpenError::Other;
    live.execute("ATTACH DATABASE ?1 AS snap KEY ?2", rusqlite::params![out, key.raw_key_literal().as_str()])
        .map_err(|_| KeyedOpenError::Other(rusqlite::Error::InvalidParameterName("cannot attach the copy".into())))?;
    let r = (|| -> rusqlite::Result<()> {
        live.execute_batch(&format!(
            "PRAGMA snap.cipher_page_size = {KEYED_PAGE_SIZE}; PRAGMA snap.cipher_hmac_algorithm = {KEYED_HMAC_ALGORITHM};"
        ))?;
        let uv: i64 = live.query_row("PRAGMA main.user_version", [], |r| r.get(0))?;
        live.query_row("SELECT sqlcipher_export('snap')", [], |_| Ok(()))?;
        live.execute_batch(&format!("PRAGMA snap.user_version = {uv};"))?;
        Ok(())
    })();
    let d = live.execute_batch("DETACH DATABASE snap;");
    r.map_err(other)?;
    d.map_err(KeyedOpenError::Other)
}

#[cfg(not(feature = "sqlcipher"))]
fn export_keyed(_live: &Connection, _key: &DbKey, _out: &str) -> Result<(), KeyedOpenError> {
    Err(KeyedOpenError::BuiltWithoutSqlcipher)
}

/// Creates a new library file at `path` with this build's schema and no rows beyond what a fresh
/// install seeds, and closes it. The path must not exist. With `key` the file is SQLCipher-encrypted.
pub fn create_empty_library(
    path: &Path,
    models_dir: &Path,
    key: Option<&DbKey>,
) -> Result<(), KeyedOpenError> {
    if path.exists() {
        return Err(KeyedOpenError::Other(rusqlite::Error::InvalidParameterName(
            "the new library path already exists".into(),
        )));
    }
    match key {
        None => drop(Store::open(path, models_dir).map_err(KeyedOpenError::Other)?),
        Some(key) => drop(Store::open_keyed(path, models_dir, key, &KeyedOpenOptions::default())?),
    }
    Ok(())
}

impl Store {
    /// How far the embedding sweep has got after a restore: `(rows with a vector, rows that need one)`.
    /// The sweep (`reindex_batch`) embeds every `items` row that has no vector, so the second number is
    /// the row count and the first is what is done.
    pub fn embedding_rebuild_progress(&self) -> rusqlite::Result<(i64, i64)> {
        let total: i64 = self.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))?;
        let vectors: i64 = self.conn.query_row("SELECT COUNT(*) FROM items_vec", [], |r| r.get(0))?;
        let (mut done, mut all) = (vectors.min(total), total);
        // Topic vectors count in the same line while a restore still owes them.
        let after: Option<String> = {
            use rusqlite::OptionalExtension;
            self.conn
                .query_row("SELECT value FROM kv_meta WHERE key = 'topic_vec_rebuild_after'", [], |r| r.get(0))
                .optional()?
        };
        if let Some(after) = after {
            let (sources, left): (i64, i64) = self.conn.query_row(
                "SELECT COUNT(*), COALESCE(SUM(s.id > ?1 AND NOT EXISTS                    (SELECT 1 FROM topic_source_vec v WHERE v.rowid = s.id)), 0)                  FROM topic_source s JOIN topic_source_text t ON t.source_id = s.id",
                [after.parse::<i64>().unwrap_or(0)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            all += sources;
            done += sources - left;
        }
        Ok((done, all))
    }

    /// After a restore, the computer whose snapshot this library came from (the former self) and the
    /// flush the restore still owes the relay: its unpushed rows must go up under ITS device id before
    /// this library pushes anything as itself. `None` once done (or for a library that was never restored).
    pub fn restore_flush_owed(&self) -> rusqlite::Result<Option<String>> {
        use rusqlite::OptionalExtension;
        let owed: Option<String> = self
            .conn
            .query_row("SELECT value FROM kv_meta WHERE key = 'restore_flush_owed'", [], |r| r.get(0))
            .optional()?;
        if owed.as_deref() != Some("1") {
            return Ok(None);
        }
        self.conn
            .query_row("SELECT value FROM kv_meta WHERE key = 'restore_former_device_id'", [], |r| r.get(0))
            .optional()
    }

    /// Marks the restore's flush as done.
    pub fn clear_restore_flush_owed(&self) -> rusqlite::Result<()> {
        self.conn.execute("DELETE FROM kv_meta WHERE key IN ('restore_flush_owed', 'restore_flush_top')", [])?;
        Ok(())
    }

    /// The highest number the relay held for the former self before this library's flush sent anything: `top` the first
    /// time, and the same number again when a flush that was cut off is run again.
    pub fn restore_flush_top(&self, top: i64) -> rusqlite::Result<i64> {
        self.conn.execute(
            "INSERT OR IGNORE INTO kv_meta (key, value) VALUES ('restore_flush_top', ?1)",
            [top.to_string()],
        )?;
        self.conn
            .query_row("SELECT CAST(value AS INTEGER) FROM kv_meta WHERE key = 'restore_flush_top'", [], |r| r.get(0))
    }

    /// The highest number the former self had handed out when the snapshot was taken (a restore sets the
    /// pull cursor for it here). `None` for a library that was never restored.
    pub fn restore_former_cursor(&self) -> rusqlite::Result<Option<i64>> {
        use rusqlite::OptionalExtension;
        let v: Option<String> = self
            .conn
            .query_row("SELECT value FROM kv_meta WHERE key = 'restore_former_pull_cursor'", [], |r| r.get(0))
            .optional()?;
        Ok(v.and_then(|s| s.parse().ok()))
    }

    /// The computer this library was restored from, if it ever was: the id the backup's meetings were recorded under. Kept
    /// after the restore. Its meetings' titles and summaries can be edited here (`meeting_edit`), whatever was chosen.
    pub fn restored_from_device_id(&self) -> rusqlite::Result<Option<String>> {
        Ok(self.get_meta("restore_former_device_id")?.filter(|id| !id.is_empty()))
    }

    /// When this library was restored from a backup; `None` for one that never was. A restore without a readable time
    /// counts as one far in the future, so everything on the computer is from before it.
    pub fn restored_at(&self) -> rusqlite::Result<Option<std::time::SystemTime>> {
        if self.restored_from_device_id()?.is_none() {
            return Ok(None);
        }
        let ms = self.get_meta("restore_outbox_cutoff_ms")?.and_then(|v| v.parse::<u64>().ok());
        // Year 2200: later than any file, and a time every platform can hold.
        Ok(Some(std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms.unwrap_or(7_258_118_400_000))))
    }

    /// The restored library was kept on the computer it was restored over: edits to the meetings it recorded under its old
    /// id go up under that id from now on. Safe only there, because the old secret is dropped at Keep and nothing else
    /// can write under the id again. A new computer must not call this: the old computer can rejoin with the same id, and
    /// the relay ignores a number it already holds. Not after a Start fresh either: the new sync copy does not know how
    /// far the old id's numbers went. Safe to call again. `true` when the id was added now.
    pub fn list_kept_former_device(&self) -> rusqlite::Result<bool> {
        if self.get_meta(crate::start_fresh::STARTED_FRESH_KEY)?.is_some() || self.start_fresh_repush_running()? {
            return Ok(false);
        }
        let Some(former) = self.get_meta("restore_former_device_id")?.filter(|id| !id.is_empty()) else {
            return Ok(false);
        };
        if self.own_device_id().as_deref() == Some(former.as_str()) || self.is_former_device(&former)? {
            return Ok(false);
        }
        let mut ids: Vec<String> = match self.get_meta(crate::held_rows::FORMER_DEVICE_IDS_KEY)? {
            None => Vec::new(),
            // A list that cannot be read is an error, never replaced: it holds ids that matter.
            Some(raw) => serde_json::from_str(&raw).map_err(crate::json_to_sql_error)?,
        };
        ids.push(former.clone());
        let list = serde_json::to_string(&ids).map_err(crate::json_to_sql_error)?;
        let tx = self.conn.unchecked_transaction()?;
        // Kept by a build that did not list the id: the edits made since then are below the push cursor, where the scan
        // never looks again. With the flush still owed, the flush numbers them, once it knows how far the old id went.
        if self.restore_flush_owed()?.is_none() {
            self.renumber_former_edits_tx(&tx, &former)?;
        }
        tx.execute(
            "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [crate::held_rows::FORMER_DEVICE_IDS_KEY, list.as_str()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    /// Gives the former self's meetings that were edited here since the restore fresh numbers. The numbers they got while
    /// syncing was paused can be ones the old computer used after the backup, and the relay ignores a repeated number.
    /// Call once the counter is above everything the relay holds for the former self.
    pub fn renumber_former_edits(&self, former: &str) -> rusqlite::Result<usize> {
        let tx = self.conn.unchecked_transaction()?;
        let n = self.renumber_former_edits_tx(&tx, former)?;
        tx.commit()?;
        Ok(n)
    }

    fn renumber_former_edits_tx(&self, tx: &rusqlite::Transaction<'_>, former: &str) -> rusqlite::Result<usize> {
        let Some(cursor) = self.restore_former_cursor()? else {
            return Ok(0);
        };
        // A version pulled from the relay is in the row map; only one written here is not.
        let edited: Vec<i64> = tx
            .prepare(
                "SELECT id FROM meeting WHERE device_id = ?1 AND local_seq > ?2 AND NOT EXISTS \
                 (SELECT 1 FROM sync_row_map r WHERE r.device_id = ?1 AND r.row_type = 'meeting' AND r.local_seq = meeting.local_seq) \
                 ORDER BY local_seq",
            )?
            .query_map(rusqlite::params![former, cursor], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        for id in &edited {
            let seq = Self::next_local_seq_tx(tx)?;
            tx.execute("UPDATE meeting SET local_seq = ?1 WHERE id = ?2", [seq, *id])?;
        }
        Ok(edited.len())
    }

    /// The operations that were waiting in the outbox when the library was restored. Ones queued after the restore (edits
    /// made while syncing was paused) are this library's own and are not among them.
    pub fn outbox_waiting_at_restore(&self) -> rusqlite::Result<Vec<crate::ClaimedOutboxOperation>> {
        self.conn
            .prepare(
                "SELECT operation_id, device_id, local_seq, row_type, aggregate_type, aggregate_id, operation_kind, \
                 payload_json, connector, attempts FROM sync_outbox \
                 WHERE state IN ('pending', 'leased', 'blocked') AND updated_at_unix_ms < COALESCE(\
                 (SELECT CAST(value AS INTEGER) FROM kv_meta WHERE key = 'restore_outbox_cutoff_ms'), 9223372036854775807)",
            )?
            .query_map([], |r| {
                Ok(crate::ClaimedOutboxOperation {
                    operation_id: r.get(0)?,
                    device_id: r.get(1)?,
                    local_seq: r.get(2)?,
                    row_type: r.get(3)?,
                    aggregate_type: r.get(4)?,
                    aggregate_id: r.get(5)?,
                    operation_kind: match r.get::<_, String>(6)?.as_str() {
                        "tombstone" => crate::OutboxOperationKind::Tombstone,
                        _ => crate::OutboxOperationKind::Upsert,
                    },
                    payload_json: r.get(7)?,
                    connector: r.get(8)?,
                    attempts: r.get(9)?,
                })
            })?
            .collect()
    }

    /// Marks these waiting operations as delivered with the receipt `dropped:restore_superseded`: the former self sent the
    /// same thing, or a newer version of it, after the snapshot. Sending the older copy again under a newer number would
    /// put the old version over the new one on every peer.
    pub fn supersede_outbox_operations(&self, operation_ids: &[&str], now_unix_ms: i64) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        for id in operation_ids {
            tx.execute(
                "UPDATE sync_outbox SET state = 'delivered', delivered_at_unix_ms = ?1, updated_at_unix_ms = ?1, \
                 remote_receipt = 'dropped:restore_superseded', lease_owner = NULL, lease_expires_at_unix_ms = NULL \
                 WHERE operation_id = ?2 AND state IN ('pending', 'leased', 'blocked')",
                rusqlite::params![now_unix_ms, id],
            )?;
        }
        tx.commit()
    }
}

#[cfg(test)]
mod topic_vec_rebuild_tests {
    use crate::embedding::{Embedder, EmbeddingError, EMBEDDING_OUTPUT_DIM};
    use crate::Store;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
    use std::sync::Arc;

    #[derive(Default)]
    struct Counting(AtomicUsize);
    impl Embedder for Counting {
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
        fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
            if !text.is_empty() {
                self.0.fetch_add(1, SeqCst);
            }
            Ok(vec![0.25; EMBEDDING_OUTPUT_DIM])
        }
    }

    /// A library as a restore leaves it: items and topic sources, no vectors of either kind.
    fn restored(owed: bool) -> (tempfile::TempDir, Store, Arc<Counting>, i64) {
        let dir = tempfile::tempdir().unwrap();
        let model = Arc::new(Counting::default());
        let s = crate::test_store::open_with_embedder(&dir.path().join("t.db"), model.clone());
        crate::cards::tests::capture(&s, 1, 1_000, "com.notes", "Bake sale", "Cookies are a dollar each at the sale");
        let item: i64 = s.conn.query_row("SELECT MIN(id) FROM items", [], |r| r.get(0)).unwrap();
        s.conn
            .execute_batch(&format!(
                "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, indexed_at_unix_ms) VALUES ('email', {item}, 1, 1), ('meeting', 99, 2, 2), ('episode', 7, 3, 3);
                 INSERT INTO topic_source_text (source_id, text) SELECT id, 'text of ' || kind FROM topic_source;
                 DELETE FROM topic_source_vec; DELETE FROM items_vec;
                 INSERT OR REPLACE INTO kv_meta (key, value) VALUES ('embedding_reindex_cursor', 'items:0');"
            ))
            .unwrap();
        if owed {
            s.conn.execute("INSERT INTO kv_meta (key, value) VALUES ('topic_vec_rebuild_after', '0')", []).unwrap();
        }
        model.0.store(0, SeqCst);
        (dir, s, model, item)
    }

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn the_sweep_rebuilds_topic_vectors_after_the_items_in_one_progress_line() {
        let (_dir, s, model, item) = restored(true);
        let items = count(&s, "SELECT COUNT(*) FROM items");
        assert_eq!(s.embedding_rebuild_progress().unwrap(), (0, items + 3));
        while s.reindex_batch(1).unwrap() > 0 {
            let (done, all) = s.embedding_rebuild_progress().unwrap();
            assert!(done <= all);
        }
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source_vec"), 3);
        assert_eq!(model.0.load(SeqCst) as i64, items + 2, "the email copies its item's vector, the other two are embedded");
        let same = format!(
            "SELECT (SELECT v.embedding FROM topic_source_vec v JOIN topic_source t ON t.id = v.rowid WHERE t.kind = 'email')                   = (SELECT embedding FROM items_vec WHERE rowid = {item})"
        );
        assert_eq!(count(&s, &same), 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM kv_meta WHERE key = 'topic_vec_rebuild_after'"), 0, "done once");
        assert_eq!(s.embedding_rebuild_progress().unwrap(), (items, items));
    }

    #[test]
    fn a_library_that_was_not_restored_is_left_alone() {
        let (_dir, s, _, _) = restored(false);
        while s.reindex_batch(10).unwrap() > 0 {}
        assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source_vec"), 0);
    }
}
