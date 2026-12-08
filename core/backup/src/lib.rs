//! Backups and restore: the engine (docs/superpowers/specs/2026-11-29-backups-restore-design.md).
//!
//! A snapshot is the library's rows, cut into content-addressed chunks, compressed (zstd level 3) and
//! encrypted (ChaCha20-Poly1305) under keys derived from the group key. A manifest lists the chunks and is
//! the commit point. A restore builds a NEW library beside the current one, under a new device id.
//!
//! The engine knows nothing about servers: chunks go to and come from a [`ChunkSink`] and
//! [`ChunkSource`]. The local file backup in [`file`] is one implementation; the hosted uploader of phase
//! 2 is another.

pub mod aside;
pub mod crypto;
pub mod dedup;
pub mod error;
pub mod file;
pub mod hosted;
pub mod http;
pub mod keys;
pub mod manifest;
pub mod newcomputer;
pub mod proof;
pub mod recovery;
pub mod restore;
pub mod retention;
mod rowcodec;
pub mod schedule;
pub mod snapshot;
pub mod store;
pub mod swap;
pub mod tables;

pub use error::{BackupError, Result};
pub use keys::BackupKeys;
pub use manifest::Manifest;
pub use restore::{
    open_snapshot, restore_snapshot, verify_snapshot, RestoreOutcome, RestoreRequest,
};
pub use snapshot::{
    create_snapshot, Hooks, Progress, SnapshotOutcome, SnapshotRequest, SnapshotStats,
};
pub use store::{ChunkSink, ChunkSource, MemoryStore};
