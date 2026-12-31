//! The restore de-duplication rule (spec section 17.7), local half: everything that only touches the
//! restored file. The half that talks to the relay (flushing the former self's unpushed tail) lives in
//! `sync-engine` (`restore_flush`).
//!
//! A restore keeps every primary key and every peer-keyed sync table as the snapshot had it, and treats
//! the computer that made the snapshot (the "former self", O) as a peer. The restored library syncs as a
//! new device N and never relabels or re-stamps O's rows:
//!
//! 1. O's rows above the snapshot's push cursor are recorded as already applied, so a later pull of them
//!    from the relay is skipped.
//! 2. O's meetings are recorded in `sync_meeting_map`, so a later re-stamped copy updates them in place.
//! 3. The pull cursor for O is set to the snapshot's push cursor.
//! 4. A marker says O's unpushed tail is still owed to the relay under O's own keys. It must be flushed
//!    before this library pushes anything as N (`sync-engine::restore_flush`).

use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{BackupError, Result};
use crate::manifest::Manifest;
use crate::tables::quote_ident;

pub const KV_FORMER_DEVICE: &str = "restore_former_device_id";
pub const KV_FORMER_PUSH_CURSOR: &str = "restore_former_push_cursor";
pub const KV_FORMER_PULL_CURSOR: &str = "restore_former_pull_cursor";
pub const KV_FLUSH_OWED: &str = "restore_flush_owed";
/// Set by the flush itself (`Store::restore_flush_top`).
pub const KV_FLUSH_TOP: &str = "restore_flush_top";
pub const KV_REINDEX_CURSOR: &str = "embedding_reindex_cursor";
/// Set by a restore; the sweep rebuilds `topic_source_vec` above this source id, then removes the key.
pub const KV_TOPIC_VEC_REBUILD: &str = "topic_vec_rebuild_after";
/// When the restore ran (unix ms). Outbox operations last touched at or before it were queued by the computer the
/// snapshot came from; ones after it are this library's own edits (made while syncing is paused) and must be sent.
pub const KV_OUTBOX_CUTOFF: &str = "restore_outbox_cutoff_ms";

/// Columns that name files which are not part of a backup (audio, snapshots): cleared on restore where the
/// file is not on this computer. `(table, column, value to write)`.
pub const PATH_COLUMNS: &[(&str, &str, Option<&str>)] = &[
    ("meeting", "audio_path", None),
    ("meeting_part", "audio_path", None),
    ("meeting_part", "transcript_path", None),
    ("meeting_snapshot", "file_path", Some("")),
];

fn table_exists(conn: &Connection, t: &str) -> Result<bool> {
    Ok(conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
            [t],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

fn column_exists(conn: &Connection, t: &str, c: &str) -> Result<bool> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(t)))?;
    let found = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?
        .iter()
        .any(|n| n == c);
    Ok(found)
}

/// `path` if its file is here. A recording's path names one of two tracks (`system-audio-` and `mic-audio-`), so either
/// track counts, and one compressed since the backup is found under its new extension.
fn path_on_this_computer(path: &str) -> Option<String> {
    let p = std::path::Path::new(path);
    if p.is_file() {
        return Some(path.to_string());
    }
    let stem = p.file_stem()?.to_str()?;
    let stamp = stem.strip_prefix("system-audio-").or_else(|| stem.strip_prefix("mic-audio-"))?;
    let own = p.extension().and_then(|e| e.to_str()).unwrap_or("caf");
    [own, "m4a", "wav", "caf"]
        .into_iter()
        .find(|ext| ["system-audio-", "mic-audio-"].iter().any(|t| p.with_file_name(format!("{t}{stamp}.{ext}")).is_file()))
        .and_then(|ext| p.with_extension(ext).to_str().map(str::to_string))
}

fn kv_set(conn: &Connection, key: &str, value: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Runs every local post-restore step on a freshly loaded library. Idempotent.
pub fn prepare_restored_library(
    conn: &Connection,
    manifest: &Manifest,
    new_device_id: &str,
) -> Result<()> {
    let o = manifest.old_device_id.as_str();
    if new_device_id == o || new_device_id.is_empty() {
        return Err(BackupError::Invalid(
            "a restored library must sync under a new device id".into(),
        ));
    }
    let tx = conn.unchecked_transaction()?;

    // (1) former-self rows above the cursor are already applied.
    for (table, row_type) in [("items", "items"), ("capture_item", "capture_item")] {
        if table_exists(conn, table)? && column_exists(conn, table, "local_seq")? {
            conn.execute(
                &format!(
                    "INSERT OR IGNORE INTO sync_row_map (device_id, local_seq, row_type, local_id) \
                     SELECT device_id, local_seq, '{row_type}', id FROM {} \
                     WHERE device_id = ?1 AND local_seq IS NOT NULL AND local_seq > ?2",
                    quote_ident(table)
                ),
                params![o, manifest.push_cursor],
            )?;
        }
    }
    // A capture this device pushed in the old `capture_item` format is, here, an `items` row (and, once the
    // legacy table is gone, only that), so the old-format identity is mapped from the `items` captures too.
    if table_exists(conn, "items")? && column_exists(conn, "items", "local_seq")? {
        conn.execute(
            "INSERT OR IGNORE INTO sync_row_map (device_id, local_seq, row_type, local_id) \
             SELECT device_id, local_seq, 'capture_item', id FROM items \
             WHERE kind = 'capture' AND device_id = ?1 AND local_seq IS NOT NULL AND local_seq > ?2",
            params![o, manifest.push_cursor],
        )?;
    }
    // (2) former-self meetings.
    if table_exists(conn, "meeting")? && table_exists(conn, "sync_meeting_map")? {
        let epoch: String = conn
            .query_row(
                "SELECT value FROM kv_meta WHERE key = 'sync_entity_epoch'",
                [],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or_default();
        if column_exists(conn, "sync_meeting_map", "origin_epoch")? {
            conn.execute(
                "INSERT OR IGNORE INTO sync_meeting_map (peer_device_id, source_meeting_id, local_meeting_id, origin_epoch) \
                 SELECT device_id, id, id, ?2 FROM meeting WHERE device_id = ?1",
                params![o, epoch],
            )?;
        } else {
            conn.execute(
                "INSERT OR IGNORE INTO sync_meeting_map (peer_device_id, source_meeting_id, local_meeting_id) \
                 SELECT device_id, id, id FROM meeting WHERE device_id = ?1",
                params![o],
            )?;
        }
    }
    // (3) the pull cursor for the former self is where its pushes stood in the snapshot; never lowered.
    // Rows that only the outbox sends are numbered afresh on every send, so some of what the former self
    // sent before the snapshot sits above this cursor and is pulled again. That is safe: each such type
    // is applied by its own identity (origin and source id, a key, a version), and the per-row-type tests in
    // sync-engine/src/restore_tests.rs prove it. Skipping them instead would lose what the library does not
    // hold itself (a skin lives in a file, not the database). What the library holds for the former self is
    // the number below.
    let counter: i64 = conn
        .query_row("SELECT next_seq FROM sync_local_seq_counter WHERE id = 1", [], |r| r.get(0))
        .optional()?
        .unwrap_or(1);
    let former_cursor = manifest.push_cursor.max(counter - 1);
    conn.execute(
        "INSERT INTO sync_cursor (peer_device_id, last_pulled_seq) VALUES (?1, ?2) \
         ON CONFLICT(peer_device_id) DO UPDATE SET last_pulled_seq = MAX(last_pulled_seq, excluded.last_pulled_seq)",
        params![o, manifest.push_cursor],
    )?;
    // Ids the snapshot's computer had even earlier (a restore undone before the snapshot) and never pulled: their rows
    // stand where that library's numbering stood. Set here, before this library numbers rows of its own.
    if table_exists(conn, "kv_meta")? {
        conn.execute(
            "INSERT OR IGNORE INTO sync_cursor (peer_device_id, last_pulled_seq) \
             SELECT f.value, ?1 FROM kv_meta k, json_each(CASE WHEN json_valid(k.value) THEN k.value ELSE '[]' END) f \
             WHERE k.key = 'backup:former_device_ids' AND f.type = 'text'",
            params![counter - 1],
        )?;
    }
    // (4) the flush marker.
    kv_set(conn, KV_FORMER_DEVICE, o)?;
    kv_set(
        conn,
        KV_FORMER_PUSH_CURSOR,
        &manifest.push_cursor.to_string(),
    )?;
    kv_set(conn, KV_FORMER_PULL_CURSOR, &former_cursor.to_string())?;
    kv_set(conn, KV_FLUSH_OWED, "1")?;
    // A snapshot taken while an earlier restore's flush was still owed carries that flush's number.
    conn.execute("DELETE FROM kv_meta WHERE key = ?1", [KV_FLUSH_TOP])?;

    // Audio and snapshot files are not backed up. Going back on a computer in use finds them where they were,
    // so a path is cleared only when its file is gone: a recording no path names looks abandoned (#1557).
    for (table, column, value) in PATH_COLUMNS {
        if table_exists(conn, table)? && column_exists(conn, table, column)? {
            let (t, c) = (quote_ident(table), quote_ident(column));
            let named: Vec<(i64, String)> = conn
                .prepare(&format!("SELECT rowid, {c} FROM {t} WHERE {c} IS NOT NULL AND {c} <> ''"))?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut update = conn.prepare(&format!("UPDATE {t} SET {c} = ?1 WHERE rowid = ?2"))?;
            for (rowid, path) in named {
                let here = path_on_this_computer(&path);
                if here.as_deref() != Some(path.as_str()) {
                    update.execute(params![here.as_deref().or(*value), rowid])?;
                }
            }
        }
    }
    // An outbox row that was leased when the snapshot was taken was never confirmed delivered.
    if table_exists(conn, "sync_outbox")? {
        conn.execute(
            "UPDATE sync_outbox SET state = 'pending', lease_owner = NULL, lease_expires_at_unix_ms = NULL \
             WHERE state = 'leased'",
            [],
        )?;
    }
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    kv_set(conn, KV_OUTBOX_CUTOFF, &now_ms.to_string())?;
    // The vector index is not in a snapshot. The sweep embeds every `items` row without a vector and only
    // scans above its cursor, so the cursor goes back to the start.
    kv_set(conn, KV_REINDEX_CURSOR, "items:0")?;
    kv_set(conn, KV_TOPIC_VEC_REBUILD, "0")?;
    tx.commit()?;
    Ok(())
}
