//! #1420: edits to a meeting another computer recorded, made on a computer that holds it (a library restored
//! onto a new computer), reach every device, and the newest edit of each field wins.

use crate::content::{ROW_TYPE_MEETING_EDIT, OLD_BUILD_PULLER};
use crate::restore_flush::flush_former_self;
use crate::restore_tests::{open, pull, push, restore_into_new_library, world, World, A, B};
use memory::Store;
use rusqlite::{params, OptionalExtension};
use std::path::Path;

const N: &str = "dev-n";
/// The meeting A recorded in `world()`.
const STANDUP_START: i64 = 10_000;

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

/// The local id of A's standup in this library.
fn standup(path: &Path) -> i64 {
    raw(path)
        .query_row(
            "SELECT id FROM meeting WHERE device_id = ?1 AND start_unix_ms = ?2",
            params![A, STANDUP_START],
            |r| r.get(0),
        )
        .unwrap()
}

fn title(path: &Path) -> String {
    raw(path)
        .query_row(
            "SELECT title FROM meeting WHERE device_id = ?1 AND start_unix_ms = ?2",
            params![A, STANDUP_START],
            |r| r.get(0),
        )
        .unwrap()
}

fn summary(path: &Path) -> Option<String> {
    raw(path)
        .query_row(
            "SELECT summary_tldr FROM meeting WHERE device_id = ?1 AND start_unix_ms = ?2",
            params![A, STANDUP_START],
            |r| r.get(0),
        )
        .optional()
        .unwrap()
        .flatten()
}

fn standups(path: &Path) -> i64 {
    raw(path)
        .query_row(
            "SELECT COUNT(*) FROM meeting WHERE device_id = ?1 AND start_unix_ms = ?2",
            params![A, STANDUP_START],
            |r| r.get(0),
        )
        .unwrap()
}

async fn relay_rows(w: &World, device: &str, row_type: &str) -> i64 {
    let mut rows = w
        .relay
        .query(
            "SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND row_type = ?2 AND local_seq != 0",
            libsql::params![device, row_type],
        )
        .await
        .unwrap();
    rows.next().await.unwrap().unwrap().get(0).unwrap()
}

/// A's library restored onto a new computer N, synced once. A keeps running.
async fn restored_on_a_new_computer(w: &World) -> (Store, std::path::PathBuf) {
    let (n, n_path, _) = restore_into_new_library(w, N);
    flush_former_self(&w.relay, &w.key, &n).await.unwrap();
    push(w, &n, N).await;
    pull(w, &n, N).await;
    (n, n_path)
}

/// Every device sends, then every device pulls.
async fn round(w: &World, n: &Store) {
    push(w, &w.a, A).await;
    push(w, &w.b, B).await;
    push(w, n, N).await;
    pull(w, &w.a, A).await;
    pull(w, &w.b, B).await;
    pull(w, n, N).await;
}

fn b_path(w: &World) -> std::path::PathBuf {
    w.dir.path().join("b.sqlite")
}

/// Each edit gets a later millisecond than the one before it.
fn tick() {
    std::thread::sleep(std::time::Duration::from_millis(3));
}

#[tokio::test]
async fn a_title_edited_on_a_new_computer_reaches_the_old_computer_and_the_others() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    assert!(n.set_meeting_title(standup(&n_path), "Renamed on the new computer").unwrap());
    round(&w, &n).await;
    assert_eq!(title(&w.a_path), "Renamed on the new computer", "on the computer that recorded it");
    assert_eq!(title(&b_path(&w)), "Renamed on the new computer", "on another computer");
    assert_eq!(title(&n_path), "Renamed on the new computer");
    assert_eq!(relay_rows(&w, A, ROW_TYPE_MEETING_EDIT).await, 0, "nothing went up under the old computer's id");
    assert_eq!(standups(&b_path(&w)), 1, "no second copy");
    // A device that reads everything from nothing has it too, whatever order the rows come in.
    let (fresh, fresh_path) = open(w.dir.path(), "fresh.sqlite", "dev-fresh");
    pull(&w, &fresh, "dev-fresh").await;
    assert_eq!(title(&fresh_path), "Renamed on the new computer");
}

#[tokio::test]
async fn the_old_computer_sending_the_meeting_again_keeps_the_edit() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    n.set_meeting_title(standup(&n_path), "Renamed on the new computer").unwrap();
    push(&w, &n, N).await;
    // A changes something else before it has pulled the rename, and sends the whole meeting again.
    let a_standup = standup(&w.a_path);
    w.a.set_keep_media(a_standup, true).unwrap();
    round(&w, &n).await;
    round(&w, &n).await;
    for (who, path) in [("A", w.a_path.clone()), ("B", b_path(&w)), ("N", n_path.clone())] {
        assert_eq!(title(&path), "Renamed on the new computer", "{who}");
    }
}

#[tokio::test]
async fn the_newest_rename_wins_on_every_computer() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    n.set_meeting_title(standup(&n_path), "First, on the new computer").unwrap();
    round(&w, &n).await;
    tick();
    w.a.set_meeting_title(standup(&w.a_path), "Then on the old computer").unwrap();
    round(&w, &n).await;
    for (who, path) in [("A", w.a_path.clone()), ("B", b_path(&w)), ("N", n_path.clone())] {
        assert_eq!(title(&path), "Then on the old computer", "{who}");
    }
    tick();
    n.set_meeting_title(standup(&n_path), "Last, on the new computer").unwrap();
    round(&w, &n).await;
    for (who, path) in [("A", w.a_path.clone()), ("B", b_path(&w)), ("N", n_path.clone())] {
        assert_eq!(title(&path), "Last, on the new computer", "{who}");
    }
}

#[tokio::test]
async fn a_summary_rewritten_on_a_new_computer_reaches_the_others() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    n.update_meeting_summary(standup(&n_path), "Rewritten on the new computer", &["Ship it".into()], &[], &[], "p", "m")
        .unwrap();
    round(&w, &n).await;
    // A re-sends the meeting with its own, older summary: the rewrite stays.
    w.a.set_keep_media(standup(&w.a_path), true).unwrap();
    round(&w, &n).await;
    for (who, path) in [("A", w.a_path.clone()), ("B", b_path(&w)), ("N", n_path.clone())] {
        assert_eq!(summary(&path).as_deref(), Some("Rewritten on the new computer"), "{who}");
    }
    assert_eq!(title(&b_path(&w)), "A standup", "the title was not touched");
}

/// The usual reason to restore onto a new computer: the old one is gone, on an older build, and never comes back.
#[tokio::test]
async fn an_edit_reaches_the_others_while_the_old_computer_is_gone() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    n.set_meeting_title(standup(&n_path), "Renamed on the new computer").unwrap();
    // A never sends or reads again.
    for _ in 0..2 {
        push(&w, &n, N).await;
        push(&w, &w.b, B).await;
        pull(&w, &w.b, B).await;
        pull(&w, &n, N).await;
    }
    assert_eq!(relay_rows(&w, N, ROW_TYPE_MEETING_EDIT).await, 1, "not held");
    assert_eq!(title(&b_path(&w)), "Renamed on the new computer");
}

/// A computer still on an older build skips the edit and moves past it; once it updates, it reads it after all.
#[tokio::test]
async fn a_computer_that_updates_later_still_gets_the_edit() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    // B is on an older build: it read the deletes of its day, and none of this build's.
    raw(&b_path(&w))
        .execute_batch(
            "DELETE FROM kv_meta WHERE key LIKE 'sync_tombstone_catch_up:%'; \
             INSERT OR REPLACE INTO kv_meta (key, value) VALUES ('sync_tombstone_types_caught_up', '1');",
        )
        .unwrap();
    tick();
    n.set_meeting_title(standup(&n_path), "Renamed on the new computer").unwrap();
    push(&w, &n, N).await;
    OLD_BUILD_PULLER.with(|c| c.set(true));
    pull(&w, &w.b, B).await;
    OLD_BUILD_PULLER.with(|c| c.set(false));
    assert_eq!(title(&b_path(&w)), "A standup", "skipped, and the cursor moved past it");
    pull(&w, &w.b, B).await;
    assert_eq!(title(&b_path(&w)), "Renamed on the new computer", "read again once updated");
}

#[tokio::test]
async fn deleting_the_meeting_leaves_no_copy_of_its_edits() {
    let w = world().await;
    let (n, n_path) = restored_on_a_new_computer(&w).await;
    tick();
    n.set_meeting_title(standup(&n_path), "Renamed on the new computer").unwrap();
    round(&w, &n).await;
    let kept = |p: &Path| -> i64 { raw(p).query_row("SELECT COUNT(*) FROM meeting_edit", [], |r| r.get(0)).unwrap() };
    assert_eq!(kept(&b_path(&w)), 1, "the case is not empty");
    w.a.forget_meeting(standup(&w.a_path)).unwrap();
    round(&w, &n).await;
    for (who, path) in [("A", w.a_path.clone()), ("B", b_path(&w)), ("N", n_path.clone())] {
        assert_eq!(standups(&path), 0, "{who}: gone");
        assert_eq!(kept(&path), 0, "{who}: no copy of its title left");
    }
}

/// B was never restored from A: what it writes on A's meeting stays on B, as before.
#[tokio::test]
async fn a_computer_not_restored_from_the_recorder_sends_no_edit() {
    let w = world().await;
    tick();
    w.b.set_meeting_title(standup(&b_path(&w)), "Only on B").unwrap();
    push(&w, &w.b, B).await;
    pull(&w, &w.a, A).await;
    assert_eq!(relay_rows(&w, B, ROW_TYPE_MEETING_EDIT).await, 0);
    assert_eq!(title(&w.a_path), "A standup");
}
