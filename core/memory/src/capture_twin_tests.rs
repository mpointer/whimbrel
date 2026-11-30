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
    assert!(!store.capture_record_exists("com.test.app", 3, 1_003).unwrap());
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
