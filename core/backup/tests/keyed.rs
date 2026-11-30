//! The SQLCipher path: a keyed library is backed up and restored without a plaintext copy on disk.
#![cfg(feature = "sqlcipher")]
mod common;
use common::*;

use backup::{Hooks, MemoryStore};
use memory::{DbKey, KeyedOpenOptions, Store};

fn keyed_library(key: &DbKey) -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core-memory.sqlite");
    let s = Store::open_keyed(
        &path,
        &dir.path().join("models"),
        key,
        &KeyedOpenOptions::default(),
    )
    .unwrap();
    s.set_own_device_id(OLD);
    for n in 0..40 {
        capture(&s, OLD, n, &format!("capture number {n} secret-canary-{n}"));
    }
    meeting(&s, OLD, "Standup", 10_000, Some("/a/b.caf"));
    s.set_sync_push_cursor(3).unwrap();
    (dir, path)
}

#[test]
fn a_keyed_library_round_trips_into_a_keyed_library_under_a_new_key() {
    let src_key = DbKey::new([1u8; 32]);
    let new_key = DbKey::new([2u8; 32]);
    let (dir, path) = keyed_library(&src_key);
    let scratch = dir.path().join("scratch");
    let mut sink = MemoryStore::default();
    let mut header_seen: Vec<Vec<u8>> = Vec::new();
    let scratch2 = scratch.clone();
    let mut on_progress = |_: &backup::Progress| {
        for e in std::fs::read_dir(&scratch2).unwrap().flatten() {
            let b = std::fs::read(e.path()).unwrap_or_default();
            header_seen.push(b.iter().take(16).copied().collect());
        }
    };
    let _ = std::fs::create_dir_all(&scratch);
    let out = backup::create_snapshot(
        &backup::SnapshotRequest {
            library: &path,
            library_key: Some(&src_key),
            scratch_dir: &scratch,
            device_id: OLD,
            device_name: "t",
            app_version: APP,
            created_at_unix_ms: 0,
            account_id: ACCOUNT,
        },
        &keys(),
        &mut sink,
        &mut Hooks {
            cancel: None,
            progress: Some(&mut on_progress),
        },
    )
    .unwrap();
    assert!(
        !header_seen.is_empty(),
        "the copy existed while rows were read"
    );
    assert!(
        header_seen
            .iter()
            .all(|h| !h.starts_with(b"SQLite format 3")),
        "the temporary copy of a keyed library is encrypted at rest"
    );
    assert_eq!(std::fs::read_dir(&scratch).unwrap().count(), 0);
    let dest = dir.path().join("restored.sqlite");
    backup::restore_snapshot(
        &backup::RestoreRequest {
            dest_library: &dest,
            dest_key: Some(&new_key),
            models_dir: &dir.path().join("models"),
            new_device_id: NEW,
            app_version: APP,
            account_id: ACCOUNT,
        },
        &keys(),
        &out.manifest,
        &mut sink,
        &mut Hooks::default(),
    )
    .unwrap();
    // Opens only with the new key, and holds the rows.
    assert!(Store::open_keyed(
        &dest,
        &dir.path().join("models"),
        &src_key,
        &KeyedOpenOptions::default()
    )
    .is_err());
    let s = Store::open_keyed(
        &dest,
        &dir.path().join("models"),
        &new_key,
        &KeyedOpenOptions::default(),
    )
    .unwrap();
    let raw = memory::backup_io::open_raw(&dest, Some(&new_key)).unwrap();
    let n: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM items WHERE kind <> 'transcript'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(n >= 40, "{n}");
    let hits: i64 = raw
        .query_row(
            "SELECT COUNT(*) FROM items_fts WHERE items_fts MATCH 'secret'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(hits >= 40);
    drop(s);
    // Neither the key bytes nor the old key reached a chunk.
    for sealed in sink.chunks.values() {
        assert!(!sealed.windows(32).any(|w| w == [1u8; 32]));
    }
}
