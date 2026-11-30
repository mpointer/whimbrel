//! The manifest: what a snapshot is made of. It is the commit point (written last) and is encrypted.

use serde::{Deserialize, Serialize};

use crate::error::{BackupError, Result};

/// Written by this build. A reader refuses a manifest with a higher `min_reader_format`.
pub const FORMAT_VERSION: u32 = 1;
pub const MAX_TABLES: usize = 2_000;
pub const MAX_COLUMNS: usize = 512;
pub const MAX_CHUNKS: usize = 1_000_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkRef {
    pub id: String,
    pub rows: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TableManifest {
    pub name: String,
    /// Sorted by name: the order values are written in.
    pub columns: Vec<String>,
    pub rows: u64,
    /// In key order. Restore treats them as a set; the order is only for people reading a manifest.
    pub chunks: Vec<ChunkRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: u32,
    /// The lowest reader format that can read this snapshot.
    pub min_reader_format: u32,
    /// Cargo version of the app that made it. A restore refuses a snapshot from a newer app
    /// (`SCHEMA_STAMP` is a hash of the schema source, so it cannot say which is newer).
    pub app_version: String,
    /// `PRAGMA user_version` of the source library: this build's schema fingerprint. Informational.
    pub schema_stamp: i64,
    pub created_at_unix_ms: i64,
    pub device_name: String,
    /// The sync device id of the computer that made the snapshot (the "former self", section 17.7).
    pub old_device_id: String,
    /// `sync_push_cursor` read from the same consistent copy the rows came from.
    pub push_cursor: i64,
    pub tables: Vec<TableManifest>,
}

impl Manifest {
    pub fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a manifest always serializes")
    }

    /// Parses and bounds-checks a manifest from an untrusted source (after it was opened with the key).
    pub fn from_json(json: &[u8]) -> Result<Manifest> {
        let m: Manifest = serde_json::from_slice(json)
            .map_err(|e| BackupError::Format(format!("manifest: {e}")))?;
        m.validate()?;
        Ok(m)
    }

    pub fn validate(&self) -> Result<()> {
        if self.min_reader_format > FORMAT_VERSION {
            return Err(BackupError::NewerThanThisApp {
                what: "backup format",
                theirs: self.min_reader_format.to_string(),
                ours: FORMAT_VERSION.to_string(),
            });
        }
        if self.tables.len() > MAX_TABLES {
            return Err(BackupError::TooLarge("tables"));
        }
        let mut chunks = 0usize;
        for t in &self.tables {
            if !is_identifier(&t.name) {
                return Err(BackupError::Format("table name".into()));
            }
            if t.columns.len() > MAX_COLUMNS || t.columns.iter().any(|c| !is_identifier(c)) {
                return Err(BackupError::Format("column name".into()));
            }
            chunks += t.chunks.len();
            if chunks > MAX_CHUNKS {
                return Err(BackupError::TooLarge("chunks"));
            }
            if t.chunks.iter().any(|c| !crate::crypto::is_chunk_id(&c.id)) {
                return Err(BackupError::Format("chunk id".into()));
            }
            let listed: u64 = t.chunks.iter().map(|c| u64::from(c.rows)).sum();
            if listed != t.rows {
                return Err(BackupError::Format("row counts do not add up".into()));
            }
        }
        Ok(())
    }

    /// Every distinct chunk id, for counting references (the server's commit call sends this list).
    pub fn chunk_ids(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .tables
            .iter()
            .flat_map(|t| t.chunks.iter().map(|c| c.id.as_str()))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    pub fn total_rows(&self) -> u64 {
        self.tables.iter().map(|t| t.rows).sum()
    }
}

/// Table and column names are only ever used after being checked against the destination's own schema,
/// but they are held to this shape too, so a manifest can never carry anything else.
pub fn is_identifier(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && !s.as_bytes()[0].is_ascii_digit()
}
