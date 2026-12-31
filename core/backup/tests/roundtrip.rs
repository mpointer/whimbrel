mod common;
use common::*;

use backup::{BackupError, Hooks, MemoryStore};

fn kept_tables_of(path: &std::path::Path) -> Vec<String> {
    let c = rusqlite::Connection::open(path).unwrap();
    backup::tables::kept_tables(&c)
        .unwrap()
        .into_iter()
        .map(|t| t.name)
        .collect()
}

/// Tables a restore legitimately changes (bookkeeping it adds); every other kept table must come back
/// identical.
const CHANGED_BY_RESTORE: &[&str] = &[
    "sqlite_sequence", // opening the restored library seeds its background jobs
    "kv_meta",
    "sync_cursor",
    "sync_row_map",
    "sync_meeting_map",
    "meeting",
    "meeting_part",
    "meeting_snapshot",
    "sync_outbox",
];

#[test]
fn round_trip_restores_every_kept_table() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    assert!(out.stats.rows > 100);
    let dest = lib.dir.path().join("restored.sqlite");
    let r = restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    assert_eq!(r.rows, out.manifest.total_rows());
    let src = lib.raw();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let tables = kept_tables_of(&lib.path);
    assert!(tables.len() > 30, "{tables:?}");
    for t in &tables {
        if CHANGED_BY_RESTORE.contains(&t.as_str()) {
            continue;
        }
        assert_eq!(dump(&src, t), dump(&dst, t), "table {t} differs");
    }
}

#[test]
fn restore_rebuilds_fts_and_keeps_triggers() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let hits: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM items_fts WHERE items_fts MATCH 'secret'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(hits >= 40, "fts rebuilt from base rows: {hits}");
    let fresh = lib.dir.path().join("fresh.sqlite");
    drop(memory::Store::open(&fresh, &lib.models()).unwrap());
    let n = |p: &std::path::Path| -> i64 {
        rusqlite::Connection::open(p)
            .unwrap()
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='trigger'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    };
    assert_eq!(n(&dest), n(&fresh), "every trigger is back");
    // The restored library opens as a normal Store and takes new writes.
    let s = memory::Store::open(&dest, &lib.models()).unwrap();
    s.set_own_device_id(NEW);
    capture(&s, NEW, 500, "written after the restore");
}

#[test]
fn restore_clears_audio_paths_and_resets_the_embedding_cursor() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let with_audio: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM meeting WHERE audio_path IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(with_audio, 0);
    let src_with_audio: i64 = lib
        .raw()
        .query_row(
            "SELECT COUNT(*) FROM meeting WHERE audio_path IS NOT NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(src_with_audio, 1, "the fixture had one");
    let cursor: String = dst
        .query_row(
            "SELECT value FROM kv_meta WHERE key = 'embedding_reindex_cursor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(cursor, "items:0");
    let owed: i64 = rusqlite::Connection::open(&dest)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM kv_meta WHERE key = 'topic_vec_rebuild_after' AND value = '0'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(owed, 1, "a restore owes the topic vectors");
    let s = memory::Store::open(&dest, &lib.models()).unwrap();
    let (done, total) = s.embedding_rebuild_progress().unwrap();
    assert_eq!(done, 0);
    assert!(total > 0);
}

#[test]
fn chunk_ids_are_deterministic_across_separate_copies() {
    let lib = library();
    let mut a = MemoryStore::default();
    let mut b = MemoryStore::default();
    let ma = snapshot(&lib, &mut a).manifest;
    let mb = snapshot(&lib, &mut b).manifest;
    let ids = |s: &MemoryStore| {
        let mut v: Vec<_> = s.chunks.keys().cloned().collect();
        v.sort();
        v
    };
    assert_eq!(
        ids(&a),
        ids(&b),
        "two VACUUM INTO copies of one unchanged library give the same chunks"
    );
    assert_eq!(ma.tables, mb.tables);
}

#[test]
fn an_unchanged_chunk_is_not_uploaded_again() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let first = snapshot(&lib, &mut sink);
    assert_eq!(first.stats.chunks_uploaded, first.stats.chunks);
    let puts = sink.puts;
    capture(lib.s(), OLD, 900, "one more line");
    let second = snapshot(&lib, &mut sink);
    let new = sink.puts - puts;
    assert!(
        new >= 1 && new < second.stats.chunks / 2,
        "only changed chunks go up: {new} of {}",
        second.stats.chunks
    );
    assert_eq!(second.stats.chunks_uploaded, new);
}

#[test]
fn left_out_tables_are_absent_and_the_outbox_is_filtered() {
    let lib = library();
    lib.raw()
        .execute("UPDATE sync_outbox SET state='delivered', delivered_at_unix_ms=1 WHERE rowid IN (SELECT rowid FROM sync_outbox LIMIT 5)", [])
        .unwrap();
    let delivered: i64 = lib
        .raw()
        .query_row(
            "SELECT COUNT(*) FROM sync_outbox WHERE state='delivered'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    let undelivered: i64 = lib
        .raw()
        .query_row(
            "SELECT COUNT(*) FROM sync_outbox WHERE state<>'delivered'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(delivered == 5 && undelivered > 0);
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let names: Vec<&str> = out
        .manifest
        .tables
        .iter()
        .map(|t| t.name.as_str())
        .collect();
    for left_out in [
        "items_vec",
        "items_fts",
        "items_fts_data",
        "capture_item_fts",
        "topic_source_vec",
        "mcp_client_token",
        "sync_round",
    ] {
        assert!(
            !names.contains(&left_out),
            "{left_out} must not be in a snapshot"
        );
    }
    for kept in [
        "sync_row_map",
        "sync_meeting_map",
        "sync_cursor",
        "sync_pending_dependency",
        "sync_outbox",
        "kv_meta",
        "items",
    ] {
        assert!(names.contains(&kept), "{kept} must be in a snapshot");
    }
    let ob = out
        .manifest
        .tables
        .iter()
        .find(|t| t.name == "sync_outbox")
        .unwrap();
    assert_eq!(ob.rows as i64, undelivered);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let got: i64 = dst
        .query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get(0))
        .unwrap();
    assert_eq!(got, undelivered);
}

#[test]
fn sealed_chunks_contain_no_plaintext() {
    let lib = library();
    let mut sink = MemoryStore::default();
    snapshot(&lib, &mut sink);
    for (id, sealed) in &sink.chunks {
        assert!(
            !sealed.windows(14).any(|w| w == b"secret-canary-"),
            "chunk {id} leaks text"
        );
        assert!(
            !sealed.windows(7).any(|w| w == b"Standup"),
            "chunk {id} leaks a title"
        );
    }
}

#[test]
fn any_bit_flip_in_any_chunk_or_the_manifest_fails_closed() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    let ids: Vec<String> = sink.chunks.keys().cloned().collect();
    for id in &ids {
        let good = sink.chunks[id].clone();
        for pos in [0usize, 5, 13, good.len() / 2, good.len() - 1] {
            let mut bad = good.clone();
            bad[pos] ^= 0x01;
            sink.chunks.insert(id.clone(), bad);
            let r = restore_into(&lib, &mut sink, &dest, &out.manifest);
            assert!(r.is_err(), "flip at {pos} in {id} was accepted");
            assert!(!dest.exists(), "a failed restore leaves no library behind");
        }
        sink.chunks.insert(id.clone(), good);
    }
    for pos in [
        0usize,
        1,
        13,
        out.sealed_manifest.len() / 2,
        out.sealed_manifest.len() - 1,
    ] {
        let mut bad = out.sealed_manifest.clone();
        bad[pos] ^= 0x80;
        assert!(backup::open_snapshot(&keys(), ACCOUNT, &bad, APP).is_err());
    }
    // Untouched, it still restores.
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
}

#[test]
fn a_swapped_chunk_a_wrong_key_and_a_wrong_account_fail() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    let mut ids: Vec<String> = sink.chunks.keys().cloned().collect();
    ids.sort();
    let (a, b) = (ids[0].clone(), ids[1].clone());
    let (ca, cb) = (sink.chunks[&a].clone(), sink.chunks[&b].clone());
    sink.chunks.insert(a.clone(), cb);
    sink.chunks.insert(b.clone(), ca);
    assert!(restore_into(&lib, &mut sink, &dest, &out.manifest).is_err());
    sink.chunks.insert(a.clone(), sink.chunks[&b].clone()); // restore a's slot with b's again is still wrong
    assert!(
        backup::open_snapshot(&other_keys(), ACCOUNT, &out.sealed_manifest, APP).is_err(),
        "wrong key"
    );
    assert!(
        backup::open_snapshot(&keys(), "someone-else", &out.sealed_manifest, APP).is_err(),
        "wrong account"
    );
}

#[test]
fn a_snapshot_from_a_newer_app_or_format_is_refused() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let older_app = backup::open_snapshot(&keys(), ACCOUNT, &out.sealed_manifest, "0.9.85");
    assert!(matches!(
        older_app,
        Err(BackupError::NewerThanThisApp { .. })
    ));
    assert!(backup::open_snapshot(&keys(), ACCOUNT, &out.sealed_manifest, "0.10.0").is_ok());
    let mut m = out.manifest.clone();
    m.min_reader_format = 99;
    let sealed = backup::crypto::seal_manifest(&keys(), ACCOUNT, &m.to_json()).unwrap();
    assert!(matches!(
        backup::open_snapshot(&keys(), ACCOUNT, &sealed, APP),
        Err(BackupError::NewerThanThisApp { .. })
    ));
}

#[test]
fn a_hostile_manifest_cannot_carry_sql_or_absurd_sizes() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let full = out
        .manifest
        .tables
        .iter()
        .position(|t| !t.chunks.is_empty())
        .unwrap();
    let mut m = out.manifest.clone();
    m.tables[full].name = "items; DROP TABLE items".into();
    assert!(m.validate().is_err());
    let mut m = out.manifest.clone();
    m.tables[full].columns.push("a\"b".into());
    assert!(m.validate().is_err());
    let mut m = out.manifest.clone();
    m.tables[full].rows += 1;
    assert!(m.validate().is_err(), "row counts must add up");
    let mut m = out.manifest.clone();
    m.tables[full].chunks[0].id = "zz".into();
    assert!(m.validate().is_err());
    // A table the new library does not have is skipped, never created.
    let mut m = out.manifest.clone();
    let mut extra = m.tables[0].clone();
    extra.name = "no_such_table".into();
    m.tables.push(extra);
    let dest = lib.dir.path().join("restored.sqlite");
    let r = restore_into(&lib, &mut sink, &dest, &m).unwrap();
    assert!(r.tables_skipped.contains(&"no_such_table".to_string()));
}

#[test]
fn a_restore_needs_a_new_device_id() {
    let lib = library();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("same.sqlite");
    let r = backup::restore_snapshot(
        &backup::RestoreRequest {
            dest_library: &dest,
            dest_key: None,
            models_dir: &lib.models(),
            new_device_id: OLD,
            app_version: APP,
            account_id: ACCOUNT,
        },
        &keys(),
        &out.manifest,
        &mut sink,
        &mut Hooks::default(),
    );
    assert!(matches!(r, Err(BackupError::Invalid(_))));
    assert!(!dest.exists());
}

#[test]
fn the_temporary_copy_is_removed_on_every_exit_path() {
    let lib = library();
    let scratch = lib.scratch();
    let count = || std::fs::read_dir(&scratch).map(|d| d.count()).unwrap_or(0);
    let mut sink = MemoryStore::default();
    snapshot(&lib, &mut sink);
    assert_eq!(count(), 0, "after success");
    let cancel = std::sync::atomic::AtomicBool::new(false);
    let mut fired = false;
    let mut on_progress = |_: &backup::Progress| {
        if !fired {
            fired = true;
            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        }
    };
    let mut hooks = Hooks {
        cancel: Some(&cancel),
        progress: Some(&mut on_progress),
    };
    let r = backup::create_snapshot(
        &request(&lib, &scratch),
        &keys(),
        &mut MemoryStore::default(),
        &mut hooks,
    );
    assert!(matches!(r, Err(BackupError::Cancelled)));
    assert_eq!(count(), 0, "after cancel");
    struct Failing;
    impl backup::ChunkSink for Failing {
        fn has_chunk(&mut self, _: &str) -> backup::Result<bool> {
            Ok(false)
        }
        fn put_chunk(&mut self, _: &str, _: &[u8]) -> backup::Result<()> {
            Err(BackupError::Io(std::io::Error::other("disk full")))
        }
    }
    let r = backup::create_snapshot(
        &request(&lib, &scratch),
        &keys(),
        &mut Failing,
        &mut Hooks::default(),
    );
    assert!(r.is_err());
    assert_eq!(count(), 0, "after an upload error");
}

#[test]
fn a_damaged_library_takes_no_backup() {
    let mut lib = library();
    lib.close();
    // Zero a run of pages in the middle of the file: quick_check (or the copy) must notice.
    let mut bytes = std::fs::read(&lib.path).unwrap();
    let mid = bytes.len() / 2;
    for b in &mut bytes[mid..mid + 16384] {
        *b = 0xA5;
    }
    std::fs::write(&lib.path, &bytes).unwrap();
    let scratch = lib.scratch();
    let mut sink = MemoryStore::default();
    let r = backup::create_snapshot(
        &request_for(&lib.path, &scratch),
        &keys(),
        &mut sink,
        &mut Hooks::default(),
    );
    assert!(r.is_err(), "a damaged library must not produce a snapshot");
    assert!(sink.chunks.is_empty(), "nothing was uploaded");
    assert_eq!(
        std::fs::read_dir(&scratch).map(|d| d.count()).unwrap_or(0),
        0
    );
}

fn request_for<'a>(
    path: &'a std::path::Path,
    scratch: &'a std::path::Path,
) -> backup::SnapshotRequest<'a> {
    backup::SnapshotRequest {
        library: path,
        library_key: None,
        scratch_dir: scratch,
        device_id: OLD,
        device_name: "t",
        app_version: APP,
        created_at_unix_ms: 0,
        account_id: ACCOUNT,
    }
}

#[test]
fn autoincrement_counters_survive_so_ids_are_never_reused() {
    let lib = library();
    // Delete the newest rows: the counter stays above the highest surviving id.
    let max_before: i64 = lib
        .raw()
        .query_row("SELECT MAX(id) FROM capture_item", [], |r| r.get(0))
        .unwrap();
    lib.raw()
        .execute("DELETE FROM capture_item WHERE id > ?1", [max_before - 5])
        .unwrap();
    let seq: i64 = lib
        .raw()
        .query_row(
            "SELECT seq FROM sqlite_sequence WHERE name='capture_item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(seq >= max_before);
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let s = memory::Store::open(&dest, &lib.models()).unwrap();
    s.set_own_device_id(NEW);
    capture(&s, NEW, 7000, "after restore");
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let newest: i64 = dst
        .query_row("SELECT MAX(id) FROM capture_item", [], |r| r.get(0))
        .unwrap();
    assert!(
        newest > seq,
        "new id {newest} must be above the old counter {seq}"
    );
}

#[test]
fn a_snapshot_from_an_older_shape_restores_and_a_newer_column_is_ignored() {
    let mut lib = library();
    lib.close();
    // Old shape: a column this build added later is missing from the source file.
    {
        let c = lib.raw();
        c.execute_batch("ALTER TABLE capture_item DROP COLUMN source")
            .unwrap();
    }
    let scratch = lib.scratch();
    let mut sink = MemoryStore::default();
    let out = backup::create_snapshot(
        &request_for(&lib.path, &scratch),
        &keys(),
        &mut sink,
        &mut Hooks::default(),
    )
    .unwrap();
    assert!(!out
        .manifest
        .tables
        .iter()
        .find(|t| t.name == "capture_item")
        .unwrap()
        .columns
        .contains(&"source".to_string()));
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let n: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM capture_item WHERE source IS NULL",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 40, "rows restored, the new column takes its default");
    // New shape: the snapshot has a column this build lacks.
    let mut lib2 = library();
    lib2.close();
    lib2.raw().execute_batch("ALTER TABLE capture_item ADD COLUMN from_the_future TEXT; UPDATE capture_item SET from_the_future = 'x'").unwrap();
    let mut sink2 = MemoryStore::default();
    let out2 = backup::create_snapshot(
        &request_for(&lib2.path, &lib2.scratch()),
        &keys(),
        &mut sink2,
        &mut Hooks::default(),
    )
    .unwrap();
    let dest2 = lib2.dir.path().join("restored.sqlite");
    restore_into(&lib2, &mut sink2, &dest2, &out2.manifest).unwrap();
}

#[test]
fn every_table_is_classified() {
    // A new table is kept by default. This list makes whoever adds one look at it: if it holds secrets,
    // caches, or per-computer state, add it to tables::LEFT_OUT; otherwise add it here.
    let lib = library();
    let kept = kept_tables_of(&lib.path);
    let c = lib.raw();
    let mut all: Vec<String> = {
        let mut s = c
            .prepare("SELECT name FROM sqlite_master WHERE type='table'")
            .unwrap();
        let v = s
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        v
    };
    all.sort();
    let virtuals: Vec<String> = {
        let mut s = c
            .prepare(
                "SELECT name FROM sqlite_master WHERE type='table' AND sql LIKE 'CREATE VIRTUAL%'",
            )
            .unwrap();
        let v = s
            .query_map([], |r| r.get::<_, String>(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        v
    };
    for t in &all {
        let is_virtual_or_shadow = virtuals
            .iter()
            .any(|v| t == v || t.starts_with(&format!("{v}_")));
        let left_out = backup::tables::LEFT_OUT.iter().any(|(n, _)| n == t)
            || (t.starts_with("sqlite_") && t != "sqlite_sequence");
        assert_eq!(
            kept.contains(t),
            !(is_virtual_or_shadow || left_out),
            "classification of {t}"
        );
    }
    // Normalise line endings: a Windows checkout may turn the committed LF into CRLF.
    let expected = include_str!("kept_tables.txt").replace("\r\n", "\n");
    let got = kept.join("\n");
    assert_eq!(
        got.trim(),
        expected.trim(),
        "the set of backed-up tables changed: review it, then update tests/kept_tables.txt"
    );
}

#[test]
fn former_self_captures_are_marked_applied_in_the_old_format_without_the_legacy_table_rows() {
    // Perf item 35: once `capture_item` rows are gone, a capture this device pushed in the old format is
    // only an `items` row. Its old-format identity must still be recorded as applied after a restore, or
    // the relay's copy would come back as a second capture.
    let lib = library();
    lib.raw().execute("DELETE FROM capture_item", []).unwrap();
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let mapped: i64 = dst
        .query_row(
            "SELECT COUNT(*) FROM sync_row_map WHERE device_id = ?1 AND row_type = 'capture_item'",
            [OLD],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(mapped, 37, "captures 4..=40, past the push cursor of 3");
}

#[test]
fn notes_their_links_and_a_deleted_note_come_back() {
    let lib = library();
    let store = lib.store.as_ref().unwrap();
    let topic = store.create_seed_topic("Harbour", &[], None).unwrap();
    let kept = store.create_note("tide times", OLD, 1_000).unwrap().id;
    store.file_note(&kept, &topic.key, 1_001).unwrap();
    let deleted = store.create_note("to be deleted", OLD, 1_002).unwrap().id;
    store.delete_note(&deleted, OLD, 1_003).unwrap();
    // A search copy gone astray is made again by the restore.
    lib.raw().execute("DELETE FROM items WHERE kind = 'note'", []).unwrap();

    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();

    let restored = memory::Store::open(&dest, &lib.dir.path().join("models")).unwrap();
    assert_eq!(restored.get_note(&kept).unwrap(), store.get_note(&kept).unwrap());
    assert!(restored.get_note(&deleted).unwrap().is_none());
    assert_eq!(restored.note_topics(&kept).unwrap().len(), 1);
    let copies: i64 = rusqlite::Connection::open(&dest)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM items WHERE kind = 'note' AND external_id = ?1", [&kept], |r| r.get(0))
        .unwrap();
    assert_eq!(copies, 1);
    assert!(restored.restore_note(&deleted, "to be deleted", "new-device", 1_004).is_ok(), "its row came too");
}

/// Going back on a computer in use: its recordings are still there, so the restored library must keep
/// naming them, or the recording clean-up takes them for orphans (#1557).
#[test]
fn restore_keeps_the_paths_of_files_still_on_this_computer() {
    let lib = library();
    let files = lib.dir.path().join("recordings");
    std::fs::create_dir(&files).unwrap();
    let at = |n: &str| files.join(n).to_string_lossy().into_owned();
    for n in ["mic-audio-A.wav", "system-audio-B.m4a", "transcript-A.txt", "10.00.00.png"] {
        std::fs::write(files.join(n), "x").unwrap();
    }
    let src = lib.raw();
    let meeting: i64 = src.query_row("SELECT MIN(id) FROM meeting WHERE audio_path IS NOT NULL", [], |r| r.get(0)).unwrap();
    let put = |sql: &str, p: String| assert!(src.execute(sql, rusqlite::params![p, meeting]).unwrap() > 0, "{sql}");
    // Only the microphone track of A is left; B was compressed after the backup.
    put("UPDATE meeting SET audio_path = ?1 WHERE id = ?2", at("system-audio-A.wav"));
    src.execute("DELETE FROM meeting_part", []).unwrap();
    for (part, audio, transcript) in [(0, "system-audio-B.wav", "transcript-A.txt"), (1, "system-audio-GONE.wav", "transcript-GONE.txt")] {
        src.execute(
            "INSERT INTO meeting_part (meeting_id, part_index, start_unix_ms, audio_path, transcript_path) VALUES (?1, ?2, 1, ?3, ?4)",
            rusqlite::params![meeting, part, at(audio), at(transcript)],
        )
        .unwrap();
    }
    src.execute("DELETE FROM meeting_snapshot", []).unwrap();
    for n in ["10.00.00.png", "10.00.01.png"] {
        src.execute(
            "INSERT INTO meeting_snapshot (meeting_id, captured_unix_ms, file_path, width, height, ocr_text) VALUES (?1, 1, ?2, 1, 1, '')",
            rusqlite::params![meeting, at(n)],
        )
        .unwrap();
    }
    drop(src);
    let mut sink = MemoryStore::default();
    let out = snapshot(&lib, &mut sink);
    let dest = lib.dir.path().join("restored.sqlite");
    restore_into(&lib, &mut sink, &dest, &out.manifest).unwrap();
    let dst = rusqlite::Connection::open(&dest).unwrap();
    let col = |sql: &str| -> Vec<Option<String>> {
        dst.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().collect::<rusqlite::Result<_>>().unwrap()
    };
    assert_eq!(col("SELECT audio_path FROM meeting WHERE audio_path IS NOT NULL"), vec![Some(at("system-audio-A.wav"))]);
    assert_eq!(col("SELECT audio_path FROM meeting_part ORDER BY part_index"), vec![Some(at("system-audio-B.m4a")), None]);
    assert_eq!(col("SELECT transcript_path FROM meeting_part ORDER BY part_index"), vec![Some(at("transcript-A.txt")), None]);
    assert_eq!(col("SELECT file_path FROM meeting_snapshot ORDER BY file_path"), vec![Some(String::new()), Some(at("10.00.00.png"))]);
}
