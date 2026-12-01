//! A capture and its `items` twin are one write (perf review item 35, step 1), and a capture
//! that already lacks its twin is repaired without loss or duplicates.

use rusqlite::params;

use crate::{AppliedCaptureItem, AppliedItem, NewCaptureItem, Store, SyncableRow};

const DEV: &str = "dev-a";

fn new_item(text: &str, hash: i64) -> NewCaptureItem {
    NewCaptureItem {
        device_id: DEV.to_string(),
        ts_unix_ms: 1_000 + hash,
        app_bundle_id: "com.test.app".to_string(),
        window_title: format!("Window {hash}"),
        url: Some("https://example.com/x".to_string()),
        text: text.to_string(),
        hash,
        source: "ax".to_string(),
    }
}

fn count(store: &Store, sql: &str) -> i64 {
    store.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Every `items` insert of a capture whose text is `poison` fails, as a full disk or a failing
/// trigger would.
fn poison_mirror(store: &Store) {
    store
        .conn
        .execute_batch(
            "CREATE TRIGGER poison_capture_mirror BEFORE INSERT ON items \
             WHEN NEW.kind = 'capture' AND NEW.body_text = 'poison' \
             BEGIN SELECT RAISE(ABORT, 'mirror refused'); END;",
        )
        .unwrap();
}

fn next_seq(store: &Store) -> i64 {
    count(store, "SELECT next_seq FROM sync_local_seq_counter WHERE id = 1")
}

/// Removes a capture's twin the way a failed mirror leaves the capture: the `capture_item` row stays
/// and no `items` id was ever used for it, so the ids of the rows after it close up.
fn orphan(store: &Store, capture_id: i64) {
    let twin: i64 = store
        .conn
        .query_row(
            "SELECT id FROM items WHERE source_table = 'capture_item' AND source_id = ?1",
            [capture_id],
            |r| r.get(0),
        )
        .unwrap();
    store.conn.execute("DELETE FROM items WHERE id = ?1", [twin]).unwrap();
    store.conn.execute("UPDATE items SET id = id - 1 WHERE id > ?1", [twin]).unwrap();
}

/// What `forget_episode_activity` did before it also removed the twin: the `items` rows of the
/// episode's range, its job and the episode row are gone, the `capture_item` rows are kept. The
/// `items` ids stay used, so the ids have a hole.
fn old_forget(store: &Store, first_capture: i64, last_capture: i64) {
    let ids: Vec<i64> = {
        let mut stmt = store
            .conn
            .prepare("SELECT id FROM items WHERE source_table = 'capture_item' AND source_id BETWEEN ?1 AND ?2")
            .unwrap();
        stmt.query_map([first_capture, last_capture], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    let (start, end) = (*ids.iter().min().unwrap(), *ids.iter().max().unwrap());
    store
        .conn
        .execute(
            "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms) \
             VALUES (?1, 'com.test.app', 'w', 1, 2, ?2, ?3, ?4, 'pending_summary', 1, 1)",
            params![DEV, start, end, ids.len() as i64],
        )
        .unwrap();
    let episode_id = store.conn.last_insert_rowid();
    // The old body of the method, verbatim: items of the range, the job, the episode.
    store
        .conn
        .execute(
            "DELETE FROM items WHERE kind = 'capture' AND device_id = ?1 AND id BETWEEN ?2 AND ?3",
            params![DEV, start, end],
        )
        .unwrap();
    store
        .conn
        .execute(
            "DELETE FROM jobs WHERE job_type = 'episode_summarize' AND content_hash = ?1",
            params![format!("episode_summarize:{episode_id}")],
        )
        .unwrap();
    store.conn.execute("DELETE FROM episodes WHERE id = ?1", [episode_id]).unwrap();
}

/// (title, text, hash, ts, device, app, url, source, local_seq) of a capture as `capture_item`
/// holds it and as its twin holds it.
type Row = (String, String, i64, i64, String, String, Option<String>, Option<String>, Option<i64>);

fn capture_row(store: &Store, id: i64) -> Row {
    store
        .conn
        .query_row(
            "SELECT window_title, text, hash, ts_unix_ms, device_id, app_bundle_id, url, source, local_seq \
             FROM capture_item WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )
        .unwrap()
}

fn twin_row(store: &Store, id: i64) -> Row {
    store
        .conn
        .query_row(
            "SELECT title, body_text, hash, ts_unix_ms, device_id, app_bundle_id, url, source, local_seq \
             FROM items WHERE kind = 'capture' AND source_table = 'capture_item' AND source_id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)),
        )
        .unwrap()
}

#[test]
fn a_failed_mirror_rolls_the_capture_back() {
    let store = Store::open_in_memory().unwrap();
    store.insert_capture_item(&new_item("fine", 1)).unwrap().unwrap();
    poison_mirror(&store);
    let (captures, twins, seq) = (
        count(&store, "SELECT count(*) FROM capture_item"),
        count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"),
        next_seq(&store),
    );

    assert!(store.insert_capture_item(&new_item("poison", 2)).is_err());

    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), captures, "no half-written capture");
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), twins);
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item_fts WHERE capture_item_fts MATCH 'poison'"), 0);
    assert_eq!(next_seq(&store), seq, "the sequence number is given back too");
    // The same capture stores whole once the fault is gone.
    store.conn.execute_batch("DROP TRIGGER poison_capture_mirror").unwrap();
    store.insert_capture_item(&new_item("poison", 2)).unwrap().unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), captures + 1);
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), twins + 1);
}

#[test]
fn a_failed_mirror_in_one_chunk_stores_none_of_the_record() {
    let store = Store::open_in_memory().unwrap();
    poison_mirror(&store);
    let mut chunk_a = new_item("first chunk", 5);
    let mut chunk_b = new_item("poison", 5);
    chunk_a.ts_unix_ms = 9_000;
    chunk_b.ts_unix_ms = 9_000;

    assert!(store.insert_capture_record(&[chunk_a.clone(), chunk_b.clone()]).is_err());
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 0);
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 0);

    store.conn.execute_batch("DROP TRIGGER poison_capture_mirror").unwrap();
    assert_eq!(store.insert_capture_record(&[chunk_a, chunk_b]).unwrap().unwrap().len(), 2);
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 2);
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 2);
}

#[test]
fn a_caller_that_keeps_going_after_a_failed_mirror_is_left_with_no_half_capture() {
    let store = Store::open_in_memory().unwrap();
    poison_mirror(&store);
    store.conn.execute_batch("BEGIN").unwrap();
    assert!(store.insert_capture_item(&new_item("poison", 1)).is_err());
    store.insert_capture_item(&new_item("kept", 2)).unwrap().unwrap();
    store.conn.execute_batch("COMMIT").unwrap();

    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 1);
    assert_eq!(
        count(&store, "SELECT count(*) FROM capture_item c WHERE NOT EXISTS (SELECT 1 FROM items i WHERE i.source_table = 'capture_item' AND i.source_id = c.id)"),
        0
    );
}

#[test]
fn a_failed_mirror_of_a_peers_capture_stores_nothing() {
    let store = Store::open_in_memory().unwrap();
    poison_mirror(&store);
    let item = AppliedCaptureItem {
        ts_unix_ms: 5,
        app_bundle_id: "com.peer".into(),
        window_title: "w".into(),
        url: None,
        text: "poison".into(),
        hash: 3,
        source: None,
    };
    assert!(store.apply_synced_capture_item("peer", 7, &item).is_err());
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 0);

    store.conn.execute_batch("DROP TRIGGER poison_capture_mirror").unwrap();
    let id = store.apply_synced_capture_item("peer", 7, &item).unwrap();
    assert_eq!(twin_row(&store, id), capture_row(&store, id));
}

#[test]
fn repair_creates_exactly_the_missing_twins_with_matching_content() {
    let store = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=6)
        .map(|n| store.insert_capture_item(&new_item(&format!("capture number {n}"), n)).unwrap().unwrap())
        .collect();
    // Three lose their twin; one is a peer's capture with no local_seq (a legacy row).
    for id in [ids[1], ids[3], ids[4]] {
        orphan(&store, id);
    }
    store
        .conn
        .execute("UPDATE capture_item SET local_seq = NULL WHERE id = ?1", [ids[3]])
        .unwrap();
    let healthy_before: Vec<(i64, Row)> =
        [ids[0], ids[2], ids[5]].iter().map(|id| (*id, twin_row(&store, *id))).collect();
    let items_before = count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'");
    let captures_before = count(&store, "SELECT count(*) FROM capture_item");
    let cursor_before = next_seq(&store);

    assert_eq!(store.repair_missing_capture_twins().unwrap(), 3);

    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), items_before + 3);
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), captures_before, "nothing deleted");
    for id in &ids {
        assert_eq!(twin_row(&store, *id), capture_row(&store, *id), "twin of {id} matches");
        assert_eq!(
            count(&store, &format!("SELECT count(*) FROM items WHERE source_table = 'capture_item' AND source_id = {id}")),
            1,
            "exactly one twin for {id}"
        );
    }
    for (id, row) in healthy_before {
        assert_eq!(twin_row(&store, id), row, "a row that had its twin is untouched");
    }
    assert_eq!(next_seq(&store), cursor_before, "no sequence number is allocated");
    // Searchable like any other capture.
    assert!(store.search_keyword("capture number 4", 20).unwrap().iter().any(|i| i.text == "capture number 4"));
}

#[test]
fn repair_is_a_no_op_on_a_healthy_database_and_on_a_second_run() {
    let store = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=4)
        .map(|n| store.insert_capture_item(&new_item(&format!("healthy {n}"), n)).unwrap().unwrap())
        .collect();
    let snapshot = |s: &Store| -> Vec<(i64, Row)> {
        let mut stmt = s
            .conn
            .prepare("SELECT id, title, body_text, hash, ts_unix_ms, device_id, app_bundle_id, url, source, local_seq FROM items ORDER BY id")
            .unwrap();
        stmt.query_map([], |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))
        })
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
    };
    let before = snapshot(&store);
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);
    assert_eq!(snapshot(&store), before);

    orphan(&store, ids[2]);
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 1);
    let repaired = snapshot(&store);
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0, "second run adds nothing");
    assert_eq!(snapshot(&store), repaired);
}

#[test]
fn repair_does_not_duplicate_a_capture_a_peer_already_sent_as_an_items_row() {
    let store = Store::open_in_memory().unwrap();
    let item = AppliedCaptureItem {
        ts_unix_ms: 5,
        app_bundle_id: "com.peer".into(),
        window_title: "w".into(),
        url: None,
        text: "same capture".into(),
        hash: 3,
        source: Some("ax".into()),
    };
    store.insert_capture_item(&new_item("before", 1)).unwrap().unwrap();
    let id = store.apply_synced_capture_item("peer", 7, &item).unwrap();
    store.insert_capture_item(&new_item("after", 2)).unwrap().unwrap();
    // The twin is replaced by the form a pulled `items` row has: no source link, same identity.
    orphan(&store, id);
    store
        .apply_synced_item(
            "peer",
            7,
            None,
            &AppliedItem {
                kind: "capture".into(),
                source: Some("ax".into()),
                ts_unix_ms: 5,
                actors: None,
                title: Some("w".into()),
                body_text: "same capture".into(),
                refs: None,
                flags: None,
                hash: Some(3),
                external_id: None,
                app_bundle_id: Some("com.peer".into()),
                url: None,
            },
        )
        .unwrap();

    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 3);
}

#[test]
fn repair_keeps_a_capture_whose_local_seq_was_reused_by_other_content() {
    // A wiped database keeps its device id and restarts local_seq: an `items` capture row with
    // the same (device, local_seq) but other content is not this capture's twin.
    let store = Store::open_in_memory().unwrap();
    store.insert_capture_item(&new_item("before", 5)).unwrap().unwrap();
    let id = store.insert_capture_item(&new_item("the real one", 1)).unwrap().unwrap();
    store.insert_capture_item(&new_item("after", 6)).unwrap().unwrap();
    let seq = capture_row(&store, id).8.unwrap();
    orphan(&store, id);
    store
        .conn
        .execute(
            "INSERT INTO items (device_id, kind, ts_unix_ms, body_text, hash, local_seq) VALUES (?1, 'capture', 777, 'someone else', 99, ?2)",
            params![DEV, seq],
        )
        .unwrap();

    assert_eq!(store.repair_missing_capture_twins().unwrap(), 1);
    assert_eq!(twin_row(&store, id), capture_row(&store, id));
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 4);
}

#[test]
fn a_repair_that_fails_does_not_stop_the_store_opening() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.sqlite");
    let models = std::path::PathBuf::from("models");
    {
        let store = Store::open(&path, &models).unwrap();
        store.insert_capture_item(&new_item("before", 1)).unwrap().unwrap();
        let id = store.insert_capture_item(&new_item("poison", 2)).unwrap().unwrap();
        store.insert_capture_item(&new_item("after", 3)).unwrap().unwrap();
        orphan(&store, id);
        poison_mirror(&store);
        store.conn.pragma_update(None, "user_version", 0).unwrap();
    }
    let store = Store::open(&path, &models).expect("a failing repair is logged, not fatal");
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 2);
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 3, "nothing is lost either way");
}

#[test]
fn startup_repairs_once_per_schema_stamp_and_a_current_database_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.sqlite");
    let models = std::path::PathBuf::from("models");
    let id = {
        let store = Store::open(&path, &models).unwrap();
        let a = store.insert_capture_item(&new_item("kept", 1)).unwrap().unwrap();
        let b = store.insert_capture_item(&new_item("orphaned", 2)).unwrap().unwrap();
        store.insert_capture_item(&new_item("also kept", 3)).unwrap().unwrap();
        orphan(&store, b);
        assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 2);
        let _ = a;
        b
    };
    // Same build, current stamp: the connection does not migrate, so nothing is repaired.
    let store = Store::open(&path, &models).unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 2);
    // A database last migrated by another build repairs on open.
    store.conn.pragma_update(None, "user_version", 0).unwrap();
    drop(store);
    let store = Store::open(&path, &models).unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 3);
    assert_eq!(twin_row(&store, id), capture_row(&store, id));
    // And a further stale-stamp open finds nothing to do.
    store.conn.pragma_update(None, "user_version", 0).unwrap();
    drop(store);
    let store = Store::open(&path, &models).unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 3);
}

/// Sync identity is `(device, local_seq)`. A repaired capture keeps the one it had, the push
/// cursor does not move, so a row already sent is never offered again and a row not yet sent is
/// offered once; a peer applying everything offered ends with each capture exactly once.
#[test]
fn a_repaired_capture_is_offered_once_with_its_own_identity_and_a_peer_gets_no_duplicate() {
    let a = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=5)
        .map(|n| a.insert_capture_item(&new_item(&format!("sync capture {n}"), n)).unwrap().unwrap())
        .collect();
    let seqs: Vec<i64> = ids.iter().map(|id| capture_row(&a, *id).8.unwrap()).collect();
    // Captures 1-3 were pushed already (cursor past them), 2 and 4 lost their twin.
    a.set_sync_push_cursor(seqs[2]).unwrap();
    orphan(&a, ids[1]);
    orphan(&a, ids[3]);
    assert_eq!(a.repair_missing_capture_twins().unwrap(), 2);
    assert_eq!(a.get_sync_push_cursor().unwrap(), seqs[2], "repair leaves the push cursor alone");

    let offered = a.unpushed_item_rows(DEV, a.get_sync_push_cursor().unwrap()).unwrap();
    let offered_seqs: Vec<i64> = offered
        .iter()
        .map(|r| match r {
            SyncableRow::Item { local_seq, .. } => *local_seq,
            _ => panic!("only item rows"),
        })
        .collect();
    let mut sorted = offered_seqs.clone();
    sorted.sort();
    assert_eq!(sorted, vec![seqs[3], seqs[4]], "the unsent captures, the repaired one included, once each");
    // The old format offers the very same identities, so mixed-mode peers see one capture per seq.
    let legacy: Vec<i64> = a
        .unpushed_rows(DEV, seqs[2])
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            SyncableRow::CaptureItem { local_seq, .. } => Some(*local_seq),
            _ => None,
        })
        .collect();
    let mut legacy_sorted = legacy;
    legacy_sorted.sort();
    assert_eq!(legacy_sorted, sorted);

    // Peer: has captures 1-3 from earlier rounds (as legacy rows), then pulls what is offered.
    let b = Store::open_in_memory().unwrap();
    for (n, seq) in seqs.iter().enumerate().take(3) {
        b.apply_synced_capture_item(
            DEV,
            *seq,
            &AppliedCaptureItem {
                ts_unix_ms: 1_000 + n as i64 + 1,
                app_bundle_id: "com.test.app".into(),
                window_title: format!("Window {}", n + 1),
                url: Some("https://example.com/x".into()),
                text: format!("sync capture {}", n + 1),
                hash: n as i64 + 1,
                source: Some("ax".into()),
            },
        )
        .unwrap();
    }
    for row in offered {
        if let SyncableRow::Item { local_seq, item, .. } = row {
            b.apply_synced_item(DEV, local_seq, None, &item).unwrap();
        }
    }
    assert_eq!(count(&b, "SELECT count(*) FROM items WHERE kind = 'capture'"), 5);
    for n in 1..=5 {
        assert_eq!(
            count(&b, &format!("SELECT count(*) FROM items WHERE kind = 'capture' AND body_text = 'sync capture {n}'")),
            1,
            "capture {n} exactly once on the peer"
        );
    }
}

#[test]
fn forgetting_an_episode_takes_its_legacy_captures_too_so_the_repair_cannot_bring_them_back() {
    let store = Store::open_in_memory().unwrap();
    let kept = store.insert_capture_item(&new_item("kept capture", 1)).unwrap().unwrap();
    let gone_a = store.insert_capture_item(&new_item("forgotten capture a", 2)).unwrap().unwrap();
    let gone_b = store.insert_capture_item(&new_item("forgotten capture b", 3)).unwrap().unwrap();
    let item_id = |cap: i64| -> i64 {
        store
            .conn
            .query_row(
                "SELECT id FROM items WHERE source_table = 'capture_item' AND source_id = ?1",
                [cap],
                |r| r.get(0),
            )
            .unwrap()
    };
    let (start, end) = (item_id(gone_a), item_id(gone_b));
    let episode_id: i64 = store
        .conn
        .query_row(
            "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms) \
             VALUES (?1, 'com.test.app', 'w', 1002, 1003, ?2, ?3, 2, 'pending_summary', 1, 1) RETURNING id",
            params![DEV, start, end],
            |r| r.get(0),
        )
        .unwrap();

    assert!(store.forget_episode_activity(episode_id).unwrap());

    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 1);
    assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {kept}")), 1);
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0, "nothing forgotten comes back");
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 1);
}

/// The fixture of a device that forgot an episode before this build: its `items` rows are gone,
/// its `capture_item` rows still hold the text, and the episode and job rows are gone too.
fn forgotten_device(store: &Store) -> (Vec<i64>, Vec<i64>) {
    let mut ids = Vec::new();
    for n in 1..=6 {
        ids.push(store.insert_capture_item(&new_item(&format!("capture number {n}"), n)).unwrap().unwrap());
    }
    old_forget(store, ids[2], ids[3]);
    (ids[2..=3].to_vec(), vec![ids[0], ids[1], ids[4], ids[5]])
}

#[test]
fn leftovers_of_an_old_forget_are_not_brought_back_and_not_deleted() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, kept) = forgotten_device(&store);
    assert_eq!(count(&store, "SELECT count(*) FROM episodes"), 0, "the forget left no episode row");
    assert_eq!(count(&store, "SELECT count(*) FROM jobs WHERE job_type = 'episode_summarize'"), 0, "and no job");
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 4);

    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);

    for id in &forgotten {
        assert_eq!(
            count(&store, &format!("SELECT count(*) FROM items WHERE source_table = 'capture_item' AND source_id = {id}")),
            0,
            "the forgotten capture is not copied back into items"
        );
        assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {id}")), 1, "and is not deleted");
    }
    for id in &kept {
        assert_eq!(twin_row(&store, *id), capture_row(&store, *id));
    }
}

#[test]
fn a_never_mirrored_capture_is_repaired_next_to_old_forget_leftovers() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, _) = forgotten_device(&store);
    // A later capture whose mirror failed (no items id was used), between two mirrored ones.
    let before = store.insert_capture_item(&new_item("after the forget 1", 10)).unwrap().unwrap();
    let lost = store.insert_capture_item(&new_item("after the forget 2", 11)).unwrap().unwrap();
    let after = store.insert_capture_item(&new_item("after the forget 3", 12)).unwrap().unwrap();
    orphan(&store, lost);
    let _ = (before, after);

    assert_eq!(store.repair_missing_capture_twins().unwrap(), 1);

    assert_eq!(twin_row(&store, lost), capture_row(&store, lost));
    for id in &forgotten {
        assert_eq!(
            count(&store, &format!("SELECT count(*) FROM items WHERE source_table = 'capture_item' AND source_id = {id}")),
            0
        );
    }
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0, "a second run adds nothing");
}

#[test]
fn a_capture_with_no_twin_on_one_side_is_left_alone() {
    let store = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=3)
        .map(|n| store.insert_capture_item(&new_item(&format!("edge {n}"), n)).unwrap().unwrap())
        .collect();
    orphan(&store, ids[0]);
    orphan(&store, ids[2]);
    // Nothing proves these were never mirrored, so nothing is copied; both stay in capture_item.
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 3);
}

// ---- leftovers of older forgets: uncertain captures are inert, never deleted ----

fn quarantined(store: &Store) -> Vec<i64> {
    let mut stmt = store.conn.prepare("SELECT capture_item_id FROM capture_item_quarantine ORDER BY 1").unwrap();
    stmt.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

fn pushed_hashes(store: &Store) -> Vec<i64> {
    store
        .unpushed_rows(DEV, 0)
        .unwrap()
        .into_iter()
        .filter_map(|r| match r {
            SyncableRow::CaptureItem { item, .. } => Some(item.hash),
            _ => None,
        })
        .collect()
}

#[test]
fn uncertain_captures_are_recorded_and_a_repaired_one_is_not() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, kept) = forgotten_device(&store);
    let before = store.insert_capture_item(&new_item("after the forget 1", 10)).unwrap().unwrap();
    let lost = store.insert_capture_item(&new_item("after the forget 2", 11)).unwrap().unwrap();
    let after = store.insert_capture_item(&new_item("after the forget 3", 12)).unwrap().unwrap();
    orphan(&store, lost);
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 1);
    assert_eq!(quarantined(&store), forgotten, "only the two leftovers, not the repaired capture");
    let _ = (kept, before, after);
    // Re-evaluated on each run, idempotent.
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);
    assert_eq!(quarantined(&store), forgotten);
}

#[test]
fn a_capture_a_peer_already_sent_as_an_items_row_is_not_quarantined() {
    let store = Store::open_in_memory().unwrap();
    let ids: Vec<i64> = (1..=3)
        .map(|n| store.insert_capture_item(&new_item(&format!("peer {n}"), n)).unwrap().unwrap())
        .collect();
    // The middle twin becomes an `items` row with no source link, as a peer's form of the capture.
    store
        .conn
        .execute(
            "UPDATE items SET source_table = NULL, source_id = NULL WHERE source_table = 'capture_item' AND source_id = ?1",
            [ids[1]],
        )
        .unwrap();
    assert_eq!(store.repair_missing_capture_twins().unwrap(), 0);
    assert!(quarantined(&store).is_empty());
}

#[test]
fn uncertain_captures_are_absent_from_every_reader_and_still_deletable() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, kept) = forgotten_device(&store);
    let repaired = {
        let before = store.insert_capture_item(&new_item("after the forget 1", 10)).unwrap().unwrap();
        let lost = store.insert_capture_item(&new_item("after the forget 2", 11)).unwrap().unwrap();
        let after = store.insert_capture_item(&new_item("after the forget 3", 12)).unwrap().unwrap();
        orphan(&store, lost);
        let _ = (before, after);
        lost
    };
    store.repair_missing_capture_twins().unwrap();
    assert_eq!(quarantined(&store), forgotten);

    // Legacy push scan to older peers: hashes 3 and 4 are the leftovers.
    let pushed = pushed_hashes(&store);
    assert!(!pushed.contains(&3) && !pushed.contains(&4), "leftovers are not pushed: {pushed:?}");
    for h in [1, 2, 5, 6, 11] {
        assert!(pushed.contains(&h), "capture with hash {h} is still pushed");
    }

    // Export of a capture held only in capture_item.
    for id in &forgotten {
        assert!(store.capture_item_export_row(*id).unwrap().is_none());
    }
    assert!(store.capture_item_export_row(kept[0]).unwrap().is_some());
    assert!(store.capture_item_export_row(repaired).unwrap().is_some());

    // Review labels, excerpts and app of the topic inventory.
    for id in &forgotten {
        let id = id.to_string();
        assert!(store.client_item_label("capture", &id).unwrap().is_none());
        assert!(store.client_item_find("capture", &id, &|t| Some(t.to_string())).unwrap().is_none());
        assert!(store.client_capture_app(&id).unwrap().is_none());
    }
    let kept_id = kept[0].to_string();
    assert!(store.client_item_label("capture", &kept_id).unwrap().is_some());
    assert!(store.client_item_find("capture", &kept_id, &|t| Some(t.to_string())).unwrap().is_some());
    assert!(store.client_capture_app(&kept_id).unwrap().is_some());

    // Dedupe does not match a forgotten leftover, so a new capture with the same text is kept.
    assert!(!store.capture_hash_exists("com.test.app", 3).unwrap());
    assert!(!store.capture_record_exists(DEV, "com.test.app", 3, 1_003).unwrap());
    assert!(store.capture_hash_exists("com.test.app", 1).unwrap());
    assert!(store.insert_capture_item(&new_item("capture number 3", 3)).unwrap().is_some());

    // Nothing was deleted by any of this.
    for id in &forgotten {
        assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {id}")), 1);
    }
}

#[test]
fn retention_and_forget_still_delete_a_quarantined_capture() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, _) = forgotten_device(&store);
    store.repair_missing_capture_twins().unwrap();
    assert_eq!(quarantined(&store), forgotten);

    // Forget one by id: deleted, and its quarantine entry goes with it.
    assert!(store.delete_client_capture(forgotten[0]).unwrap().is_some());
    assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {}", forgotten[0])), 0);
    assert_eq!(quarantined(&store), vec![forgotten[1]]);

    // Retention reaches the other, and counts it.
    let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: None, conversation_days: None };
    let result = store.apply_retention(&policy, i64::MAX / 4).unwrap();
    assert!(result.capture_items_deleted >= 1);
    assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {}", forgotten[1])), 0);
    assert!(quarantined(&store).is_empty());
}

#[test]
fn the_secrets_sweep_still_redacts_a_quarantined_capture() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, _) = forgotten_device(&store);
    store.repair_missing_capture_twins().unwrap();
    let secret = "sk-ant-api03-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    store
        .conn
        .execute("UPDATE capture_item SET text = ?1 WHERE id = ?2", params![format!("key {secret}"), forgotten[0]])
        .unwrap();
    while !store.redact_stored_secrets_batch(1000).unwrap() {}
    let text: String = store
        .conn
        .query_row("SELECT text FROM capture_item WHERE id = ?1", [forgotten[0]], |r| r.get(0))
        .unwrap();
    assert!(!text.contains(secret), "the sweep reaches a quarantined row: {text}");
}

#[test]
fn a_failed_copy_does_not_undo_the_record_of_the_uncertain_captures() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, _) = forgotten_device(&store);
    let before = store.insert_capture_item(&new_item("after the forget 1", 10)).unwrap().unwrap();
    let lost = store.insert_capture_item(&new_item("poison", 11)).unwrap().unwrap();
    let after = store.insert_capture_item(&new_item("after the forget 3", 12)).unwrap().unwrap();
    orphan(&store, lost);
    let _ = (before, after);
    poison_mirror(&store);
    assert!(store.repair_missing_capture_twins().is_err(), "the copy of the poisoned capture fails");
    assert_eq!(quarantined(&store), forgotten, "the leftovers are still recorded");
    assert!(pushed_hashes(&store).iter().all(|h| *h != 3 && *h != 4));
}

// ---- Step 2 (perf item 35): the readers take a capture from its `items` row ----

/// What steps 3 and 4 leave behind: the capture in `items` only.
fn drop_legacy_copy(store: &Store, capture_id: i64) {
    store.conn.execute("DELETE FROM capture_item WHERE id = ?1", [capture_id]).unwrap();
}

#[test]
fn the_dedupe_reads_items_and_counts_only_this_devices_captures() {
    let store = Store::open_in_memory().unwrap();
    let id = store.insert_capture_item(&new_item("same screen", 7)).unwrap().unwrap();
    drop_legacy_copy(&store, id);
    // Own device, same app and hash: the consecutive duplicate is skipped, from `items` alone.
    assert!(store.insert_capture_item(&new_item("same screen", 7)).unwrap().is_none());
    assert!(store.capture_record_exists(DEV, "com.test.app", 7, 1_007).unwrap());
    assert!(store.capture_hash_exists("com.test.app", 7).unwrap());
    // A peer's capture of the same screen is not this device's duplicate.
    let peer = AppliedCaptureItem {
        ts_unix_ms: 9_000,
        app_bundle_id: "com.test.app".into(),
        window_title: "W".into(),
        url: None,
        text: "peer screen".into(),
        hash: 55,
        source: Some("ax".into()),
    };
    store.apply_synced_capture_item("dev-peer", 1, &peer).unwrap();
    let mut mine = new_item("peer screen", 55);
    mine.ts_unix_ms = 9_500;
    assert!(store.insert_capture_item(&mine).unwrap().is_some(), "a peer's row never suppresses a local capture");
    assert!(!store.capture_record_exists(DEV, "com.test.app", 55, 9_000).unwrap());
    assert!(store.capture_record_exists("dev-peer", "com.test.app", 55, 9_000).unwrap());
}

#[test]
fn the_legacy_push_is_built_from_items_with_the_same_fields() {
    let store = Store::open_in_memory().unwrap();
    let id = store.insert_capture_item(&new_item("legacy wire text", 3)).unwrap().unwrap();
    let before: Vec<SyncableRow> = store.unpushed_rows(DEV, 0).unwrap();
    drop_legacy_copy(&store, id);
    let after: Vec<SyncableRow> = store.unpushed_rows(DEV, 0).unwrap();
    assert_eq!(after.len(), 1);
    let fields = |rows: &[SyncableRow]| match &rows[0] {
        SyncableRow::CaptureItem { local_seq, item } => (
            *local_seq,
            item.ts_unix_ms,
            item.app_bundle_id.clone(),
            item.window_title.clone(),
            item.url.clone(),
            item.text.clone(),
            item.hash,
            item.source.clone(),
        ),
        _ => panic!("a capture_item row"),
    };
    assert_eq!(fields(&after), fields(&before), "old peers get the same row either way");
    // The push cursor still applies.
    let seq = fields(&after).0;
    assert!(store.unpushed_rows(DEV, seq).unwrap().is_empty());
}

#[test]
fn counts_and_the_retention_result_come_from_items() {
    let store = Store::open_in_memory().unwrap();
    for n in 1..=4 {
        let id = store.insert_capture_item(&new_item(&format!("old capture {n}"), n)).unwrap().unwrap();
        drop_legacy_copy(&store, id);
    }
    assert_eq!(store.count().unwrap(), 4);
    let (n, bytes) = store.captures_older_than(i64::MAX / 4).unwrap();
    assert_eq!((n, bytes), (4, "old capture 1".len() as i64 * 4));
    let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: None, conversation_days: None };
    let now = 1_000 + 3 * 86_400_000;
    assert_eq!(store.retention_preview(&policy, now).unwrap().capture_items, 4);
    assert_eq!(store.apply_retention(&policy, now).unwrap().capture_items_deleted, 4);
    assert_eq!(store.count().unwrap(), 0);
}

#[test]
fn retention_still_clears_the_legacy_copy_and_a_quarantined_capture() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, _) = forgotten_device(&store);
    let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: None, conversation_days: None };
    let result = store.apply_retention(&policy, 1_000 + 3 * 86_400_000).unwrap();
    assert_eq!(result.capture_items_deleted, 4, "the four captures that have an items row; the leftovers are not counted");
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 0, "no text outlives retention");
    for id in &forgotten {
        assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {id}")), 0);
    }
}

#[test]
fn the_secrets_pass_carries_on_from_the_capture_item_stage_into_items() {
    let store = Store::open_in_memory().unwrap();
    let secret = "key sk-ant-api03-abcdefghijklmnopqrstuvwxyz0123456789ABCDEF here";
    store.insert_capture_item(&new_item(secret, 1)).unwrap().unwrap();
    store
        .conn
        .execute("INSERT INTO kv_meta (key, value) VALUES ('secrets_redact_cursor', 'capture_item:5') ON CONFLICT(key) DO UPDATE SET value = excluded.value", [])
        .unwrap();
    store.conn.execute("DELETE FROM kv_meta WHERE key = 'secrets_redacted_v2'", []).unwrap();
    while store.redact_stored_secrets_batch(10).unwrap() {}
    let text: String = store
        .conn
        .query_row("SELECT body_text FROM items WHERE kind = 'capture'", [], |r| r.get(0))
        .unwrap();
    assert!(!text.contains("sk-ant-api03"), "{text}");
}

#[test]
fn a_legacy_capture_id_resolves_through_the_items_twin() {
    let store = Store::open_in_memory().unwrap();
    let id = store.insert_capture_item(&new_item("needle in a capture", 9)).unwrap().unwrap();
    drop_legacy_copy(&store, id);
    let id_s = id.to_string();
    assert!(store.client_item_exists(None, &id_s).unwrap());
    assert_eq!(store.client_item_label("capture", &id_s).unwrap().as_deref(), Some("Window 9"));
    assert!(store.client_item_find("capture", &id_s, &|t| t.contains("needle").then(|| "found".into())).unwrap().is_some());
    assert_eq!(store.client_capture_app(&id_s).unwrap().as_deref(), Some("com.test.app"));
    assert!(!store.client_item_exists(None, "99999").unwrap());
}

#[test]
fn the_name_scan_lists_a_capture_by_its_legacy_id_and_still_lists_a_leftover() {
    let store = Store::open_in_memory().unwrap();
    let (forgotten, kept) = forgotten_device(&store);
    store.repair_missing_capture_twins().unwrap();
    let confirm = |t: &str| t.contains("capture number");
    let hits = store.name_hits(&["capture".to_string(), "number".to_string()], &confirm).unwrap();
    let mut ids: Vec<i64> = hits.hits.iter().filter(|h| h.kind == "capture").map(|h| h.ref_id).collect();
    ids.sort();
    let mut want: Vec<i64> = kept.iter().chain(forgotten.iter()).copied().collect();
    want.sort();
    assert_eq!(ids, want, "kept captures through items, leftovers through the quarantine list");
}

// ---- Step 3 (perf item 35): once the gate holds, a new capture is an `items` row only ----

#[test]
fn until_the_gate_holds_both_tables_are_written() {
    let store = Store::open_in_memory().unwrap();
    assert!(!store.capture_item_writes_stopped());
    let id = store.insert_capture_item(&new_item("both tables", 1)).unwrap().unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 1);
    assert_eq!(twin_row(&store, id), capture_row(&store, id));
}

#[test]
fn the_gate_is_sticky_and_idempotent() {
    let store = Store::open_in_memory().unwrap();
    store.stop_capture_item_writes().unwrap();
    let first: String =
        store.conn.query_row("SELECT value FROM kv_meta WHERE key = 'capture_item_writes_stopped'", [], |r| r.get(0)).unwrap();
    store.stop_capture_item_writes().unwrap();
    let second: String =
        store.conn.query_row("SELECT value FROM kv_meta WHERE key = 'capture_item_writes_stopped'", [], |r| r.get(0)).unwrap();
    assert_eq!(first, second, "the time it was first set is kept");
    assert!(store.capture_item_writes_stopped());
}

#[test]
fn once_the_gate_holds_a_new_capture_is_items_only_and_every_reader_still_sees_it() {
    let store = Store::open_in_memory().unwrap();
    let before = store.insert_capture_item(&new_item("written before the gate", 1)).unwrap().unwrap();
    store.stop_capture_item_writes().unwrap();
    let a = store.insert_capture_item(&new_item("needle after the gate one", 2)).unwrap().unwrap();
    let b = store.insert_capture_item(&new_item("needle after the gate two", 3)).unwrap().unwrap();

    // Existing rows stay; no new capture_item row; the returned id is the items id.
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 1);
    assert_eq!(count(&store, &format!("SELECT count(*) FROM capture_item WHERE id = {before}")), 1);
    for id in [a, b] {
        let (kind, source_table, local_seq): (String, Option<String>, Option<i64>) = store
            .conn
            .query_row("SELECT kind, source_table, local_seq FROM items WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .unwrap();
        assert_eq!((kind.as_str(), source_table), ("capture", None));
        assert!(local_seq.is_some(), "sequence allocated as before");
    }

    // The old wire format and the items format both carry them, once each.
    let legacy = store.unpushed_rows(DEV, 0).unwrap();
    let legacy_captures = legacy.iter().filter(|r| matches!(r, SyncableRow::CaptureItem { .. })).count();
    assert_eq!(legacy_captures, 3);
    let item_rows = store.unpushed_item_rows(DEV, 0).unwrap();
    assert_eq!(item_rows.len(), 3);

    // Search, the dedupe and the id checks.
    assert_eq!(store.search_keyword("needle", 10).unwrap().len(), 2);
    assert!(store.insert_capture_item(&new_item("needle after the gate two", 3)).unwrap().is_none());
    assert!(store.client_item_exists(None, &format!("i:{a}")).unwrap());

    // Retention removes them from items (nothing is left in capture_item to clear for them).
    let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: None, conversation_days: None };
    assert_eq!(store.apply_retention(&policy, 1_000 + 3 * 86_400_000).unwrap().capture_items_deleted, 3);
    assert_eq!(count(&store, "SELECT count(*) FROM items WHERE kind = 'capture'"), 0);
}

#[test]
fn a_peers_legacy_capture_is_items_only_once_the_gate_holds() {
    let store = Store::open_in_memory().unwrap();
    store.stop_capture_item_writes().unwrap();
    let peer = AppliedCaptureItem {
        ts_unix_ms: 9_000,
        app_bundle_id: "com.test.app".into(),
        window_title: "W".into(),
        url: None,
        text: "from an old peer".into(),
        hash: 55,
        source: Some("ax".into()),
    };
    store.apply_synced_capture_item("dev-peer", 7, &peer).unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM capture_item"), 0);
    let (text, device, seq): (String, String, i64) = store
        .conn
        .query_row("SELECT body_text, device_id, local_seq FROM items WHERE kind = 'capture'", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .unwrap();
    assert_eq!((text.as_str(), device.as_str(), seq), ("from an old peer", "dev-peer", 7));
}

#[test]
fn the_name_scan_lists_a_capture_without_a_legacy_row_by_its_items_id() {
    let store = Store::open_in_memory().unwrap();
    store.stop_capture_item_writes().unwrap();
    let id = store.insert_capture_item(&new_item("Acme contract draft", 4)).unwrap().unwrap();
    let hits = store.name_hits(&["acme".to_string()], &|t: &str| t.to_lowercase().contains("acme")).unwrap();
    let found: Vec<(&str, i64)> = hits.hits.iter().map(|h| (h.kind, h.ref_id)).collect();
    assert_eq!(found, vec![("capture_i", id)]);
    // The review screen's label, excerpt and app grouping read it through the same `i:<id>`.
    let key = format!("i:{id}");
    assert_eq!(store.client_item_label("capture", &key).unwrap().as_deref(), Some("Window 4"));
    assert!(store.client_item_find("capture", &key, &|t| Some(t.to_string())).unwrap().is_some());
    assert_eq!(store.client_capture_app(&key).unwrap().as_deref(), Some("com.test.app"));
}

#[test]
fn a_database_without_the_dedupe_index_gets_it_on_the_next_migrating_open() {
    // The dedupe queries name `idx_items_capture_app_ts` (INDEXED BY), so a store that migrated
    // without it would fail every capture. An open on a stale schema stamp creates it.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.sqlite");
    let models = std::path::PathBuf::from("models");
    {
        let store = Store::open(&path, &models).unwrap();
        store.insert_capture_item(&new_item("before", 1)).unwrap().unwrap();
        store.conn.execute("DROP INDEX idx_items_capture_app_ts", []).unwrap();
        store.conn.pragma_update(None, "user_version", 0).unwrap();
    }
    let store = Store::open(&path, &models).unwrap();
    assert_eq!(count(&store, "SELECT count(*) FROM sqlite_master WHERE name = 'idx_items_capture_app_ts'"), 1);
    assert!(store.insert_capture_item(&new_item("after", 2)).unwrap().is_some());
    assert!(store.insert_capture_item(&new_item("after", 2)).unwrap().is_none());
}
