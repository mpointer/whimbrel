//! Taking a snapshot: a consistent copy of the library, cut into content-addressed chunks.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use memory::DbKey;
use rusqlite::{types::ValueRef, Connection};

use crate::crypto::{chunk_id, seal_chunk, seal_manifest};
use crate::error::{BackupError, Result};
use crate::keys::BackupKeys;
use crate::manifest::{ChunkRef, Manifest, TableManifest, FORMAT_VERSION};
use crate::rowcodec::{encode_value, put_varint};
use crate::store::ChunkSink;
use crate::tables::{kept_tables, select_sql, TableSpec};

/// Plaintext chunks start with this, then the table name and the row count.
pub(crate) const CHUNK_MAGIC: &[u8; 4] = b"WBC\x01";
/// An edge only closes a chunk that has at least this much (keeps tiny tables in one chunk).
const MIN_CHUNK_RAW: usize = 256 * 1024;
/// A chunk that gets this big is cut whether or not an edge came (hard cap). The hosted server takes
/// 16 MiB per sealed object (spec 19.2 item 4), and zstd can grow incompressible data a little, so the raw
/// chunk stops at 15 MiB. One row larger than the rest of the room still makes a bigger chunk; the sealed
/// size is checked before upload.
pub(crate) const MAX_CHUNK_RAW: usize = 15 * 1024 * 1024;
/// About this many chunks per large table (spec section 17.2).
const TARGET_CHUNKS_PER_TABLE: u64 = 16;
const EDGE_MIX: u64 = 11_400_714_819_323_198_485;

pub struct SnapshotRequest<'a> {
    /// The live library. It is only read, on its own connection, so the app is not blocked.
    pub library: &'a Path,
    /// `Some` when the library is SQLCipher-encrypted.
    pub library_key: Option<&'a DbKey>,
    /// Where the temporary consistent copy goes (same encryption as the library). Removed on every exit.
    pub scratch_dir: &'a Path,
    /// This computer's sync device id (the database does not hold it).
    pub device_id: &'a str,
    pub device_name: &'a str,
    pub app_version: &'a str,
    pub created_at_unix_ms: i64,
    pub account_id: &'a str,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Progress {
    pub table: String,
    pub tables_done: usize,
    pub tables_total: usize,
    pub rows_done: u64,
}

#[derive(Default)]
pub struct Hooks<'a> {
    pub cancel: Option<&'a AtomicBool>,
    pub progress: Option<&'a mut dyn FnMut(&Progress)>,
}

impl Hooks<'_> {
    fn check(&self) -> Result<()> {
        if self.cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(BackupError::Cancelled);
        }
        Ok(())
    }
    fn report(&mut self, p: &Progress) {
        if let Some(f) = self.progress.as_mut() {
            f(p);
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SnapshotStats {
    pub rows: u64,
    pub chunks: usize,
    pub chunks_uploaded: usize,
    pub raw_bytes: u64,
    pub sealed_bytes: u64,
    pub sealed_bytes_uploaded: u64,
}

pub struct SnapshotOutcome {
    pub manifest: Manifest,
    /// The encrypted manifest. Write it last: it is the commit point.
    pub sealed_manifest: Vec<u8>,
    pub stats: SnapshotStats,
}

/// The temporary copy and its sidecar files, removed when dropped (every exit path).
struct TempCopy(PathBuf);

impl Drop for TempCopy {
    fn drop(&mut self) {
        remove_with_sidecars(&self.0);
    }
}

pub(crate) fn remove_with_sidecars(p: &Path) {
    let _ = std::fs::remove_file(p);
    for suffix in ["-wal", "-shm", "-journal"] {
        let mut s = p.as_os_str().to_owned();
        s.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(s));
    }
}

/// Bytes of scratch space a snapshot of `library` needs: the file and its WAL (the copy is compacted, so
/// this is an upper bound). The caller keeps 1.2 times this free (spec section 5).
pub fn scratch_bytes_needed(library: &Path) -> u64 {
    let len = |p: PathBuf| std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    let mut wal = library.as_os_str().to_owned();
    wal.push("-wal");
    len(library.to_path_buf()) + len(PathBuf::from(wal))
}

fn prev_power_of_two(n: u64) -> u64 {
    if n == 0 {
        1
    } else {
        1 << (63 - n.leading_zeros())
    }
}

/// The modulus whose hash hits mark chunk edges: about `TARGET_CHUNKS_PER_TABLE` chunks. Power of two,
/// so it only changes when a table's row count doubles or halves. 0 means no edges (one chunk).
pub(crate) fn edge_modulus(rows: u64) -> u64 {
    if rows < 2 * TARGET_CHUNKS_PER_TABLE {
        0
    } else {
        prev_power_of_two(rows / TARGET_CHUNKS_PER_TABLE).max(2)
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// A row ends a chunk when this is 0. Depends only on the row's key, so other rows coming and going
/// never move an edge.
pub(crate) fn edge_hash(key_bytes: &[u8], modulus: u64) -> bool {
    modulus != 0 && (fnv1a(key_bytes).wrapping_mul(EDGE_MIX) >> 24) % modulus == 0
}

struct ChunkWriter<'a, S: ChunkSink> {
    keys: &'a BackupKeys,
    account_id: &'a str,
    sink: &'a mut S,
    stats: &'a mut SnapshotStats,
}

impl<S: ChunkSink> ChunkWriter<'_, S> {
    fn flush(&mut self, table: &str, rows: u32, body: &[u8]) -> Result<ChunkRef> {
        let mut plain = Vec::with_capacity(body.len() + 32);
        plain.extend_from_slice(CHUNK_MAGIC);
        put_varint(&mut plain, table.len() as u64);
        plain.extend_from_slice(table.as_bytes());
        put_varint(&mut plain, u64::from(rows));
        plain.extend_from_slice(body);
        let id = chunk_id(self.keys, &plain);
        self.stats.chunks += 1;
        self.stats.raw_bytes += plain.len() as u64;
        if self.sink.has_chunk(&id)? {
            // The size of a chunk we did not need to seal is not known without sealing it; the stats
            // count only what this run produced.
        } else {
            let sealed = seal_chunk(self.keys, self.account_id, &id, &plain)?;
            self.stats.sealed_bytes += sealed.len() as u64;
            self.stats.sealed_bytes_uploaded += sealed.len() as u64;
            self.stats.chunks_uploaded += 1;
            self.sink.put_chunk(&id, &sealed)?;
        }
        Ok(ChunkRef { id, rows })
    }
}

fn snapshot_table<S: ChunkSink>(
    conn: &Connection,
    spec: &TableSpec,
    w: &mut ChunkWriter<'_, S>,
    hooks: &mut Hooks<'_>,
    progress: &mut Progress,
) -> Result<TableManifest> {
    let count_sql = format!(
        "SELECT COUNT(*) FROM {}{}",
        crate::tables::quote_ident(&spec.name),
        spec.filter
            .map(|f| format!(" WHERE {f}"))
            .unwrap_or_default()
    );
    let total: i64 = conn.query_row(&count_sql, [], |r| r.get(0))?;
    let modulus = edge_modulus(total as u64);
    let pk_idx: Vec<usize> = spec
        .pk
        .iter()
        .map(|p| {
            spec.columns
                .iter()
                .position(|c| c == p)
                .expect("a pk column is a column")
        })
        .collect();
    let mut stmt = conn.prepare(&select_sql(spec))?;
    let mut rows = stmt.query([])?;
    let ncols = spec.columns.len();
    let mut chunks = Vec::new();
    let mut body: Vec<u8> = Vec::new();
    let mut in_chunk: u32 = 0;
    let mut row_bytes: Vec<u8> = Vec::new();
    let mut ranges: Vec<(usize, usize)> = Vec::with_capacity(ncols);
    let mut key_bytes: Vec<u8> = Vec::new();
    let mut n: u64 = 0;
    while let Some(row) = rows.next()? {
        row_bytes.clear();
        ranges.clear();
        for i in 0..ncols {
            let start = row_bytes.len();
            let v: ValueRef<'_> = row.get_ref(i)?;
            encode_value(&mut row_bytes, v);
            ranges.push((start, row_bytes.len()));
        }
        body.extend_from_slice(&row_bytes);
        in_chunk += 1;
        n += 1;
        let edge = if pk_idx.is_empty() {
            edge_hash(&row_bytes, modulus)
        } else {
            key_bytes.clear();
            for i in &pk_idx {
                let (a, b) = ranges[*i];
                key_bytes.extend_from_slice(&row_bytes[a..b]);
            }
            edge_hash(&key_bytes, modulus)
        };
        if (edge && body.len() >= MIN_CHUNK_RAW) || body.len() >= MAX_CHUNK_RAW {
            chunks.push(w.flush(&spec.name, in_chunk, &body)?);
            body.clear();
            in_chunk = 0;
            hooks.check()?;
            progress.rows_done += n;
            n = 0;
            hooks.report(progress);
        }
    }
    if in_chunk > 0 {
        chunks.push(w.flush(&spec.name, in_chunk, &body)?);
    }
    progress.rows_done += n;
    Ok(TableManifest {
        name: spec.name.clone(),
        columns: spec.columns.clone(),
        rows: total as u64,
        chunks,
    })
}

/// Takes a snapshot of the library into `sink` and returns the manifest. Nothing in `req.library` is
/// written. The copy that rows are read from is removed before this returns, on success and on error.
pub fn create_snapshot<S: ChunkSink>(
    req: &SnapshotRequest<'_>,
    keys: &BackupKeys,
    sink: &mut S,
    hooks: &mut Hooks<'_>,
) -> Result<SnapshotOutcome> {
    hooks.check()?;
    std::fs::create_dir_all(req.scratch_dir)?;
    let copy_path = req.scratch_dir.join(format!(
        "whimbrel-snapshot-{}.sqlite",
        hex::encode(rand::random::<[u8; 8]>())
    ));
    let _guard = TempCopy(copy_path.clone());
    {
        let live = memory::backup_io::open_raw(req.library, req.library_key)?;
        memory::backup_io::copy_library(&live, req.library_key, &copy_path)?;
    }
    hooks.check()?;
    let conn = memory::backup_io::open_raw(&copy_path, req.library_key)?;
    // The library is checked on the copy, so the check never loads the live file. A damaged library
    // never overwrites good history: the caller keeps the last good snapshots.
    let verdict: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(BackupError::SourceCorrupt(
            verdict.chars().take(200).collect(),
        ));
    }
    let schema_stamp: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    let push_cursor: i64 = conn
        .query_row(
            "SELECT last_pushed_seq FROM sync_push_cursor WHERE id = 1",
            [],
            |r| r.get(0),
        )
        .unwrap_or(0);
    let specs = kept_tables(&conn)?;
    let mut stats = SnapshotStats::default();
    let mut tables = Vec::with_capacity(specs.len());
    let mut progress = Progress {
        tables_total: specs.len(),
        ..Default::default()
    };
    {
        let mut w = ChunkWriter {
            keys,
            account_id: req.account_id,
            sink,
            stats: &mut stats,
        };
        for spec in &specs {
            hooks.check()?;
            progress.table = spec.name.clone();
            tables.push(snapshot_table(&conn, spec, &mut w, hooks, &mut progress)?);
            progress.tables_done += 1;
            hooks.report(&progress);
        }
    }
    stats.rows = tables.iter().map(|t| t.rows).sum();
    let manifest = Manifest {
        format: FORMAT_VERSION,
        min_reader_format: FORMAT_VERSION,
        app_version: req.app_version.to_string(),
        schema_stamp,
        created_at_unix_ms: req.created_at_unix_ms,
        device_name: req.device_name.to_string(),
        old_device_id: req.device_id.to_string(),
        push_cursor,
        tables,
    };
    let sealed_manifest = seal_manifest(keys, req.account_id, &manifest.to_json())?;
    Ok(SnapshotOutcome {
        manifest,
        sealed_manifest,
        stats,
    })
}
