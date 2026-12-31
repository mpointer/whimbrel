//! Restoring a snapshot into a NEW library file. The current library is never touched here: a restore
//! builds beside it and the shell swaps files after this returns (spec section 9).
//!
//! Rows are loaded by column name into the schema this build creates, so a snapshot from an older build
//! (fewer columns) restores into the current shape, and a column or table this build no longer has is
//! skipped. Nothing in the snapshot is ever executed as SQL: names are checked against the new
//! library's own schema, values are bound as parameters.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use memory::DbKey;
use rusqlite::Connection;

use crate::crypto::{open_chunk, open_manifest};
use crate::error::{BackupError, Result};
use crate::keys::BackupKeys;
use crate::manifest::{Manifest, TableManifest};
use crate::rowcodec::Reader;
use crate::snapshot::{remove_with_sidecars, Hooks, CHUNK_MAGIC};
use crate::store::ChunkSource;
use crate::tables::quote_ident;

pub struct RestoreRequest<'a> {
    /// The new library file. It must not exist.
    pub dest_library: &'a Path,
    /// `Some`: the new library is SQLCipher-encrypted under a key the caller just generated.
    pub dest_key: Option<&'a DbKey>,
    pub models_dir: &'a Path,
    /// The device id the restored library will sync as. It must differ from the snapshot's.
    pub new_device_id: &'a str,
    pub app_version: &'a str,
    pub account_id: &'a str,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub tables_loaded: usize,
    pub tables_skipped: Vec<String>,
    pub rows: u64,
    pub chunks_read: usize,
}

/// `a.b.c` as numbers; `None` when it is not that shape.
fn parse_version(v: &str) -> Option<Vec<u64>> {
    let parts: Option<Vec<u64>> = v
        .split(|c: char| c == '.' || c == '-' || c == '+')
        .take(3)
        .map(|p| p.parse().ok())
        .collect();
    parts.filter(|p| !p.is_empty())
}

/// Opens an encrypted manifest and refuses one this build cannot read.
pub fn open_snapshot(
    keys: &BackupKeys,
    account_id: &str,
    sealed_manifest: &[u8],
    app_version: &str,
) -> Result<Manifest> {
    let manifest = Manifest::from_json(&open_manifest(keys, account_id, sealed_manifest)?)?;
    if let (Some(theirs), Some(ours)) = (
        parse_version(&manifest.app_version),
        parse_version(app_version),
    ) {
        if theirs > ours {
            return Err(BackupError::NewerThanThisApp {
                what: "app version",
                theirs: manifest.app_version.clone(),
                ours: app_version.to_string(),
            });
        }
    }
    Ok(manifest)
}

/// Removes the half-built library on any error.
struct DestGuard {
    path: PathBuf,
    armed: bool,
}
impl Drop for DestGuard {
    fn drop(&mut self) {
        if self.armed {
            remove_with_sidecars(&self.path);
        }
    }
}

fn dest_columns(conn: &Connection, table: &str) -> Result<Vec<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", quote_ident(table)))?;
    let cols = stmt
        .query_map([], |r| r.get::<_, String>(1))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(cols)
}

fn read_chunk<'a>(
    plain: &'a [u8],
    table: &TableManifest,
    expected_rows: u32,
) -> Result<Reader<'a>> {
    if plain.len() < 4 || &plain[..4] != CHUNK_MAGIC {
        return Err(BackupError::Format("chunk header".into()));
    }
    let mut r = Reader::new(&plain[4..]);
    let n = r.varint()?;
    let name = r.bytes(n)?;
    if name != table.name.as_bytes() {
        return Err(BackupError::Tampered("chunk belongs to another table"));
    }
    if r.varint()? != u64::from(expected_rows) {
        return Err(BackupError::Tampered("chunk row count"));
    }
    Ok(r)
}

fn load_table(
    conn: &Connection,
    table: &TableManifest,
    dest_cols: &[String],
    keys: &BackupKeys,
    account_id: &str,
    source: &mut dyn ChunkSource,
    hooks: &Hooks<'_>,
    chunks_read: &mut usize,
) -> Result<u64> {
    // For each destination column that the snapshot also has: its index in the snapshot's row.
    let shared: Vec<(usize, &String)> = table
        .columns
        .iter()
        .enumerate()
        .filter(|(_, c)| dest_cols.iter().any(|d| d == *c))
        .collect();
    let ncols = table.columns.len();
    conn.execute(&format!("DELETE FROM {}", quote_ident(&table.name)), [])?;
    let mut loaded = 0u64;
    if shared.is_empty() {
        if table.rows > 0 {
            return Err(BackupError::Incompatible(format!(
                "table {} has no column in common",
                table.name
            )));
        }
        return Ok(0);
    }
    let insert = format!(
        "INSERT INTO {} ({}) VALUES ({})",
        quote_ident(&table.name),
        shared
            .iter()
            .map(|(_, c)| quote_ident(c))
            .collect::<Vec<_>>()
            .join(", "),
        (1..=shared.len())
            .map(|i| format!("?{i}"))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let mut stmt = conn.prepare(&insert)?;
    for cref in &table.chunks {
        hooks.check_cancel()?;
        let sealed = source.get_chunk(&cref.id)?;
        let plain = open_chunk(keys, account_id, &cref.id, &sealed)?;
        *chunks_read += 1;
        let mut r = read_chunk(&plain, table, cref.rows)?;
        for _ in 0..cref.rows {
            let mut values = Vec::with_capacity(ncols);
            for _ in 0..ncols {
                values.push(r.value()?);
            }
            let params: Vec<&dyn rusqlite::ToSql> = shared
                .iter()
                .map(|(i, _)| &values[*i] as &dyn rusqlite::ToSql)
                .collect();
            stmt.execute(params.as_slice()).map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, m)
                    if f.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    BackupError::Incompatible(format!("{}: {}", table.name, m.unwrap_or_default()))
                }
                other => BackupError::Db(other),
            })?;
            loaded += 1;
        }
        if !r.at_end() {
            return Err(BackupError::Tampered("chunk has extra bytes"));
        }
    }
    if loaded != table.rows {
        return Err(BackupError::Tampered("row count"));
    }
    Ok(loaded)
}

impl Hooks<'_> {
    pub(crate) fn check_cancel(&self) -> Result<()> {
        if self
            .cancel
            .is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
        {
            return Err(BackupError::Cancelled);
        }
        Ok(())
    }
}

/// Builds a new library from `manifest` and its chunks. On any error the new file is removed and
/// nothing else has changed.
pub fn restore_snapshot(
    req: &RestoreRequest<'_>,
    keys: &BackupKeys,
    manifest: &Manifest,
    source: &mut dyn ChunkSource,
    hooks: &mut Hooks<'_>,
) -> Result<RestoreOutcome> {
    manifest.validate()?;
    if req.new_device_id.is_empty() || req.new_device_id == manifest.old_device_id {
        return Err(BackupError::Invalid(
            "a restored library must sync under a new device id".into(),
        ));
    }
    memory::backup_io::create_empty_library(req.dest_library, req.models_dir, req.dest_key)?;
    let mut guard = DestGuard {
        path: req.dest_library.to_path_buf(),
        armed: true,
    };
    let conn = memory::backup_io::open_raw(req.dest_library, req.dest_key)?;
    conn.execute_batch("PRAGMA foreign_keys = OFF; PRAGMA synchronous = OFF;")?;
    // Triggers keep FTS, topic bookkeeping and exclusion generations current as rows change; loading
    // through them would double that work and invent bookkeeping the snapshot already carries. Save,
    // drop, load, recreate, then rebuild FTS from the base rows.
    let triggers: Vec<(String, String)> = {
        let mut s = conn.prepare(
            "SELECT name, sql FROM sqlite_master WHERE type = 'trigger' AND sql IS NOT NULL",
        )?;
        let v = s
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        v
    };
    for (name, _) in &triggers {
        conn.execute_batch(&format!("DROP TRIGGER {}", quote_ident(name)))?;
    }
    let existing: HashSet<String> = {
        let mut s = conn.prepare("SELECT name FROM sqlite_master WHERE type = 'table'")?;
        let v = s
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        v
    };
    // sqlite_sequence last: loading rows moves it, and the snapshot's values are what must win.
    let mut order: Vec<&TableManifest> = manifest
        .tables
        .iter()
        .filter(|t| t.name != "sqlite_sequence")
        .collect();
    order.extend(
        manifest
            .tables
            .iter()
            .filter(|t| t.name == "sqlite_sequence"),
    );
    let mut outcome = RestoreOutcome {
        tables_loaded: 0,
        tables_skipped: Vec::new(),
        rows: 0,
        chunks_read: 0,
    };
    conn.execute_batch("BEGIN")?;
    for table in order {
        if !existing.contains(&table.name) {
            outcome.tables_skipped.push(table.name.clone());
            continue;
        }
        let dest_cols = dest_columns(&conn, &table.name)?;
        outcome.rows += load_table(
            &conn,
            table,
            &dest_cols,
            keys,
            req.account_id,
            source,
            hooks,
            &mut outcome.chunks_read,
        )?;
        outcome.tables_loaded += 1;
    }
    conn.execute_batch("COMMIT")?;
    for (_, sql) in &triggers {
        conn.execute_batch(sql)?;
    }
    rebuild_fts(&conn)?;
    crate::dedup::prepare_restored_library(&conn, manifest, req.new_device_id)?;
    let verdict: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(BackupError::RestoredLibraryInvalid(
            verdict.chars().take(200).collect(),
        ));
    }
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA wal_checkpoint(TRUNCATE);")?;
    conn.close().map_err(|(_, e)| BackupError::Db(e))?;
    // A client delete that was owed its index clean-up when the snapshot was taken is still owed it here
    // (the flag is in the restored kv_meta): run it now, so a restored snapshot never keeps a deleted
    // client's words in its full-text pages. It runs again after the first pull if more arrives.
    let store = match req.dest_key {
        None => memory::Store::open(req.dest_library, req.models_dir)?,
        Some(key) => memory::Store::open_keyed(req.dest_library, req.models_dir, key, &memory::KeyedOpenOptions::default())?,
    };
    store.run_owed_client_cleanup()?;
    // The notes' search copies and topic memberships are made again from the notes themselves.
    store.rebuild_note_index()?;
    drop(store);
    guard.armed = false;
    Ok(outcome)
}

/// Rebuilds every FTS5 index from its base table (external-content tables only, which is all this
/// schema has). Names come from the new library's own schema.
fn rebuild_fts(conn: &Connection) -> Result<()> {
    let names: Vec<String> = {
        let mut s = conn.prepare(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND sql LIKE 'CREATE VIRTUAL TABLE%USING fts5%'",
        )?;
        let v = s
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        v
    };
    for n in names {
        conn.execute_batch(&format!(
            "INSERT INTO {0}({0}) VALUES('rebuild')",
            quote_ident(&n)
        ))?;
    }
    Ok(())
}

pub struct VerifyReport {
    pub chunks: usize,
    pub rows: u64,
}

/// The cheap dry run: every chunk the manifest lists exists, opens under the key and hashes to its id,
/// and holds the rows the manifest says. Writes nothing.
pub fn verify_snapshot(
    keys: &BackupKeys,
    account_id: &str,
    manifest: &Manifest,
    source: &mut dyn ChunkSource,
    hooks: &Hooks<'_>,
) -> Result<VerifyReport> {
    manifest.validate()?;
    let mut report = VerifyReport { chunks: 0, rows: 0 };
    for table in &manifest.tables {
        for cref in &table.chunks {
            hooks.check_cancel()?;
            let plain = open_chunk(keys, account_id, &cref.id, &source.get_chunk(&cref.id)?)?;
            let mut r = read_chunk(&plain, table, cref.rows)?;
            for _ in 0..cref.rows {
                for _ in 0..table.columns.len() {
                    r.value()?;
                }
            }
            if !r.at_end() {
                return Err(BackupError::Tampered("chunk has extra bytes"));
            }
            report.chunks += 1;
            report.rows += u64::from(cref.rows);
        }
    }
    Ok(report)
}
