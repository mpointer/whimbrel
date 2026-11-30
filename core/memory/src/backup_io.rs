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
        Ok((vectors.min(total), total))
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
        self.conn.execute("DELETE FROM kv_meta WHERE key = 'restore_flush_owed'", [])?;
        Ok(())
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

    /// Marks every operation still waiting in the outbox as delivered with the receipt
    /// `dropped:restore_superseded`. For a restore whose former self kept sending after the snapshot: what
    /// it held pending was sent by it (or superseded by newer versions), and sending the older copy again
    /// under a newer number would put the old version over the new one on every peer.
    pub fn supersede_pending_outbox(&self, now_unix_ms: i64) -> rusqlite::Result<usize> {
        self.conn.execute(
            "UPDATE sync_outbox SET state = 'delivered', delivered_at_unix_ms = ?1, updated_at_unix_ms = ?1, \
             remote_receipt = 'dropped:restore_superseded', lease_owner = NULL, lease_expires_at_unix_ms = NULL \
             WHERE state IN ('pending', 'leased', 'blocked')",
            [now_unix_ms],
        )
    }
}
