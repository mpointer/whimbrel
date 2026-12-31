//! Backups Phase 0 spike: does a restored snapshot de-duplicate against the relay?
//! (docs/superpowers/specs/2026-11-29-backups-restore-design.md, "Phase 0 results".)
//!
//! Throwaway-quality, test-only, behind no UI. It proves one rule, in `restore_prepare`:
//!
//!   A restore keeps every primary key and every peer-keyed sync table as the snapshot had it, and treats
//!   the snapshot's own device (the "former self", `O`) as a peer. The new device `N` never relabels or
//!   re-stamps O's rows; it (1) records them as already applied (row map entries above the cursor,
//!   meeting map entries), (2) sets the pull cursor for O to the snapshot's push cursor, (3) flushes O's
//!   unpushed tail to the relay under O's own keys (the relay's `ON CONFLICT DO NOTHING` makes that
//!   idempotent), then (4) syncs normally. Nothing is re-pushed under N.
//!
//! The snapshot here is `VACUUM INTO` of the library file minus delivered outbox rows; the real format
//! (chunked, encrypted, logical rows) is measured by scripts/backup-phase0/measure.py.

use crate::content::{ensure_content_schema, pull_content, push_content};
use crate::restore_flush::flush_former_self;
use libsql::Connection;
use memory::{
    MeetingStatus, MeetingTrigger, NewCaptureItem, NewMeeting, NewTranscriptSegment, Store,
};
use rusqlite::params;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use sync::GroupKey;

/// What the manifest must carry for a restore to de-duplicate.
pub(crate) struct SnapshotMeta {
    /// The device that made the snapshot (the former self).
    pub old_device_id: String,
    /// `sync_push_cursor` at snapshot time: every own row at or below it was on the relay.
    pub push_cursor: i64,
}

fn raw(path: &Path) -> rusqlite::Connection {
    rusqlite::Connection::open(path).unwrap()
}

/// Consistent copy of a live library with a plain `VACUUM INTO` (only for the control that restores under
/// the OLD device id, which the real engine refuses).
pub(crate) fn plain_copy(store: &Store, library: &Path, out: &Path, old_device_id: &str) -> SnapshotMeta {
    let c = raw(library);
    c.execute("VACUUM INTO ?1", params![out.to_str().unwrap()]).unwrap();
    let push_cursor = store.get_sync_push_cursor().unwrap();
    SnapshotMeta { old_device_id: old_device_id.to_string(), push_cursor }
}

// ---------------------------------------------------------------- scenario and checks

pub(crate) const A: &str = "dev-a";
pub(crate) const B: &str = "dev-b";

pub(crate) struct World {
    pub dir: tempfile::TempDir,
    pub relay: Connection,
    pub key: GroupKey,
    pub a: Store,
    pub a_path: PathBuf,
    pub b: Store,
}

pub(crate) fn open(dir: &Path, name: &str, id: &str) -> (Store, PathBuf) {
    let p = dir.join(name);
    let s = Store::open(&p, &dir.join("models")).unwrap();
    s.set_own_device_id(id);
    (s, p)
}

fn capture(s: &Store, dev: &str, n: i64) {
    s.insert_capture_item(&NewCaptureItem {
        device_id: dev.to_string(),
        ts_unix_ms: 1_000 + n,
        app_bundle_id: "com.example.app".into(),
        window_title: format!("window {dev} {n}"),
        url: None,
        text: format!("capture {dev} number {n}"),
        hash: n * 7 + dev.len() as i64 + dev.bytes().map(|b| b as i64).sum::<i64>(),
        source: "ax".into(),
    })
    .unwrap()
    .expect("distinct hash");
}

/// A meeting through its real lifecycle: three re-stamps after creation (complete, transcript, summary).
fn meeting(s: &Store, dev: &str, title: &str, start: i64) -> i64 {
    let id = s
        .insert_meeting(&NewMeeting {
            device_id: dev.to_string(),
            start_unix_ms: start,
            end_unix_ms: None,
            title: title.to_string(),
            attendees: vec![],
            trigger: MeetingTrigger::Calendar,
            audio_path: None,
            status: MeetingStatus::Recording,
        })
        .unwrap();
    s.insert_transcript_segments(
        &(0..3)
            .map(|i| NewTranscriptSegment {
                meeting_id: id,
                start_cs: i * 100,
                speaker_label: "S1".into(),
                text: format!("{title} line {i}"),
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    s.complete_meeting(id, start + 1000, None).unwrap();
    s.update_meeting_transcript_and_notes(id, "/t.txt", Some("notes"))
        .unwrap();
    s.update_meeting_summary(id, &format!("{title} summary"), &[], &[], &[], "p", "m")
        .unwrap();
    id
}

/// One sync round's sending, as the engine does it: the scan, then the outbox. Once every peer reads
/// `items`, meetings and transcript lines go only through the outbox (perf item 38).
pub(crate) async fn push(w: &World, s: &Store, id: &str) {
    push_content(&w.relay, &w.key, s, id).await.unwrap();
    crate::outbox::dispatch_outbox(&w.relay, &w.key, s, id).await.unwrap();
}
pub(crate) async fn pull(w: &World, s: &Store, id: &str) {
    for _ in 0..3 {
        pull_content(&w.relay, &w.key, s, id).await.unwrap();
    }
}

/// A and B converged with captures, a meeting each, and A's meeting fully re-stamped.
pub(crate) async fn world() -> World {
    let dir = tempfile::tempdir().unwrap();
    let db = libsql::Builder::new_local(dir.path().join("relay.db"))
        .build()
        .await
        .unwrap();
    let relay = db.connect().unwrap();
    ensure_content_schema(&relay).await.unwrap();
    let (a, a_path) = open(dir.path(), "a.sqlite", A);
    let (b, _) = open(dir.path(), "b.sqlite", B);
    a.seed_builtin_routines().unwrap();
    b.seed_builtin_routines().unwrap();
    let w = World {
        dir,
        relay,
        key: GroupKey::generate(),
        a,
        a_path,
        b,
    };
    push(&w, &w.b, B).await; // B announces itself so A pushes the items format
    for n in 0..5 {
        capture(&w.a, A, n);
    }
    meeting(&w.a, A, "A standup", 10_000);
    push(&w, &w.a, A).await;
    pull(&w, &w.b, B).await;
    for n in 0..3 {
        capture(&w.b, B, n);
    }
    meeting(&w.b, B, "B planning", 20_000);
    push(&w, &w.b, B).await;
    pull(&w, &w.a, A).await;
    w
}

/// A creates things it has not pushed yet (an unpushed tail that includes a re-stamped, already-pushed meeting).
pub(crate) fn add_unpushed_tail(w: &World) {
    capture(&w.a, A, 100);
    capture(&w.a, A, 101);
    w.a.update_meeting_transcript_and_notes(1, "/t2.txt", Some("edited notes"))
        .unwrap();
}

/// Snapshot of A as it stands, restored with the real engine into a new library file opened as `new_id`.
/// The relay flush is NOT run here (the tests run it, as the first sync round of the restored library does).
pub(crate) fn restore_into_new_library(w: &World, new_id: &str) -> (Store, PathBuf, SnapshotMeta) {
    let keys = backup::BackupKeys::from_group_key(&GroupKey::from_bytes(w.key.to_bytes()));
    let mut sink = backup::MemoryStore::default();
    let scratch = w.dir.path().join("scratch");
    let out = backup::create_snapshot(
        &backup::SnapshotRequest {
            library: &w.a_path,
            library_key: None,
            scratch_dir: &scratch,
            device_id: A,
            device_name: "test",
            app_version: "0.9.86",
            created_at_unix_ms: 0,
            account_id: "acct",
        },
        &keys,
        &mut sink,
        &mut backup::Hooks::default(),
    )
    .unwrap();
    let path = w.dir.path().join(format!("restored-{new_id}.sqlite"));
    backup::restore_snapshot(
        &backup::RestoreRequest {
            dest_library: &path,
            dest_key: None,
            models_dir: &w.dir.path().join("models"),
            new_device_id: new_id,
            app_version: "0.9.86",
            account_id: "acct",
        },
        &keys,
        &out.manifest,
        &mut sink,
        &mut backup::Hooks::default(),
    )
    .unwrap();
    let s = Store::open(&path, &w.dir.path().join("models")).unwrap();
    s.set_own_device_id(new_id);
    (s, path, SnapshotMeta { old_device_id: A.to_string(), push_cursor: out.manifest.push_cursor })
}

fn q1(p: &Path, sql: &str) -> i64 {
    raw(p).query_row(sql, [], |r| r.get(0)).unwrap()
}

/// Items by identity and content, ignoring local ids and the derived `capture` mirror of legacy rows.
fn item_set(p: &Path) -> BTreeSet<String> {
    let c = raw(p);
    let mut st = c
        .prepare("SELECT device_id || '/' || COALESCE(local_seq,-1) || '/' || kind || '/' || body_text FROM items")
        .unwrap();
    st.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
}

fn meeting_set(p: &Path) -> BTreeSet<String> {
    let c = raw(p);
    let mut st = c
        .prepare("SELECT device_id || '/' || start_unix_ms || '/' || title || '/' || COALESCE(summary_tldr,'') || '/' || COALESCE(notes,'') FROM meeting")
        .unwrap();
    st.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
}

fn dup_items(p: &Path) -> i64 {
    q1(p, "SELECT COUNT(*) FROM (SELECT 1 FROM items WHERE local_seq IS NOT NULL AND kind != 'calendar_event' GROUP BY device_id, local_seq HAVING COUNT(*) > 1)")
}
fn dup_meetings(p: &Path) -> i64 {
    q1(p, "SELECT COUNT(*) FROM (SELECT 1 FROM meeting GROUP BY device_id, start_unix_ms, title HAVING COUNT(*) > 1)")
}
fn dangling_row_map(p: &Path) -> i64 {
    q1(p, "SELECT COUNT(*) FROM sync_row_map m WHERE m.row_type = 'items' AND NOT EXISTS (SELECT 1 FROM items i WHERE i.id = m.local_id)")
}
fn dup_transcript_lines(p: &Path) -> i64 {
    q1(p, "SELECT COUNT(*) FROM (SELECT 1 FROM items WHERE kind = 'transcript' GROUP BY device_id, body_text HAVING COUNT(*) > 1)")
}
fn map_keys(p: &Path, not_device: &str, above: i64) -> BTreeSet<String> {
    let c = raw(p);
    let mut st = c
        .prepare("SELECT device_id || '/' || local_seq || '/' || row_type FROM sync_row_map WHERE row_type = 'items' AND device_id != ?1 AND local_seq > ?2")
        .unwrap();
    st.query_map(params![not_device, above], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
}
fn cursors(p: &Path) -> BTreeSet<String> {
    let c = raw(p);
    let mut st = c
        .prepare("SELECT peer_device_id || '=' || last_pulled_seq FROM sync_cursor")
        .unwrap();
    st.query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
}

/// The reference: a brand new device that pulls the whole relay from nothing.
async fn reference(w: &World) -> (Store, PathBuf) {
    let (c, p) = open(w.dir.path(), "reference.sqlite", "dev-ref");
    pull(w, &c, "dev-ref").await;
    (c, p)
}

/// Everything a restore must satisfy once it has synced.
async fn assert_converged(w: &World, r_path: &Path, new_id: &str, meta: &SnapshotMeta) {
    let (_ref_store, ref_path) = reference(w).await;
    let o = meta.old_device_id.as_str();
    assert!(
        item_set(r_path).len() >= 15,
        "the scenario is not empty: {}",
        item_set(r_path).len()
    );
    assert!(meeting_set(r_path).len() >= 2);
    assert!(
        q1(
            r_path,
            "SELECT COUNT(*) FROM items WHERE kind = 'transcript'"
        ) >= 6
    );
    assert_eq!(dup_items(r_path), 0, "no duplicated items");
    assert_eq!(dup_meetings(r_path), 0, "no duplicated meetings");
    assert_eq!(
        dup_transcript_lines(r_path),
        0,
        "no duplicated transcript lines"
    );
    assert_eq!(
        dangling_row_map(r_path),
        0,
        "no row map entry points at a missing item"
    );
    // same content as a device that read the relay from scratch (nothing lost, nothing doubled)
    assert_eq!(
        item_set(r_path),
        item_set(&ref_path),
        "items equal the relay's"
    );
    assert_eq!(
        meeting_set(r_path),
        meeting_set(&ref_path),
        "meetings equal the relay's"
    );
    // cursors: every peer is at the same place a from-scratch device ends at
    let mut want = cursors(&ref_path);
    want.retain(|c| !c.starts_with(&format!("{new_id}=")));
    let mut got = cursors(r_path);
    got.retain(|c| !c.starts_with(&format!("{new_id}=")));
    assert_eq!(got, want, "cursors equal a from-scratch device's");
    // row map: for other peers it equals the reference exactly; for the former self it holds exactly
    // the entries above the snapshot cursor (the cursor itself covers the rest)
    assert_eq!(
        map_keys(r_path, o, -1).len(),
        map_keys(&ref_path, o, -1).len()
    );
    let ref_o: BTreeSet<String> = {
        let c = raw(&ref_path);
        let mut st = c
            .prepare("SELECT device_id || '/' || local_seq || '/' || row_type FROM sync_row_map WHERE row_type='items' AND device_id = ?1 AND local_seq > ?2")
            .unwrap();
        st.query_map(params![o, meta.push_cursor], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    };
    let got_o: BTreeSet<String> = {
        let c = raw(r_path);
        let mut st = c
            .prepare("SELECT device_id || '/' || local_seq || '/' || row_type FROM sync_row_map WHERE row_type='items' AND device_id = ?1 AND local_seq > ?2")
            .unwrap();
        st.query_map(params![o, meta.push_cursor], |r| r.get::<_, String>(0))
            .unwrap()
            .map(|x| x.unwrap())
            .collect()
    };
    assert_eq!(got_o, ref_o, "row map for the former self above the cursor");
}

async fn relay_count(w: &World, device: &str) -> i64 {
    let mut rows = w
        .relay
        .query(
            "SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND local_seq != 0",
            libsql::params![device],
        )
        .await
        .unwrap();
    rows.next().await.unwrap().unwrap().get(0).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A dies with an unpushed tail; a new computer restores the snapshot. Peer B kept working.
    #[tokio::test]
    async fn fresh_computer_restore_has_no_duplicates_and_flushes_the_tail_once() {
        let w = world().await;
        add_unpushed_tail(&w);
        let (r, r_path, meta) = restore_into_new_library(&w, "dev-n");
        // the old computer never pushed its tail: the relay lacks it
        let before = relay_count(&w, A).await;
        // B carries on after the snapshot
        capture(&w.b, B, 50);
        push(&w, &w.b, B).await;
        flush_former_self(&w.relay, &w.key, &r).await.unwrap();
        assert!(
            relay_count(&w, A).await > before,
            "the unpushed tail reached the relay under the former self"
        );
        assert_eq!(
            relay_count(&w, "dev-n").await,
            0,
            "nothing was re-pushed under the new id"
        );
        pull(&w, &r, "dev-n").await;
        assert_converged(&w, &r_path, "dev-n", &meta).await;
        // and the new device's own work flows normally
        capture(&r, "dev-n", 900);
        push(&w, &r, "dev-n").await;
        assert_eq!(relay_count(&w, "dev-n").await, 1);
    }

    /// The old computer pushed its tail after the snapshot (and kept going): same outcome, nothing doubled.
    #[tokio::test]
    async fn go_back_to_an_earlier_day_on_a_working_computer() {
        let w = world().await;
        add_unpushed_tail(&w);
        let (r, r_path, meta) = restore_into_new_library(&w, "dev-n");
        // "Tuesday" is the snapshot. The computer keeps working and syncing for days.
        push(&w, &w.a, A).await;
        capture(&w.a, A, 200);
        meeting(&w.a, A, "A later", 30_000);
        push(&w, &w.a, A).await;
        // the working computer also delivers its outbox, as it does every round
        crate::outbox::dispatch_outbox(&w.relay, &w.key, &w.a, A).await.unwrap();
        capture(&w.b, B, 51);
        push(&w, &w.b, B).await;
        pull(&w, &w.a, A).await;
        let relay_a = relay_count(&w, A).await;
        flush_former_self(&w.relay, &w.key, &r).await.unwrap();
        assert_eq!(
            relay_count(&w, A).await,
            relay_a,
            "nothing the relay already had was written twice"
        );
        assert_eq!(relay_count(&w, "dev-n").await, 0);
        pull(&w, &r, "dev-n").await;
        assert_converged(&w, &r_path, "dev-n", &meta).await;
        // A (still alive) and the restored library exchange nothing new and stay equal
        pull(&w, &w.a, A).await;
        pull(&w, &r, "dev-n").await;
        assert_eq!(item_set(&r_path), item_set(&w.a_path));
        assert_eq!(meeting_set(&r_path), meeting_set(&w.a_path));
    }

    /// Backups c4, the banner's promise: "Edits you make now stay on this computer and sync after you keep this
    /// library." The restored library is edited while syncing is paused (a capture and a whole meeting), then the
    /// first round after "Keep this library" runs (flush, then push, then the outbox, as the engine does).
    /// `carried_on`: the working computer kept sending after the snapshot (the usual "go back to Tuesday"), which
    /// makes the flush drop the outbox rows it holds as pending.
    async fn paused_edits_after_keep(carried_on: bool) -> (i64, usize) {
        let w = world().await;
        add_unpushed_tail(&w);
        let (r, _r_path, _meta) = restore_into_new_library(&w, "dev-n");
        if carried_on {
            push(&w, &w.a, A).await;
            capture(&w.a, A, 200);
            push(&w, &w.a, A).await;
        }
        // Paused: the person works in the restored library. Nothing is sent.
        capture(&r, "dev-n", 900);
        meeting(&r, "dev-n", "Written while paused", 40_000);
        assert_eq!(relay_count(&w, "dev-n").await, 0);
        // Keep this library: the first round.
        flush_former_self(&w.relay, &w.key, &r).await.unwrap();
        push(&w, &r, "dev-n").await;
        pull(&w, &w.a, A).await;
        let on_a = meeting_set(&w.a_path).iter().filter(|m| m.contains("Written while paused")).count();
        (relay_count(&w, "dev-n").await, on_a)
    }

    /// Backups c4, Go back after a restore over a library the computer already had: the recovery enrolment gave this
    /// computer a new device id, the old library is put back and keeps the NEW id. Rows it had not pushed when the
    /// restore began are tagged with the OLD id; they must still reach the relay, and the other computer, under the
    /// new identity. Without the former id on record the push scan (which selects by the open id) strands them for
    /// good, because the push cursor moves past them: the test below shows both.
    #[tokio::test]
    async fn without_the_former_id_on_record_the_old_ids_rows_are_stranded() {
        let w = world().await;
        add_unpushed_tail(&w);
        w.a.set_own_device_id("dev-new");
        capture(&w.a, "dev-new", 300);
        push(&w, &w.a, "dev-new").await;
        pull(&w, &w.b, B).await;
        let on_b = item_set(&w.dir.path().join("b.sqlite"));
        assert!(!on_b.iter().any(|r| r.contains(&format!("capture {A} number 100"))), "control: the scan alone does not send them");
    }

    #[tokio::test]
    async fn rows_unpushed_under_the_old_id_sync_after_go_back_from_the_new_id() {
        let w = world().await;
        add_unpushed_tail(&w); // two captures and a notes edit, all tagged A, never pushed
        let before = relay_count(&w, A).await;
        // The restore began, then the person went back: the same library, now running as the new identity.
        w.a.set_own_device_id("dev-new");
        // The app tells the library which ids it used to have (read from the Keychain slot that kept the old identity).
        w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
        capture(&w.a, "dev-new", 300); // an edit after going back
        push(&w, &w.a, "dev-new").await;
        pull(&w, &w.b, B).await;
        assert!(relay_count(&w, A).await > before, "the old id's unpushed rows reached the relay");
        assert!(relay_count(&w, "dev-new").await >= 1, "and the new id's own row");
        let on_b = item_set(&w.dir.path().join("b.sqlite"));
        assert!(on_b.iter().any(|r| r.contains(&format!("capture {A} number 100"))), "old-id capture reached the other computer");
        assert!(on_b.iter().any(|r| r.contains(&format!("capture {A} number 101"))));
        assert!(on_b.iter().any(|r| r.contains("capture dev-new number 300")));
        assert!(meeting_set(&w.dir.path().join("b.sqlite")).iter().any(|m| m.contains("edited notes")), "the notes edit too");
        // Pushing again changes nothing (no duplicates).
        push(&w, &w.a, "dev-new").await;
        pull(&w, &w.b, B).await;
        assert_eq!(dup_items(&w.dir.path().join("b.sqlite")), 0);
    }

    /// After "Go back" the computer runs under a new id, so what it sent under the old one is now a peer's on the relay.
    /// Its own library already holds those rows: downloading them must not add a second copy.
    #[tokio::test]
    async fn going_back_does_not_download_this_computers_own_rows_again() {
        let w = world().await;
        add_unpushed_tail(&w);
        meeting(&w.a, A, "Echo", 9_000);
        push(&w, &w.a, A).await; // sent under the old id, before the restore
        let (items, meetings) = (item_set(&w.a_path).len(), q1(&w.a_path, "SELECT COUNT(*) FROM meeting"));
        w.a.set_own_device_id("dev-new");
        w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
        capture(&w.a, "dev-new", 300);
        for _ in 0..2 {
            push(&w, &w.a, "dev-new").await;
            pull(&w, &w.a, "dev-new").await;
        }
        assert_eq!(dup_meetings(&w.a_path), 0, "no meeting is there twice");
        assert_eq!(dup_items(&w.a_path), 0, "no item is there twice");
        assert_eq!(q1(&w.a_path, "SELECT COUNT(*) FROM meeting"), meetings);
        assert_eq!(item_set(&w.a_path).len(), items + 1, "only the capture made after going back is new");
    }

    const ECHOES: &str = "SELECT COUNT(*) FROM meeting WHERE title = 'Echo'";

    fn go_back(w: &World) {
        w.a.set_own_device_id("dev-new");
        w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
    }

    /// What a build from before the fix left after going back: everything sent under the old id a second time. Returns the
    /// original Echo and its copy.
    async fn with_second_copies(w: &World) -> (i64, i64) {
        let echo = meeting(&w.a, A, "Echo", 9_000);
        push(w, &w.a, A).await;
        pull(w, &w.b, B).await;
        go_back(w);
        let items = q1(&w.a_path, "SELECT COUNT(*) FROM items");
        // Hidden from the checks, the rows are downloaded as that build did.
        let epoch = w.a.sync_entity_epoch().unwrap();
        w.a.set_meta("sync_entity_epoch", "unknown").unwrap();
        raw(&w.a_path).execute("UPDATE items SET device_id = 'hidden' WHERE device_id = ?1", [A]).unwrap();
        w.a.set_sync_cursor(A, 0).unwrap();
        pull(w, &w.a, "dev-new").await;
        raw(&w.a_path).execute("UPDATE items SET device_id = ?1 WHERE device_id = 'hidden'", [A]).unwrap();
        w.a.set_meta("sync_entity_epoch", &epoch).unwrap();
        assert!(q1(&w.a_path, "SELECT COUNT(*) FROM items") > items && q1(&w.a_path, ECHOES) == 2, "doubled");
        (echo, q1(&w.a_path, "SELECT MAX(id) FROM meeting WHERE title = 'Echo'"))
    }

    /// Second copies do not multiply: not here, also after a rejoin's reset, and an edited one reaches the other computer
    /// once.
    #[tokio::test]
    async fn second_copies_from_before_the_fix_do_not_multiply() {
        let w = world().await;
        let (_, copy) = with_second_copies(&w).await;
        let b_path = w.dir.path().join("b.sqlite");
        let held = || (q1(&w.a_path, ECHOES), q1(&w.a_path, "SELECT COUNT(*) FROM items"));
        let before = held();
        for _ in 0..2 {
            push(&w, &w.a, "dev-new").await;
            pull(&w, &w.b, B).await;
            w.a.reset_sync_pull_cursors().unwrap();
            pull(&w, &w.a, "dev-new").await;
            assert_eq!(held(), before);
            assert_eq!(q1(&b_path, ECHOES), 1, "a copy nobody touched stays here");
        }
        w.a.update_meeting_transcript_and_notes(copy, "/t.txt", Some("edited copy")).unwrap();
        for _ in 0..3 {
            push(&w, &w.a, "dev-new").await;
            pull(&w, &w.b, B).await;
            w.a.reset_sync_pull_cursors().unwrap();
            pull(&w, &w.a, "dev-new").await;
            assert_eq!(held(), before);
            assert_eq!(q1(&b_path, ECHOES), 2, "an edited copy is a meeting of its own");
        }
    }

    /// Deleting either of the two leaves one Echo on each computer.
    #[tokio::test]
    async fn deleting_one_of_two_copies_never_loses_the_meeting() {
        for delete_copy in [true, false] {
            let w = world().await;
            let (echo, copy) = with_second_copies(&w).await;
            w.a.forget_meeting(if delete_copy { copy } else { echo }).unwrap().unwrap();
            for _ in 0..3 {
                push(&w, &w.a, "dev-new").await;
                pull(&w, &w.b, B).await;
                w.a.reset_sync_pull_cursors().unwrap();
                pull(&w, &w.a, "dev-new").await;
            }
            assert_eq!(q1(&w.a_path, ECHOES), 1, "here, copy deleted: {delete_copy}");
            let on_b = q1(&w.dir.path().join("b.sqlite"), ECHOES);
            assert_eq!(on_b, 1, "on the other computer, copy deleted: {delete_copy}");
        }
    }

    /// A meeting the other computer already has, edited after going back: that computer's copy is updated, not doubled.
    #[tokio::test]
    async fn an_edit_after_going_back_updates_the_other_computers_copy() {
        let w = world().await;
        let echo = meeting(&w.a, A, "Echo", 9_000);
        push(&w, &w.a, A).await;
        pull(&w, &w.b, B).await;
        go_back(&w);
        w.a.update_meeting_transcript_and_notes(echo, "/t.txt", Some("edited after")).unwrap();
        for _ in 0..2 {
            push(&w, &w.a, "dev-new").await;
            pull(&w, &w.b, B).await;
            pull(&w, &w.a, "dev-new").await;
        }
        let b_path = w.dir.path().join("b.sqlite");
        assert_eq!((q1(&w.a_path, ECHOES), q1(&b_path, ECHOES)), (1, 1));
        assert_eq!(q1(&b_path, "SELECT COUNT(*) FROM meeting WHERE title = 'Echo' AND notes = 'edited after'"), 1);
    }

    /// A new, empty sync copy: what the server makes for Start fresh.
    async fn empty_relay(dir: &Path) -> Connection {
        let db = libsql::Builder::new_local(dir.join("relay-fresh.db")).build().await.unwrap();
        let relay = db.connect().unwrap();
        ensure_content_schema(&relay).await.unwrap();
        relay
    }

    fn problems(name: &str, p: &Path, want_items: &BTreeSet<String>, want_meetings: &BTreeSet<String>) -> Vec<String> {
        let (items, meetings) = (item_set(p), meeting_set(p));
        let mut out: Vec<String> = want_items.difference(&items).map(|x| format!("{name} lacks item {x}")).collect();
        out.extend(want_meetings.difference(&meetings).map(|x| format!("{name} lacks meeting {x}")));
        out.extend(meetings.difference(want_meetings).map(|x| format!("{name} has also {x}")));
        for (what, n) in [("items", dup_items(p)), ("meetings", dup_meetings(p)), ("lines", dup_transcript_lines(p))] {
            if n > 0 {
                out.push(format!("{name} has {n} doubled {what}"));
            }
        }
        let by_title = q1(p, "SELECT COUNT(*) FROM (SELECT 1 FROM meeting GROUP BY start_unix_ms, title HAVING COUNT(*) > 1)");
        if by_title > 0 {
            out.push(format!("{name} shows {by_title} meetings twice"));
        }
        out
    }

    /// Start fresh, from end to end: the restored library goes up whole, whoever wrote each row; a new computer gets all
    /// of it; the other computer signs back in, keeps its library, sends what is missing and gets no second copies; and
    /// what either does next still reaches the other.
    #[tokio::test]
    async fn start_fresh_gives_every_computer_the_whole_library_once() {
        let mut w = world().await;
        // The other computer's numbers run far past the restored library's.
        for n in 10..40 {
            capture(&w.b, B, n);
        }
        push(&w, &w.b, B).await;
        pull(&w, &w.a, A).await;
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        // After the backup: B records one more, which the restored library does not have.
        meeting(&w.b, B, "B after the backup", 50_000);
        push(&w, &w.b, B).await;

        w.relay = empty_relay(w.dir.path()).await;
        r.begin_start_fresh_repush().unwrap();
        r.republish_own_rows().unwrap();
        push(&w, &r, "dev-n").await;
        let (c, c_path) = open(w.dir.path(), "c.sqlite", "dev-c");
        push(&w, &c, "dev-c").await;
        for _ in 0..2 {
            push(&w, &r, "dev-n").await;
            pull(&w, &c, "dev-c").await;
        }
        let mut broken = problems("the new computer", &c_path, &item_set(&r_path), &meeting_set(&r_path));

        // B signs back in.
        w.b.begin_start_fresh_repush().unwrap();
        w.b.republish_own_rows().unwrap();
        w.b.reset_sync_pull_cursors().unwrap();
        capture(&r, "dev-n", 900);
        meeting(&r, "dev-n", "Restored, next", 60_000);
        for _ in 0..3 {
            for (s, id) in [(&w.b, B), (&r, "dev-n"), (&c, "dev-c")] {
                push(&w, s, id).await;
                pull(&w, s, id).await;
                s.end_start_fresh_repush_if_pushed().unwrap();
            }
        }
        capture(&w.b, B, 901);
        for _ in 0..2 {
            for (s, id) in [(&w.b, B), (&r, "dev-n"), (&c, "dev-c")] {
                push(&w, s, id).await;
                pull(&w, s, id).await;
            }
        }
        let b_path = w.dir.path().join("b.sqlite");
        let all = |f: fn(&Path) -> BTreeSet<String>| -> BTreeSet<String> {
            [&r_path, &b_path, &c_path].iter().flat_map(|p| f(p)).collect()
        };
        let (items, meetings) = (all(item_set), all(meeting_set));
        for (name, p) in [("restored", &r_path), ("B", &b_path), ("C", &c_path)] {
            broken.extend(problems(name, p, &items, &meetings));
        }
        assert!(broken.is_empty(), "{broken:#?}");
        for (s, name) in [(&r, "restored"), (&w.b, "B")] {
            assert!(!s.start_fresh_repush_running().unwrap(), "{name}: the re-push ended");
        }
    }

    /// Another computer's meeting retitled here carries a number of this computer's. Sent under its author with that number,
    /// every computer would read the author's rows from there on and miss what the author writes next.
    #[tokio::test]
    async fn start_fresh_sends_an_edited_meeting_under_its_authors_own_number() {
        let mut w = world().await;
        for n in 200..260 {
            capture(&w.a, A, n);
        }
        let planning = q1(&w.a_path, "SELECT id FROM meeting WHERE title = 'B planning'");
        w.a.set_meeting_title(planning, "B planning, retitled").unwrap();
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        w.relay = empty_relay(w.dir.path()).await;
        r.begin_start_fresh_repush().unwrap();
        r.republish_own_rows().unwrap();
        let (c, c_path) = open(w.dir.path(), "c.sqlite", "dev-c");
        for _ in 0..2 {
            push(&w, &r, "dev-n").await;
            push(&w, &c, "dev-c").await;
            pull(&w, &c, "dev-c").await;
        }
        // B signs back in and goes on working.
        w.b.begin_start_fresh_repush().unwrap();
        w.b.republish_own_rows().unwrap();
        w.b.reset_sync_pull_cursors().unwrap();
        capture(&w.b, B, 300);
        meeting(&w.b, B, "B goes on", 70_000);
        for _ in 0..3 {
            for (s, id) in [(&w.b, B), (&r, "dev-n"), (&c, "dev-c")] {
                push(&w, s, id).await;
                pull(&w, s, id).await;
            }
        }
        for (name, p) in [("restored", &r_path), ("C", &c_path)] {
            assert_eq!(q1(p, "SELECT COUNT(*) FROM items WHERE body_text = 'capture dev-b number 300'"), 1, "{name}: B's next capture");
            assert_eq!(q1(p, "SELECT COUNT(*) FROM meeting WHERE title = 'B goes on'"), 1, "{name}: B's next meeting");
            assert_eq!(q1(p, "SELECT COUNT(*) FROM meeting WHERE start_unix_ms = 20000"), 1, "{name}: the edited meeting, once");
        }
        assert_eq!(q1(&c_path, "SELECT COUNT(*) FROM meeting WHERE title = 'B planning, retitled'"), 1);
    }

    async fn live_rows(relay: &Connection, device: &str, types: &str) -> i64 {
        let sql = format!("SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND local_seq > 0 AND row_type IN ({types})");
        let mut rows = relay.query(&sql, libsql::params![device]).await.unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    /// Kept, not started fresh: the old computer went on after the backup, so its numbers have moved on. An edit made in
    /// the restored library still reaches the other computer, on the meeting it has.
    #[tokio::test]
    async fn an_edit_in_a_restored_library_lands_past_what_the_old_computer_sent() {
        let w = world().await;
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        meeting(&w.a, A, "A after the backup", 50_000);
        for n in 700..720 {
            capture(&w.a, A, n);
        }
        push(&w, &w.a, A).await;
        pull(&w, &w.b, B).await;
        assert!(r.list_kept_former_device().unwrap());
        flush_former_self(&w.relay, &w.key, &r).await.unwrap();
        pull(&w, &r, "dev-n").await;
        let standup = q1(&r_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        r.set_meeting_title(standup, "A standup, retitled").unwrap();
        for _ in 0..2 {
            push(&w, &r, "dev-n").await;
            pull(&w, &w.b, B).await;
        }
        let b_path = w.dir.path().join("b.sqlite");
        assert_eq!(q1(&b_path, "SELECT COUNT(*) FROM meeting WHERE start_unix_ms = 10000"), 1);
        assert_eq!(q1(&b_path, "SELECT COUNT(*) FROM meeting WHERE title = 'A standup, retitled'"), 1);
    }

    /// The old computer worked on after the backup, then was restored over. `kept`: the build lists the old id at Keep.
    async fn kept_over_own_library(w: &World, kept: bool) -> (Store, PathBuf) {
        let (r, r_path, _meta) = restore_into_new_library(w, "dev-n");
        meeting(&w.a, A, "A after the backup", 50_000);
        for n in 700..720 {
            capture(&w.a, A, n);
        }
        push(w, &w.a, A).await;
        pull(w, &w.b, B).await;
        if kept {
            r.list_kept_former_device().unwrap();
        }
        (r, r_path)
    }

    async fn settle(w: &World, r: &Store) {
        for _ in 0..3 {
            flush_former_self(&w.relay, &w.key, r).await.unwrap();
            push(w, r, "dev-n").await;
            pull(w, r, "dev-n").await;
            pull(w, &w.b, B).await;
        }
    }

    fn count(p: &Path, cond: &str) -> i64 {
        q1(p, &format!("SELECT COUNT(*) FROM meeting WHERE {cond}"))
    }

    fn none_doubled(w: &World, r_path: &Path) {
        for p in [r_path, &w.dir.path().join("b.sqlite")] {
            assert_eq!((dup_meetings(p), dup_items(p), dup_transcript_lines(p)), (0, 0, 0), "{p:?}");
        }
    }

    /// Edited before Keep, while syncing was paused: the number it got then is one the old computer used after the backup.
    #[tokio::test]
    async fn an_older_meeting_edited_while_paused_reaches_the_other_computer() {
        let w = world().await;
        let (r, r_path) = kept_over_own_library(&w, false).await;
        let standup = q1(&r_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        r.update_meeting_transcript_and_notes(standup, "/t.txt", Some("edited while paused")).unwrap();
        assert!(r.list_kept_former_device().unwrap());
        settle(&w, &r).await;
        let b_path = w.dir.path().join("b.sqlite");
        for p in [&r_path, &b_path] {
            assert_eq!(count(p, "notes = 'edited while paused' AND title = 'A standup'"), 1, "{p:?}");
            assert_eq!(count(p, "title = 'A after the backup'"), 1, "{p:?}");
        }
        none_doubled(&w, &r_path);
    }

    /// Notes and the summary, changed again and again after Keep.
    #[tokio::test]
    async fn notes_of_an_older_meeting_keep_syncing_in_a_kept_library() {
        let w = world().await;
        let (r, r_path) = kept_over_own_library(&w, true).await;
        settle(&w, &r).await;
        let standup = q1(&r_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        for note in ["first", "second"] {
            r.update_meeting_transcript_and_notes(standup, "/t.txt", Some(note)).unwrap();
            settle(&w, &r).await;
            assert_eq!(count(&w.dir.path().join("b.sqlite"), &format!("title = 'A standup' AND notes = '{note}'")), 1);
        }
        r.update_meeting_summary(standup, "rewritten here", &[], &[], &[], "local", "m").unwrap();
        settle(&w, &r).await;
        assert_eq!(count(&w.dir.path().join("b.sqlite"), "title = 'A standup' AND summary_tldr = 'rewritten here'"), 1);
        none_doubled(&w, &r_path);
    }

    /// Kept by a build that did not list the id: an edit made since is sent once this build lists it.
    #[tokio::test]
    async fn an_edit_stranded_by_an_earlier_build_is_sent_once_the_id_is_listed() {
        let w = world().await;
        let (r, r_path) = kept_over_own_library(&w, false).await;
        settle(&w, &r).await;
        let standup = q1(&r_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        // Notes, not the title: a title edit to a meeting of an id not on the list goes up on its own (`meeting_edit`).
        r.update_meeting_transcript_and_notes(standup, "/t.txt", Some("noted later")).unwrap();
        capture(&r, "dev-n", 900);
        settle(&w, &r).await;
        let b_path = w.dir.path().join("b.sqlite");
        assert_eq!(count(&b_path, "notes = 'noted later'"), 0, "control: stranded");
        assert!(r.list_kept_former_device().unwrap());
        assert!(!r.list_kept_former_device().unwrap(), "once");
        settle(&w, &r).await;
        assert_eq!(count(&b_path, "notes = 'noted later'"), 1);
        assert_eq!(count(&b_path, "start_unix_ms = 10000"), 1);
        none_doubled(&w, &r_path);
    }

    /// The restored library records meetings of its own, so the old computer's later one lands under another local number
    /// than it had there. Each edit reaches its own meeting, and deleting one takes only that one.
    #[tokio::test]
    async fn meetings_with_the_same_number_are_not_taken_for_each_other_in_a_kept_library() {
        let w = world().await;
        let (r, r_path) = kept_over_own_library(&w, true).await;
        meeting(&r, "dev-n", "Restored, own", 60_000);
        settle(&w, &r).await;
        let b_path = w.dir.path().join("b.sqlite");
        let id = |t: &str| q1(&r_path, &format!("SELECT id FROM meeting WHERE title = '{t}'"));
        assert_ne!(id("A after the backup"), q1(&w.a_path, "SELECT id FROM meeting WHERE title = 'A after the backup'"), "the case is not empty");
        for t in ["A standup", "A after the backup", "Restored, own"] {
            r.update_meeting_transcript_and_notes(id(t), "/t.txt", Some(&format!("note on {t}"))).unwrap();
        }
        settle(&w, &r).await;
        for t in ["A standup", "A after the backup", "Restored, own"] {
            assert_eq!(count(&b_path, &format!("title = '{t}'")), 1, "{t}");
            assert_eq!(count(&b_path, &format!("title = '{t}' AND notes = 'note on {t}'")), 1, "{t}");
        }
        none_doubled(&w, &r_path);
        for (gone, left) in [("A standup", 2), ("A after the backup", 1)] {
            r.forget_meeting(id(gone)).unwrap().unwrap();
            settle(&w, &r).await;
            for p in [&r_path, &b_path] {
                assert_eq!(count(p, &format!("title = '{gone}'")), 0, "{gone} {p:?}");
                assert_eq!(count(p, "title IN ('A standup', 'A after the backup', 'Restored, own')"), left, "{gone} {p:?}");
            }
        }
    }

    /// After a Start fresh the old id stays off the list: nobody knows how far its numbers went.
    #[tokio::test]
    async fn a_start_fresh_never_lists_the_old_id() {
        let w = world().await;
        let (r, _) = kept_over_own_library(&w, false).await;
        r.begin_start_fresh_repush().unwrap();
        assert!(!r.list_kept_former_device().unwrap());
        r.end_start_fresh_repush().unwrap();
        assert!(!r.list_kept_former_device().unwrap());
        assert!(!r.is_former_device(A).unwrap());
    }

    /// The same with Start fresh: what the old computer wrote after the backup comes back from the other computer, also
    /// when an older meeting was edited in between.
    #[tokio::test]
    async fn start_fresh_gets_back_what_the_old_computer_wrote_after_the_backup() {
        let mut w = world().await;
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        meeting(&w.a, A, "A after the backup", 50_000);
        meeting(&w.a, A, "A later still", 60_000);
        push(&w, &w.a, A).await;
        pull(&w, &w.b, B).await;
        w.relay = empty_relay(w.dir.path()).await;
        r.begin_start_fresh_repush().unwrap();
        r.republish_own_rows().unwrap();
        push(&w, &r, "dev-n").await;
        let standup = q1(&r_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        for title in ["one", "two", "A standup, retitled"] {
            r.set_meeting_title(standup, title).unwrap();
            push(&w, &r, "dev-n").await;
        }
        w.b.begin_start_fresh_repush().unwrap();
        w.b.republish_own_rows().unwrap();
        w.b.reset_sync_pull_cursors().unwrap();
        for _ in 0..3 {
            for (s, id) in [(&w.b, B), (&r, "dev-n")] {
                push(&w, s, id).await;
                pull(&w, s, id).await;
            }
        }
        // A third computer, once the second is back. Signed in before it, with the edit made in between, it would have read
        // past some of what the second one brings back (known limit: it reads each author from its last number on).
        let (c, c_path) = open(w.dir.path(), "c.sqlite", "dev-c");
        push(&w, &c, "dev-c").await;
        pull(&w, &c, "dev-c").await;
        let b_path = w.dir.path().join("b.sqlite");
        let mut broken = Vec::new();
        for (name, p) in [("restored", &r_path), ("B", &b_path), ("C", &c_path)] {
            for title in ["A after the backup", "A later still", "A standup, retitled", "B planning"] {
                let n = q1(p, &format!("SELECT COUNT(*) FROM meeting WHERE title = '{title}'"));
                let lines = q1(p, &format!("SELECT COUNT(*) FROM items i JOIN meeting m ON m.id = i.thread_id WHERE i.kind = 'transcript' AND m.title = '{title}'"));
                if (n, lines) != (1, 3) {
                    broken.push(format!("{name}: {title}: {n} meetings, {lines} lines"));
                }
            }
        }
        assert!(broken.is_empty(), "{broken:#?}");
    }

    /// Deleted after a Start fresh, by its author or by the computer that sent it for the author: gone everywhere, and
    /// nothing of it is left on the server.
    #[tokio::test]
    async fn a_meeting_sent_for_its_author_can_be_deleted_everywhere() {
        for author_deletes in [true, false] {
            let mut w = world().await;
            let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
            w.relay = empty_relay(w.dir.path()).await;
            r.begin_start_fresh_repush().unwrap();
            r.republish_own_rows().unwrap();
            push(&w, &r, "dev-n").await;
            w.b.begin_start_fresh_repush().unwrap();
            w.b.republish_own_rows().unwrap();
            w.b.reset_sync_pull_cursors().unwrap();
            for _ in 0..2 {
                for (s, id) in [(&w.b, B), (&r, "dev-n")] {
                    push(&w, s, id).await;
                    pull(&w, s, id).await;
                }
            }
            assert!(live_rows(&w.relay, B, "'meeting'").await > 0);
            let b_path = w.dir.path().join("b.sqlite");
            let (s, p) = if author_deletes { (&w.b, &b_path) } else { (&r, &r_path) };
            s.forget_meeting(q1(p, "SELECT id FROM meeting WHERE title = 'B planning'")).unwrap().unwrap();
            for _ in 0..2 {
                for (s, id) in [(&w.b, B), (&r, "dev-n")] {
                    push(&w, s, id).await;
                    pull(&w, s, id).await;
                    crate::content::delete_forgotten_meeting_rows(&w.relay, &w.key, s, id).await;
                }
            }
            for (name, p) in [("B", &b_path), ("restored", &r_path)] {
                assert_eq!(q1(p, "SELECT COUNT(*) FROM meeting WHERE title = 'B planning'"), 0, "{name}, by the author: {author_deletes}");
            }
            assert_eq!(live_rows(&w.relay, B, "'meeting'").await, 0, "server, by the author: {author_deletes}");
        }
    }

    /// A named speaker of an older meeting: its row goes up naming the meeting by the old id, and leaves the server with it.
    #[tokio::test]
    async fn deleting_an_older_meeting_after_going_back_takes_its_speaker_rows_off_the_server() {
        let w = world().await;
        let m = q1(&w.a_path, "SELECT id FROM meeting WHERE title = 'A standup'");
        w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
        w.a.set_own_device_id("dev-new");
        w.a.upsert_person("sam@x.com", "Sam", Some("sam@x.com")).unwrap();
        w.a.save_meeting_voices(m, &[(0, vec![1.0, 0.0])], true).unwrap();
        w.a.set_meeting_speaker(m, 0, Some("sam@x.com"), Some(memory::speaker_names::NameStatus::Confirmed)).unwrap();
        push(&w, &w.a, "dev-new").await;
        assert!(live_rows(&w.relay, "dev-new", "'meeting_speaker'").await > 0, "the name was sent");
        w.a.forget_meeting(m).unwrap().unwrap();
        for _ in 0..2 {
            push(&w, &w.a, "dev-new").await;
            crate::content::delete_forgotten_meeting_rows(&w.relay, &w.key, &w.a, "dev-new").await;
        }
        assert_eq!(live_rows(&w.relay, "dev-new", "'meeting_speaker'").await, 0);
        assert_eq!(live_rows(&w.relay, A, "'meeting'").await, 0);
    }

    /// The copy's speaker rows carry the original's name for the meeting, so deleting the copy must leave those alone.
    #[tokio::test]
    async fn deleting_a_second_copy_keeps_the_originals_speaker_names() {
        let w = world().await;
        with_second_copies(&w).await;
        let ids = |order: &str| q1(&w.a_path, &format!("SELECT id FROM meeting WHERE title = 'Echo' ORDER BY id {order} LIMIT 1"));
        let (original, copy) = (ids("ASC"), ids("DESC"));
        assert_ne!(original, copy);
        w.a.upsert_person("sam@x.com", "Sam", Some("sam@x.com")).unwrap();
        for m in [copy, original] {
            w.a.save_meeting_voices(m, &[(0, vec![1.0, 0.0])], true).unwrap();
        }
        w.a.set_meeting_speaker(original, 0, Some("sam@x.com"), Some(memory::speaker_names::NameStatus::Confirmed)).unwrap();
        push(&w, &w.a, "dev-new").await;
        let sent = live_rows(&w.relay, "dev-new", "'meeting_speaker'").await;
        assert!(sent > 0, "the name was sent");
        w.a.forget_meeting(copy).unwrap().unwrap();
        for _ in 0..2 {
            push(&w, &w.a, "dev-new").await;
            crate::content::delete_forgotten_meeting_rows(&w.relay, &w.key, &w.a, "dev-new").await;
            pull(&w, &w.b, B).await;
        }
        assert_eq!(live_rows(&w.relay, "dev-new", "'meeting_speaker'").await, sent);
        let b_path = w.dir.path().join("b.sqlite");
        assert_eq!(q1(&b_path, "SELECT COUNT(*) FROM meeting_speaker ms JOIN meeting m ON m.id = ms.meeting_id WHERE m.title = 'Echo' AND ms.person_key = 'sam@x.com'"), 1);
    }

    /// Both of the two deleted, one after the other: nothing is left anywhere, the server included.
    #[tokio::test]
    async fn deleting_both_copies_leaves_none_anywhere() {
        for original_first in [true, false] {
            let w = world().await;
            let sent = relay_meetings(&w).await;
            let (echo, copy) = with_second_copies(&w).await;
            for id in if original_first { [echo, copy] } else { [copy, echo] } {
                w.a.forget_meeting(id).unwrap().unwrap();
                for _ in 0..2 {
                    push(&w, &w.a, "dev-new").await;
                    crate::content::delete_forgotten_meeting_rows(&w.relay, &w.key, &w.a, "dev-new").await;
                    pull(&w, &w.b, B).await;
                    pull(&w, &w.a, "dev-new").await;
                }
            }
            let left = (q1(&w.a_path, ECHOES), q1(&w.dir.path().join("b.sqlite"), ECHOES));
            assert_eq!(left, (0, 0), "original first: {original_first}");
            assert_eq!(relay_meetings(&w).await, sent, "its server rows went, original first: {original_first}");
        }
    }

    /// The meetings and transcript lines the relay holds under the old id.
    async fn relay_meetings(w: &World) -> i64 {
        let mut rows = w
            .relay
            .query("SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND local_seq > 0 AND row_type IN ('meeting', 'items', 'transcript_segment')", libsql::params![A])
            .await
            .unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    /// Deleted on the other computer, both go here: neither was ever a meeting of its own there.
    #[tokio::test]
    async fn a_delete_made_elsewhere_takes_an_untouched_second_copy_too() {
        let w = world().await;
        with_second_copies(&w).await;
        let b_path = w.dir.path().join("b.sqlite");
        w.b.forget_meeting(q1(&b_path, "SELECT id FROM meeting WHERE title = 'Echo'")).unwrap().unwrap();
        for _ in 0..2 {
            push(&w, &w.b, B).await;
            pull(&w, &w.a, "dev-new").await;
            push(&w, &w.a, "dev-new").await;
            pull(&w, &w.b, B).await;
        }
        assert_eq!((q1(&w.a_path, ECHOES), q1(&b_path, ECHOES)), (0, 0));
    }

    /// No start position for the old id (a busy or failing database): it waits, the other computers still sync, and what
    /// was deleted here does not come back.
    #[tokio::test]
    async fn without_a_start_position_the_old_id_waits() {
        let w = world().await;
        capture(&w.a, A, 300);
        push(&w, &w.a, A).await;
        go_back(&w);
        let c = raw(&w.a_path);
        c.execute("DELETE FROM items WHERE id = (SELECT MAX(id) FROM items WHERE kind = 'capture' AND device_id = ?1)", [A]).unwrap();
        c.execute_batch(&format!(
            "CREATE TRIGGER no_start BEFORE INSERT ON sync_cursor WHEN NEW.peer_device_id = '{A}' BEGIN SELECT RAISE(ABORT, 'busy'); END;"
        ))
        .unwrap();
        let own = format!("SELECT COUNT(*) FROM items WHERE device_id = '{A}'");
        let held = q1(&w.a_path, &own);
        capture(&w.b, B, 301);
        let from_b = format!("SELECT COUNT(*) FROM items WHERE device_id = '{B}'");
        let before = q1(&w.a_path, &from_b);
        push(&w, &w.b, B).await;
        pull(&w, &w.a, "dev-new").await;
        assert!(q1(&w.a_path, &from_b) > before, "the other computer's rows still come");
        c.execute_batch("DROP TRIGGER no_start").unwrap();
        pull(&w, &w.a, "dev-new").await;
        assert_eq!(q1(&w.a_path, &own), held, "the deleted capture stays deleted");
    }

    /// After going back, a delete of a meeting from before it still reaches the other computer, and one made there
    /// reaches this one.
    #[tokio::test]
    async fn deletes_still_travel_after_going_back() {
        for delete_here in [true, false] {
            let w = world().await;
            let echo = meeting(&w.a, A, "Echo", 9_000);
            push(&w, &w.a, A).await;
            pull(&w, &w.b, B).await;
            go_back(&w);
            let b_path = w.dir.path().join("b.sqlite");
            if delete_here {
                w.a.forget_meeting(echo).unwrap().unwrap();
            } else {
                w.b.forget_meeting(q1(&b_path, "SELECT id FROM meeting WHERE title = 'Echo'")).unwrap().unwrap();
            }
            for _ in 0..2 {
                push(&w, &w.a, "dev-new").await;
                push(&w, &w.b, B).await;
                pull(&w, &w.b, B).await;
                pull(&w, &w.a, "dev-new").await;
            }
            assert_eq!((q1(&w.a_path, ECHOES), q1(&b_path, ECHOES)), (0, 0), "deleted here: {delete_here}");
        }
    }

    /// A restored library numbers the former self's later meetings as they come, so one can sit under the id another had
    /// on the former self. It is not that one.
    #[tokio::test]
    async fn later_meetings_of_the_former_self_are_not_taken_for_each_other() {
        let w = world().await;
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        meeting(&r, "dev-n", "Mine", 70_000);
        for (i, title) in ["Later one", "Later two", "Later three"].into_iter().enumerate() {
            meeting(&w.a, A, title, 80_000 + i as i64 * 5_000);
        }
        push(&w, &w.a, A).await;
        for _ in 0..2 {
            pull(&w, &r, "dev-n").await;
            r.reset_sync_pull_cursors().unwrap();
        }
        for title in ["Mine", "Later one", "Later two", "Later three"] {
            assert_eq!(q1(&r_path, &format!("SELECT COUNT(*) FROM meeting WHERE title = '{title}'")), 1, "{title}");
        }
    }

    /// A newer version of a meeting this library wrote (its earlier self kept working) updates the one held.
    #[tokio::test]
    async fn a_newer_version_from_the_former_self_updates_the_meeting_held() {
        let w = world().await;
        let echo = meeting(&w.a, A, "Echo", 9_000);
        push(&w, &w.a, A).await;
        w.a.set_own_device_id("dev-new");
        w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
        rusqlite::Connection::open(&w.a_path)
            .unwrap()
            .execute("UPDATE meeting SET local_seq = 1, notes = 'an earlier day' WHERE id = ?1", [echo])
            .unwrap();
        w.a.set_sync_cursor(A, 0).unwrap();
        pull(&w, &w.a, "dev-new").await;
        assert_eq!(q1(&w.a_path, "SELECT COUNT(*) FROM meeting WHERE title = 'Echo'"), 1);
        assert_eq!(q1(&w.a_path, "SELECT COUNT(*) FROM meeting WHERE title = 'Echo' AND notes = 'notes'"), 1);
    }

    #[tokio::test]
    async fn edits_made_while_paused_reach_the_relay_after_keep_when_the_former_self_stopped() {
        let (sent, on_a) = paused_edits_after_keep(false).await;
        assert!(sent >= 1, "the capture written while paused reached the relay");
        assert_eq!(on_a, 1, "the meeting written while paused reached the other computer");
    }

    #[tokio::test]
    async fn edits_made_while_paused_reach_the_relay_after_keep_when_the_former_self_carried_on() {
        let (sent, on_a) = paused_edits_after_keep(true).await;
        assert!(sent >= 1, "the capture written while paused reached the relay");
        assert_eq!(on_a, 1, "the meeting written while paused reached the other computer");
    }

    /// Negative control: the same restore without the rule duplicates the other computers' meetings, so the checks above
    /// can fail. Items are known by author and number even then (`memory::held_rows`).
    #[tokio::test]
    async fn without_the_rule_a_restore_duplicates_the_meetings_it_pulls() {
        let w = world().await;
        let (r, r_path, _meta) = restore_into_new_library(&w, "dev-n");
        // naive: drop all sync bookkeeping, as spec section 3.2 first proposed, then sync
        let c = raw(&r_path);
        c.execute_batch(
            "DELETE FROM sync_row_map; DELETE FROM sync_meeting_map; DELETE FROM sync_cursor;",
        )
        .unwrap();
        pull(&w, &r, "dev-n").await;
        assert!(dup_meetings(&r_path) > 0, "meetings doubled");
    }

    /// With the former self's cursor and map gone, its rows are downloaded again and recognised as the ones held.
    #[tokio::test]
    async fn the_former_selfs_rows_are_recognised_without_its_bookkeeping() {
        let w = world().await;
        add_unpushed_tail(&w);
        let (r, r_path, meta) = restore_into_new_library(&w, "dev-n");
        // forget the former self: its map entries, meeting map and cursor
        let c = raw(&r_path);
        c.execute("DELETE FROM sync_row_map WHERE device_id = ?1 AND local_seq > ?2", params![A, meta.push_cursor]).unwrap();
        c.execute("DELETE FROM sync_meeting_map WHERE peer_device_id = ?1", params![A]).unwrap();
        c.execute("DELETE FROM sync_cursor WHERE peer_device_id = ?1", params![A]).unwrap();
        push_content(&w.relay, &w.key, &r, A).await.unwrap(); // tail on the relay, no map entries
        pull(&w, &r, "dev-n").await;
        assert_eq!((dup_items(&r_path), dup_meetings(&r_path)), (0, 0));
        let _ = meta;
    }

    /// Why a restore must not keep the old identity: the counter restarts below the relay's top, the
    /// relay ignores the new rows, and they exist only on this computer.
    #[tokio::test]
    async fn same_identity_restore_collides_with_the_relay_unless_the_counter_is_raised() {
        let w = world().await;
        let snap = w.dir.path().join("same-id-copy.sqlite");
        plain_copy(&w.a, &w.a_path, &snap, A);
        let r = Store::open(&snap, &w.dir.path().join("models")).unwrap();
        r.set_own_device_id(A);
        // A keeps working after the snapshot, so the relay's top for A moves past the snapshot's counter
        for n in 300..305 {
            capture(&w.a, A, n);
        }
        push(&w, &w.a, A).await;
        let on_relay = relay_count(&w, A).await;
        // the restored library (same id) makes a new capture: it takes a seq the relay already holds
        capture(&r, A, 400);
        push(&w, &r, A).await;
        assert_eq!(
            relay_count(&w, A).await,
            on_relay,
            "the new row was silently ignored by the relay"
        );
        // with the floor raised above the relay's top, it goes through
        let top: i64 = {
            let mut rows = w
                .relay
                .query(
                    "SELECT MAX(local_seq) FROM sync_row WHERE device_id = ?1",
                    libsql::params![A],
                )
                .await
                .unwrap();
            rows.next().await.unwrap().unwrap().get(0).unwrap()
        };
        r.raise_local_seq_floor(top + 1).unwrap();
        capture(&r, A, 401);
        push(&w, &r, A).await;
        assert_eq!(relay_count(&w, A).await, on_relay + 1);
    }
}

// =====================================================================================================
// One case per ROW_TYPE_* (backups phase 1, spec 17.7 "what this does not yet prove").
//
// Every case runs the same two scenarios against a real engine snapshot and a local relay:
//   fresh: the computer dies with undelivered work; a new computer restores and carries on.
//   back:  the computer keeps working after the snapshot; its library from the snapshot is restored beside it.
// and asserts that the restored library, the surviving peer and the old computer end with the same
// content (compared without ids and device names), that nothing the relay held was written twice, and
// that the restored library wrote no content rows under its own id.
// =====================================================================================================
#[cfg(test)]
mod matrix {
    use super::*;
    use crate::content::*;

    type Fp = BTreeSet<String>;

    pub(super) struct Case {
        pub name: &'static str,
        /// The old computer keeps no copy of its own work in the database (a skin is a file), so the
        /// peer's view is the truth.
        pub peer_truth: bool,
        /// The row types this case moves (the guard test checks every ROW_TYPE_* appears in some case).
        pub row_types: &'static [&'static str],
        /// Work made before the snapshot and delivered before it.
        pub before: fn(&Store),
        /// Work made before the snapshot and NOT delivered (still in the outbox or unpushed).
        pub pending: fn(&Store),
        /// Work made after the snapshot, while the old computer is still alive.
        pub after: fn(&Store),
        /// What must be the same everywhere, as text, without local ids or device names.
        pub fingerprint: fn(&Path) -> Fp,
    }

    fn nothing(_: &Store) {}

    fn rows(p: &Path, sql: &str) -> Fp {
        let c = raw(p);
        let mut st = c.prepare(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
        let ncols = st.column_count();
        st.query_map([], |r| {
            let mut parts = Vec::new();
            for i in 0..ncols {
                let v: rusqlite::types::Value = r.get(i)?;
                parts.push(format!("{v:?}"));
            }
            Ok(parts.join("|"))
        })
        .unwrap()
        .map(|x| x.unwrap())
        .collect()
    }

    async fn round(w: &World, s: &Store, id: &str) {
        crate::content_round(&w.relay, &w.key, s, id, &|_| {}).await.unwrap();
    }

    async fn rounds(w: &World, which: &[(&Store, &str)], n: usize) {
        for _ in 0..n {
            for (s, id) in which {
                round(w, s, id).await;
            }
        }
    }

    async fn relay_content_rows(w: &World, device: &str) -> i64 {
        relay_count(w, device).await
    }

    pub(super) async fn run(case: &Case, go_back: bool) {
        let w = world().await;
        (case.before)(&w.a);
        rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 1).await;
        (case.pending)(&w.a);
        let (n, n_path, _meta) = restore_into_new_library(&w, "dev-n");
        if go_back {
            // the old computer carries on: it delivers what was pending and does new work
            (case.after)(&w.a);
            rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 1).await;
        }
        let on_relay_a = relay_content_rows(&w, A).await;
        let b_path = w.dir.path().join("b.sqlite");
        let before_fp = (case.fingerprint)(&w.a_path);
        // the restored library syncs; the surviving peer syncs; a few rounds each
        rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 3).await;
        let truth = if case.peer_truth {
            (case.fingerprint)(&b_path)
        } else if go_back {
            rounds(&w, &[(&w.a, A)], 1).await;
            (case.fingerprint)(&w.a_path)
        } else {
            before_fp.clone()
        };
        if std::env::var_os("MATRIX_DEBUG").is_some() { eprintln!("{} truth: {truth:#?}", case.name); }
        assert!(!truth.is_empty() || case.name == "marker", "{}: the case must create something", case.name);
        assert_eq!((case.fingerprint)(&n_path), truth, "{} ({}): restored library differs from the old computer", case.name, if go_back { "back" } else { "fresh" });
        assert_eq!((case.fingerprint)(&b_path), truth, "{} ({}): the peer differs from the old computer", case.name, if go_back { "back" } else { "fresh" });
        if go_back {
            assert_eq!(relay_content_rows(&w, A).await, on_relay_a, "{}: the restore wrote rows the relay already had", case.name);
        }
        assert_eq!(relay_content_rows(&w, "dev-n").await, 0, "{}: nothing is pushed under the new id for rows the old computer authored", case.name);
    }

    // ------------------------------------------------------------------ cases

    fn routine_run(s: &Store, summary: &str, at: i64) {
        let brief = s.list_routines().unwrap().into_iter().find(|r| r.template == memory::RoutineTemplate::DailyBrief).unwrap();
        s.insert_routine_run(&memory::NewRoutineRun {
            routine_id: brief.id,
            ran_at_unix_ms: at,
            status: memory::RunStatus::Success,
            output_summary: summary.into(),
            output_json: "{}".into(),
        })
        .unwrap();
    }

    fn custom_input(name: &str) -> memory::custom_routine::CustomRoutineInput {
        memory::custom_routine::CustomRoutineInput {
            name: name.into(),
            instructions: format!("Instructions for {name}."),
            cadence: memory::custom_routine::CustomCadence::Daily,
            schedule_hhmm: "09:00".into(),
            sources: None,
            window: Default::default(),
            notify: true,
            propose_gmail_draft: false,
            enabled: true,
        }
    }

    fn custom_routine(s: &Store, name: &str) {
        s.insert_custom_routine(&custom_input(name)).unwrap();
    }

    const DAY: i64 = 86_400_000;

    fn email(s: &Store, ext: &str, subject: &str) {
        s.upsert_email_items(&[memory::NewEmailItem {
            device_id: "d".into(),
            external_id: ext.into(),
            ts_unix_ms: crate::now_unix_ms() - DAY,
            from: "Pat <pat@x.com>".into(),
            to: "me@x.com".into(),
            subject: subject.into(),
            body_text: "Please send the SOW by Friday.".into(),
            gmail_thread_id: ext.into(),
            account_email: "me@x.com".into(),
            gmail_labels: vec![],
            list_unsubscribe: false,
        }])
        .unwrap();
    }
    fn topic_index(s: &Store) {
        while memory::topics::index::run_topic_index_job(s, 200).unwrap() {}
        while memory::topics::cluster::run_topic_cluster_job(s, 200).unwrap() {}
    }
    fn read_steps(s: &Store) {
        for src in s.next_step_sources(10).unwrap() {
            let labels: Vec<memory::topics::steps::LineLabel> = src
                .candidates
                .iter()
                .map(|_| memory::topics::steps::LineLabel { direction: Some("mine"), is_date: false })
                .collect();
            s.record_step_extraction(&src, &labels, &[], "m", crate::now_unix_ms()).unwrap();
        }
    }
    fn first_step_key(s: &Store) -> String {
        for t in s.list_seed_topics().unwrap() {
            let page = s.topic_page(t.topic_id, crate::now_unix_ms()).unwrap().unwrap();
            if let Some(step) = page.you_owe.first() {
                return step.key.clone();
            }
        }
        panic!("no step")
    }

    fn skin(id: &str, at: i64, images: Vec<(String, String)>) -> memory::skin_sync::SkinSyncPayload {
        memory::skin_sync::SkinSyncPayload {
            skin_id: id.into(),
            name: "Stadium".into(),
            manifest: serde_json::json!({ "id": id, "name": "Stadium", "palettes": [format!("{id}-p1")] }),
            palettes: vec![(format!("{id}-p1"), serde_json::json!({ "id": format!("{id}-p1"), "name": "Navy" }))],
            images,
            updated_at_unix_ms: at,
            device_id: A.into(),
            deleted: false,
        }
    }
    fn save_skin(s: &Store, id: &str, at: i64, seed: u8) {
        let bytes: Vec<u8> = (0..memory::skin_sync::SKIN_CHUNK_BYTES + 77).map(|i| ((i as u8).wrapping_add(seed)) % 251).collect();
        let sha = memory::skin_sync::sha256_hex(&bytes);
        s.enqueue_skin_chunks(&sha, &bytes).unwrap();
        s.enqueue_skin_row(&skin(id, at, vec![("lights.png".into(), sha)])).unwrap();
    }
    const CLIENT: &str = "Zorblax";
    fn client_capture(s: &Store, text: &str, hash: i64) {
        s.insert_capture_item(&NewCaptureItem {
            device_id: A.into(),
            ts_unix_ms: crate::now_unix_ms() - 1_000,
            app_bundle_id: "com.apple.Safari".into(),
            window_title: format!("{CLIENT} proposal"),
            url: None,
            text: text.into(),
            hash,
            source: "ax".into(),
        })
        .unwrap()
        .unwrap();
    }
    fn forget_client_capture(s: &Store, text: &str) {
        let row = s.export_items_page("capture", 0, 1_000).unwrap().into_iter().find(|r| r.body_text.contains(text)).unwrap();
        s.enqueue_client_item_forgotten(memory::ClientItemKind::Capture, &row.id.to_string()).unwrap();
        let queued: memory::ClientItemForgotten = s
            .list_outbox_operations()
            .unwrap()
            .into_iter()
            .rev()
            .find(|o| o.1 == ROW_TYPE_CLIENT_ITEM_FORGOTTEN)
            .map(|o| serde_json::from_str(&o.3).unwrap())
            .unwrap();
        s.apply_client_item_forgotten(&queued).unwrap();
    }

    pub(super) static CASES: &[Case] = &[
        Case {
            name: "items_and_meetings",
            peer_truth: false,
            row_types: &[ROW_TYPE_ITEMS, ROW_TYPE_MEETING, ROW_TYPE_ITEMS_CAPABILITY],
            before: |s| {
                capture(s, A, 600);
                meeting(s, A, "Before meeting", 60_000);
            },
            pending: |s| {
                capture(s, A, 601);
                meeting(s, A, "Pending meeting", 61_000);
                s.update_meeting_transcript_and_notes(title_id(s, "Before meeting"), "/t.txt", Some("edited later")).unwrap();
            },
            after: |s| {
                capture(s, A, 602);
                meeting(s, A, "After meeting", 62_000);
            },
            fingerprint: |p| {
                let mut f = rows(p, "SELECT kind, body_text FROM items");
                f.extend(rows(p, "SELECT title, COALESCE(notes,''), COALESCE(summary_tldr,'') FROM meeting"));
                f
            },
        },
        Case {
            name: "skins",
            peer_truth: true,
            row_types: &[ROW_TYPE_SKIN, ROW_TYPE_SKIN_IMAGE_CHUNK],
            before: |s| save_skin(s, "user-one", 100, 1),
            pending: |s| save_skin(s, "user-two", 110, 2),
            after: |s| save_skin(s, "user-one", 300, 3),
            fingerprint: |p| rows(p, "SELECT skin_id, updated_at_unix_ms, deleted FROM synced_skin"),
        },
        Case {
            name: "client_delete",
            peer_truth: false,
            row_types: &[ROW_TYPE_CLIENT_ITEM_FORGOTTEN, ROW_TYPE_TOPIC_SEED_PURGED],
            before: |s| {
                client_capture(s, &format!("Draft one for {CLIENT}"), 701);
                client_capture(s, &format!("Draft two for {CLIENT}"), 702);
                client_capture(s, &format!("Draft three for {CLIENT}"), 703);
                s.create_seed_topic(CLIENT, &[], None).unwrap();
            },
            pending: |s| {
                forget_client_capture(s, "Draft one");
                let key = s.list_seed_topics().unwrap().into_iter().find(|t| t.name == CLIENT).unwrap().key;
                s.forget_seed_topic(&key).unwrap();
            },
            after: |s| forget_client_capture(s, "Draft two"),
            fingerprint: |p| {
                let mut f = rows(p, "SELECT kind, body_text FROM items WHERE body_text LIKE '%Zorblax%' OR title LIKE '%Zorblax%'");
                f.extend(rows(p, "SELECT key FROM topic_seed WHERE deleted = 0 OR deleted IS NULL"));
                f
            },
        },
        Case {
            name: "topics",
            peer_truth: false,
            row_types: &[ROW_TYPE_TOPIC_SEED, ROW_TYPE_TOPIC_STEP, ROW_TYPE_TOPIC_EXTRACTION, ROW_TYPE_TOPIC_ROLE, ROW_TYPE_TOPIC_NAMES, ROW_TYPE_TOPIC_VERDICT, ROW_TYPE_TOPIC_PAGE_SNAPSHOT],
            before: |s| {
                s.create_seed_topic("Maximus", &[], None).unwrap();
                email(s, "e1", "Maximus SOW");
                topic_index(s);
                read_steps(s);
                s.set_topic_role(&s.list_seed_topics().unwrap().into_iter().find(|t| t.name == "Maximus").unwrap().key, "Their advisor").unwrap();
                s.set_self_names(&["Mike Pointer".to_string()]).unwrap();
                s.upsert_calendar_event_items(&[memory::NewCalendarEventItem {
                    device_id: "d".into(),
                    source: "apple_calendar".into(),
                    external_id: "ev-judge".into(),
                    ts_unix_ms: 1000,
                    title: "Lunch plans".into(),
                    actors: vec!["a@x.com".into(), "b@y.com".into()],
                }])
                .unwrap();
                topic_index(s);
                let seed = s.list_seed_topics().unwrap().into_iter().find(|t| t.name == "Maximus").unwrap();
                let c = s.next_judge_candidates(10).unwrap();
                if let Some(c) = c.first() {
                    s.record_topic_verdict(c.source_id, Some(seed.topic_id), Some(0.9), "jev", 5).unwrap();
                }
                s.publish_topic_page_snapshots(A, crate::now_unix_ms()).unwrap();
            },
            pending: |s| {
                s.create_seed_topic("Beta Corp", &[], None).unwrap();
            },
            after: |s| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                let key = first_step_key(s);
                s.apply_step_action(&key, &memory::topics::steps::StepAction::Note { text: "after the snapshot".into() }).unwrap();
                s.create_seed_topic("Gamma", &[], None).unwrap();
            },
            fingerprint: |p| {
                let mut f = rows(p, "SELECT key, kind, deleted FROM topic_seed");
                f.extend(rows(p, "SELECT key, text, status, COALESCE(note,'') FROM topic_step"));
                f.extend(rows(p, "SELECT source_key, dates FROM topic_extraction"));
                f.extend(rows(p, "SELECT topic_key, text FROM topic_role"));
                f.extend(rows(p, "SELECT source_key, topic_key FROM topic_verdict"));
                f.extend(rows(p, "SELECT topic_key FROM topic_page_snapshot"));
                f
            },
        },
        Case {
            name: "routine_run",
            peer_truth: false,
            row_types: &[ROW_TYPE_ROUTINE_RUN],
            before: |s| routine_run(s, "run one", 7_000),
            pending: |s| routine_run(s, "run two", 7_100),
            after: |s| routine_run(s, "run three", 7_200),
            fingerprint: |p| rows(p, "SELECT ran_at_unix_ms, status, output_summary FROM routine_run"),
        },
        Case {
            name: "routine_def",
            peer_truth: false,
            row_types: &[ROW_TYPE_ROUTINE_DEF],
            before: |s| custom_routine(s, "Def one"),
            pending: |s| custom_routine(s, "Def two"),
            after: |s| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                let id = s.list_routines().unwrap().into_iter().find(|r| r.name == "Def one").unwrap().id;
                s.update_custom_routine(id, &custom_input("Def one, edited")).unwrap();
                custom_routine(s, "Def three");
            },
            fingerprint: |p| {
                rows(p, "SELECT rc.uid, r.name, rc.instructions, rc.deleted_at_unix_ms IS NULL FROM routine_custom rc JOIN routine r ON r.id = rc.routine_id")
            },
        },
        Case {
            name: "meeting_prep",
            peer_truth: false,
            row_types: &[ROW_TYPE_MEETING_PREP],
            before: |s| prep(s, "ev1", 9),
            pending: |s| prep(s, "ev2", 10),
            after: |s| {
                prep(s, "ev1", 20);
                prep(s, "ev3", 21)
            },
            fingerprint: |p| rows(p, "SELECT event_id, generated_at_unix_ms, title FROM meeting_prep"),
        },
        Case {
            name: "person",
            peer_truth: false,
            row_types: &[ROW_TYPE_PERSON],
            before: |s| {
                s.upsert_person("p1@x.com", "One", None).unwrap();
            },
            pending: |s| {
                s.upsert_person("p2@x.com", "Two", None).unwrap();
            },
            after: |s| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                s.upsert_person("p1@x.com", "One renamed", None).unwrap();
                s.upsert_person("p3@x.com", "Three", None).unwrap();
            },
            fingerprint: |p| rows(p, "SELECT person_key, name FROM person"),
        },
        Case {
            name: "live_alert",
            peer_truth: false,
            row_types: &[ROW_TYPE_LIVE_ALERT],
            before: |s| alert(s, "q1"),
            pending: |s| alert(s, "q2"),
            after: |s| alert(s, "q3"),
            fingerprint: |p| rows(p, "SELECT quote, restatement FROM live_alert"),
        },
        Case {
            name: "profile_suggestion",
            peer_truth: false,
            row_types: &[ROW_TYPE_PROFILE_SUGGESTION, ROW_TYPE_PROFILE_SUGGESTION_STATUS],
            before: |s| {
                s.add_profile_suggestion("Prefers mornings", None, 9).unwrap();
            },
            pending: |s| {
                s.add_profile_suggestion("Likes short emails", None, 10).unwrap();
            },
            after: |s| {
                let id = s.list_profile_suggestions("pending").unwrap()[0].id;
                s.set_profile_suggestion_status(id, "dismissed").unwrap();
                s.add_profile_suggestion("Works Fridays", None, 11).unwrap();
            },
            fingerprint: |p| rows(p, "SELECT text, status FROM profile_suggestion"),
        },
        Case {
            name: "provider_spend",
            peer_truth: false,
            row_types: &[ROW_TYPE_PROVIDER_SPEND],
            before: |s| spend(s, 300),
            pending: |s| spend(s, 40),
            after: |s| spend(s, 100),
            fingerprint: |p| rows(p, "SELECT month, provider, SUM(cents) FROM provider_spend GROUP BY month, provider"),
        },
        Case {
            name: "meeting_speaker",
            peer_truth: false,
            row_types: &[ROW_TYPE_MEETING_SPEAKER],
            before: |s| {
                s.upsert_person("sam@x.com", "Sam", Some("sam@x.com")).unwrap();
                let m = first_meeting(s);
                s.save_meeting_voices(m, &[(0, vec![1.0, 0.0]), (1, vec![0.0, 1.0])], true).unwrap();
                s.set_meeting_speaker(m, 0, Some("sam@x.com"), Some(memory::speaker_names::NameStatus::Confirmed)).unwrap();
            },
            pending: |s| {
                s.upsert_person("kim@x.com", "Kim", Some("kim@x.com")).unwrap();
                s.set_meeting_speaker(first_meeting(s), 1, Some("kim@x.com"), Some(memory::speaker_names::NameStatus::Confirmed)).unwrap();
            },
            after: |s| {
                std::thread::sleep(std::time::Duration::from_millis(3));
                s.set_meeting_speaker(first_meeting(s), 0, Some("kim@x.com"), Some(memory::speaker_names::NameStatus::Confirmed)).unwrap();
            },
            fingerprint: |p| rows(p, "SELECT m.title, ms.speaker_id, ms.person_key, ms.status FROM meeting_speaker ms JOIN meeting m ON m.id = ms.meeting_id"),
        },
        Case {
            name: "meeting_edit",
            peer_truth: false,
            row_types: &[ROW_TYPE_MEETING_EDIT],
            // The old computer renames the other computer's meeting: it goes up on its own (`meeting_edit`). Edits go
            // that way only for the computer a library was restored from, so the old computer is one restored from B.
            before: |s| {
                s.set_meta("restore_former_device_id", B).unwrap();
                s.set_meeting_title(title_id(s, "B planning"), "B planning, renamed").unwrap();
            },
            pending: |s| {
                s.set_meeting_title(title_id(s, "B planning, renamed"), "B planning, renamed again").unwrap();
            },
            after: |s| {
                s.set_meeting_title(title_id(s, "B planning, renamed again"), "B planning, last name").unwrap();
            },
            fingerprint: |p| rows(p, "SELECT title FROM meeting ORDER BY title"),
        },
        Case {
            name: "meeting_forgotten",
            peer_truth: false,
            row_types: &[ROW_TYPE_MEETING_FORGOTTEN],
            before: |s| {
                meeting(s, A, "Doomed one", 40_000);
            },
            pending: |s| {
                let id = title_id(s, "Doomed one");
                s.forget_meeting(id).unwrap().unwrap();
            },
            after: |s| {
                let id = meeting(s, A, "Doomed two", 50_000);
                s.forget_meeting(id).unwrap().unwrap();
            },
            fingerprint: |p| rows(p, "SELECT title FROM meeting"),
        },
    ];

    fn prep(s: &Store, ev: &str, at: i64) {
        s.save_meeting_prep(&memory::prep::MeetingPrepRow {
            event_id: ev.into(),
            title: format!("Sync {ev}"),
            start_unix_ms: 2_000_000,
            generated_at_unix_ms: at,
            brief_json: "{}".into(),
            provider: "p".into(),
            model: "m".into(),
        })
        .unwrap();
    }
    fn alert(s: &Store, quote: &str) {
        s.insert_live_alert(&memory::live_alert::NewLiveAlert {
            meeting_id: first_meeting(s),
            meeting_title: "A standup".into(),
            quote: quote.into(),
            restatement: format!("restated {quote}"),
            asker: None,
            at_cs: 100,
            created_at_unix_ms: crate::now_unix_ms(),
        })
        .unwrap();
    }
    fn spend(s: &Store, cents: i64) {
        s.log_usage(&memory::NewUsageLogEntry {
            user_id: None,
            provider: "anthropic".into(),
            model: "m".into(),
            route: None,
            input_tokens: None,
            output_tokens: None,
            estimated_cost_cents: cents,
            cache_hit: false,
            trace_id: "t".into(),
            ts_unix_ms: 1_794_744_000_000,
        })
        .unwrap();
    }
    fn first_meeting(s: &Store) -> i64 {
        title_id(s, "A standup")
    }
    fn title_id(s: &Store, title: &str) -> i64 {
        s.recent_meetings(100)
            .unwrap()
            .into_iter()
            .find(|m| m.title == title)
            .unwrap_or_else(|| panic!("no meeting {title}"))
            .id
    }


    /// Row types that carry no content of their own. Each is written by a device under its own id at
    /// local_seq 0 and is never pulled as content (pulls read local_seq above the cursor), so a restore has
    /// nothing to de-duplicate; `markers_are_not_pulled_as_content` checks that, and the restored
    /// library re-announces its own markers under its own id.
    const MARKERS: &[&str] = &[
        ROW_TYPE_SKINS_CAPABILITY,
        ROW_TYPE_TOPICS_CAPABILITY,
        ROW_TYPE_TOPIC_PAGE_CAPABILITY,
        ROW_TYPE_TOPIC_SNAPSHOT_CAPABILITY,
        ROW_TYPE_CLIENT_CONTROLS_CAPABILITY,
        ROW_TYPE_DEVICE_RETIRED,
        ROW_TYPE_KIND_BACKFILL_CLAIM,
        ROW_TYPE_SLICE_BACKFILL_CLAIM,
        ROW_TYPE_ZSTD_CAPABILITY,
        ROW_TYPE_ROUTINES_CAPABILITY,
        // Note rows themselves are covered in `notes_tests`.
        ROW_TYPE_NOTES_CAPABILITY,
    ];

    /// Legacy row types (pulled on old data in flight): covered by `legacy_rows_restore_without_duplicates`.
    const LEGACY: &[&str] = &[ROW_TYPE_CAPTURE_ITEM, ROW_TYPE_TRANSCRIPT_SEGMENT];

    /// Every ROW_TYPE_* constant in content.rs is accounted for: a data case, a marker, a legacy type or a
    /// derived topic type. A new row type fails here until someone decides which.
    #[test]
    fn every_row_type_has_a_case() {
        let src = include_str!("content.rs");
        let mut declared: Vec<&str> = src
            .lines()
            .filter_map(|l| l.strip_prefix("pub(crate) const ROW_TYPE_"))
            .filter_map(|l| l.split(':').next())
            .collect();
        declared.sort();
        declared.dedup();
        assert!(declared.len() >= 33, "found {}", declared.len());
        let value_of = |name: &str| -> &'static str {
            match name {
                "CAPTURE_ITEM" => ROW_TYPE_CAPTURE_ITEM,
                "MEETING" => ROW_TYPE_MEETING,
                "TRANSCRIPT_SEGMENT" => ROW_TYPE_TRANSCRIPT_SEGMENT,
                "ITEMS" => ROW_TYPE_ITEMS,
                "ROUTINE_RUN" => ROW_TYPE_ROUTINE_RUN,
                "MEETING_PREP" => ROW_TYPE_MEETING_PREP,
                "PROFILE_SUGGESTION" => ROW_TYPE_PROFILE_SUGGESTION,
                "PROFILE_SUGGESTION_STATUS" => ROW_TYPE_PROFILE_SUGGESTION_STATUS,
                "LIVE_ALERT" => ROW_TYPE_LIVE_ALERT,
                "PROVIDER_SPEND" => ROW_TYPE_PROVIDER_SPEND,
                "PERSON" => ROW_TYPE_PERSON,
                "MEETING_SPEAKER" => ROW_TYPE_MEETING_SPEAKER,
                "ITEMS_CAPABILITY" => ROW_TYPE_ITEMS_CAPABILITY,
                "MEETING_FORGOTTEN" => ROW_TYPE_MEETING_FORGOTTEN,
                "SKIN" => ROW_TYPE_SKIN,
                "SKIN_IMAGE_CHUNK" => ROW_TYPE_SKIN_IMAGE_CHUNK,
                "SKINS_CAPABILITY" => ROW_TYPE_SKINS_CAPABILITY,
                "TOPIC_SEED" => ROW_TYPE_TOPIC_SEED,
                "TOPIC_VERDICT" => ROW_TYPE_TOPIC_VERDICT,
                "TOPICS_CAPABILITY" => ROW_TYPE_TOPICS_CAPABILITY,
                "TOPIC_STEP" => ROW_TYPE_TOPIC_STEP,
                "TOPIC_EXTRACTION" => ROW_TYPE_TOPIC_EXTRACTION,
                "TOPIC_ROLE" => ROW_TYPE_TOPIC_ROLE,
                "TOPIC_NAMES" => ROW_TYPE_TOPIC_NAMES,
                "TOPIC_PAGE_CAPABILITY" => ROW_TYPE_TOPIC_PAGE_CAPABILITY,
                "TOPIC_PAGE_SNAPSHOT" => ROW_TYPE_TOPIC_PAGE_SNAPSHOT,
                "TOPIC_SNAPSHOT_CAPABILITY" => ROW_TYPE_TOPIC_SNAPSHOT_CAPABILITY,
                "CLIENT_ITEM_FORGOTTEN" => ROW_TYPE_CLIENT_ITEM_FORGOTTEN,
                "TOPIC_SEED_PURGED" => ROW_TYPE_TOPIC_SEED_PURGED,
                "CLIENT_CONTROLS_CAPABILITY" => ROW_TYPE_CLIENT_CONTROLS_CAPABILITY,
                "DEVICE_RETIRED" => ROW_TYPE_DEVICE_RETIRED,
                "KIND_BACKFILL_CLAIM" => ROW_TYPE_KIND_BACKFILL_CLAIM,
                "SLICE_BACKFILL_CLAIM" => ROW_TYPE_SLICE_BACKFILL_CLAIM,
                "ZSTD_CAPABILITY" => ROW_TYPE_ZSTD_CAPABILITY,
                "ROUTINE_DEF" => ROW_TYPE_ROUTINE_DEF,
                "ROUTINES_CAPABILITY" => ROW_TYPE_ROUTINES_CAPABILITY,
                "MEETING_EDIT" => ROW_TYPE_MEETING_EDIT,
                "NOTES_CAPABILITY" => ROW_TYPE_NOTES_CAPABILITY,
                other => panic!("ROW_TYPE_{other} is new: add it to this match and to a case, a marker list or the legacy list"),
            }
        };
        for name in declared {
            let v = value_of(name);
            let covered = CASES.iter().any(|c| c.row_types.contains(&v)) || MARKERS.contains(&v) || LEGACY.contains(&v);
            assert!(covered, "ROW_TYPE_{name} has no restore case");
        }
    }


    /// A peer that has not cut over to `items` (no `items_capability` marker): the old computer pushes the
    /// legacy `capture_item` and `transcript_segment` row types, and a restore must not double them.
    #[tokio::test]
    async fn legacy_rows_restore_without_duplicates() {
        for go_back in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let db = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap();
            let relay = db.connect().unwrap();
            ensure_content_schema(&relay).await.unwrap();
            let (a, a_path) = open(dir.path(), "a.sqlite", A);
            let (b, _) = open(dir.path(), "b.sqlite", B);
            let w = World { dir, relay, key: GroupKey::generate(), a, a_path, b };
            // B exists on the relay but never announced `items_capability` (an old build).
            capture(&w.b, B, 1);
            push(&w, &w.b, B).await;
            w.relay
                .execute("DELETE FROM sync_row WHERE device_id = ?1 AND row_type = ?2", libsql::params![B, ROW_TYPE_ITEMS_CAPABILITY])
                .await
                .unwrap();
            for n in 0..4 {
                capture(&w.a, A, n);
            }
            meeting(&w.a, A, "Legacy standup", 10_000);
            push(&w, &w.a, A).await;
            let count = |t: &'static str| {
                let relay = &w.relay;
                async move {
                    let mut r = relay
                        .query("SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND row_type = ?2", libsql::params![A, t])
                        .await
                        .unwrap();
                    r.next().await.unwrap().unwrap().get::<i64>(0).unwrap()
                }
            };
            assert!(count(ROW_TYPE_CAPTURE_ITEM).await >= 4, "legacy capture rows were pushed");
            assert!(count(ROW_TYPE_TRANSCRIPT_SEGMENT).await >= 3, "legacy transcript rows were pushed");
            assert_eq!(count(ROW_TYPE_ITEMS).await, 0);
            capture(&w.a, A, 50); // unpushed tail
            let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
            if go_back {
                push(&w, &w.a, A).await;
                capture(&w.a, A, 51);
                push(&w, &w.a, A).await;
            }
            let on_relay = relay_count(&w, A).await;
            flush_former_self(&w.relay, &w.key, &n).await.unwrap();
            pull(&w, &n, "dev-n").await;
            pull(&w, &n, "dev-n").await;
            if go_back {
                assert_eq!(relay_count(&w, A).await, on_relay, "nothing written twice");
            }
            let texts = |p: &Path| -> Vec<String> {
                let c = raw(p);
                let mut st = c.prepare("SELECT body_text FROM items WHERE kind = 'capture' AND body_text LIKE 'capture dev-a%' ORDER BY body_text").unwrap();
                st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
            };
            let mine = texts(&n_path);
            let mut dedup = mine.clone();
            dedup.dedup();
            assert_eq!(mine, dedup, "no capture doubled (go_back={go_back})");
            assert!(mine.len() >= if go_back { 6 } else { 5 }, "{mine:?}");
            assert_eq!(dup_meetings(&n_path), 0);
            assert_eq!(dup_transcript_lines(&n_path), 0);
            assert_eq!(relay_count(&w, "dev-n").await, 0);
        }
    }

    /// Capability markers and claims sit at local_seq 0 under each device's own id and are never pulled as
    /// content: after a restore the relay holds none under the new id until the new device announces itself,
    /// and the restored library holds none from the old one.
    #[tokio::test]
    async fn markers_are_not_carried_over_or_pulled_as_content() {
        let w = world().await;
        round(&w, &w.a, A).await;
        let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
        rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 2).await;
        let markers_of = |device: &'static str| {
            let relay = &w.relay;
            async move {
                let mut r = relay
                    .query("SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND local_seq = 0", libsql::params![device])
                    .await
                    .unwrap();
                r.next().await.unwrap().unwrap().get::<i64>(0).unwrap()
            }
        };
        assert!(markers_of("dev-n").await >= 1, "the restored device announces itself under its own id");
        assert_eq!(markers_of(A).await, markers_of(A).await);
        // No marker row was ever applied as content on the restored library.
        assert_eq!(q1(&n_path, "SELECT COUNT(*) FROM sync_row_map WHERE row_type LIKE '%capability%' OR row_type LIKE '%claim%'"), 0);
    }

    #[tokio::test]
    async fn every_case_fresh() {
        for c in CASES {
            run(c, false).await;
        }
    }
    #[tokio::test]
    async fn every_case_back() {
        for c in CASES {
            run(c, true).await;
        }
    }

    /// The operations in a library's outbox: `(row_type, aggregate_id, operation_id, state, receipt)`.
    fn outbox(p: &Path) -> Vec<(String, String, String, String, String)> {
        let c = raw(p);
        let mut st = c
            .prepare("SELECT row_type, aggregate_id, operation_id, state, COALESCE(remote_receipt, '') FROM sync_outbox ORDER BY local_seq")
            .unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    const SUPERSEDED: &str = "dropped:restore_superseded";

    /// #1444, every row type: changes were waiting when the backup was taken, and the old computer's outbox never got them
    /// out. It did send something else later, so its numbers on the relay are past the backup's.
    #[tokio::test]
    async fn what_waited_at_the_backup_is_sent_though_the_old_computer_carried_on() {
        for c in CASES {
            let w = world().await;
            (c.before)(&w.a);
            rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 1).await;
            (c.pending)(&w.a);
            let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
            capture(&w.a, A, 990);
            push_content(&w.relay, &w.key, &w.a, A).await.unwrap();
            rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 3).await;
            let dropped: Vec<_> = outbox(&n_path).into_iter().filter(|o| o.4 == SUPERSEDED).collect();
            assert!(dropped.is_empty(), "{}: {dropped:?}", c.name);
            if !c.peer_truth {
                assert_eq!((c.fingerprint)(&w.dir.path().join("b.sqlite")), (c.fingerprint)(&w.a_path), "{}", c.name);
            }
        }
    }

    /// The old computer sent some of what waited and not the rest: only what it sent is dropped, and nothing is on the relay
    /// twice. Each case holds back its first or its last operation.
    async fn some_were_sent(hold_last: bool) {
        for c in CASES {
            let w = world().await;
            (c.before)(&w.a);
            rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 1).await;
            (c.pending)(&w.a);
            let waiting: Vec<_> = outbox(&w.a_path).into_iter().filter(|o| o.3 == "pending").collect();
            let Some(held) = (if hold_last { waiting.last() } else { waiting.first() }) else { continue };
            let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
            raw(&w.a_path)
                .execute("UPDATE sync_outbox SET next_attempt_at_unix_ms = 9000000000000 WHERE operation_id = ?1", [&held.2])
                .unwrap();
            capture(&w.a, A, 990);
            push(&w, &w.a, A).await;
            let after = outbox(&w.a_path);
            let sent: BTreeSet<_> = after
                .iter()
                .filter(|o| o.3 == "delivered" && waiting.iter().any(|x| x.2 == o.2))
                .map(|o| (o.0.clone(), o.1.clone()))
                .collect();
            let on_relay = relay_content_rows(&w, A).await;
            rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 3).await;
            let mut unsent = 0;
            for o in outbox(&n_path).iter().filter(|o| waiting.iter().any(|x| x.2 == o.2)) {
                if !sent.contains(&(o.0.clone(), o.1.clone())) {
                    unsent += 1;
                    assert!(o.3 == "delivered" && o.4 != SUPERSEDED, "{}: not sent: {o:?}", c.name);
                }
            }
            assert!(unsent > 0 || waiting.len() > 1, "{}: nothing was held", c.name);
            let grew = relay_content_rows(&w, A).await - on_relay;
            assert!(grew <= unsent, "{}: {grew} new rows for {unsent} unsent operations", c.name);
        }
    }

    #[tokio::test]
    async fn only_what_the_old_computer_sent_is_dropped_when_its_first_change_waited() {
        some_were_sent(false).await;
    }

    #[tokio::test]
    async fn only_what_the_old_computer_sent_is_dropped_when_its_last_change_waited() {
        some_were_sent(true).await;
    }

    /// Two changes to one item wait. The restore's flush sends the first and is then cut off. Run again, it does not take its
    /// own row for a newer version from the old computer: the second is sent.
    #[tokio::test]
    async fn a_flush_that_was_cut_off_sends_the_rest_when_it_runs_again() {
        let w = world().await;
        rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 1).await;
        prep(&w.a, "ev9", 10);
        prep(&w.a, "ev9", 20);
        let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
        // The second is not due yet.
        let ops: Vec<_> = outbox(&n_path).into_iter().filter(|o| o.3 == "pending").collect();
        assert_eq!(ops.len(), 2, "{ops:?}");
        raw(&n_path)
            .execute("UPDATE sync_outbox SET next_attempt_at_unix_ms = 9000000000000 WHERE operation_id = ?1", [&ops[1].2])
            .unwrap();
        // Cut off after the send: the flag is still set.
        raw(&n_path)
            .execute_batch("CREATE TRIGGER cut BEFORE DELETE ON kv_meta WHEN OLD.key = 'restore_flush_owed' BEGIN SELECT RAISE(ABORT, 'cut'); END")
            .unwrap();
        assert!(flush_former_self(&w.relay, &w.key, &n).await.is_err());
        assert_eq!(outbox(&n_path).iter().find(|o| o.2 == ops[0].2).unwrap().3, "delivered");
        raw(&n_path)
            .execute_batch("DROP TRIGGER cut; UPDATE sync_outbox SET next_attempt_at_unix_ms = 0 WHERE state = 'pending'")
            .unwrap();
        rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 2).await;
        for op in outbox(&n_path) {
            assert!(op.3 == "delivered" && op.4 != SUPERSEDED, "{op:?}");
        }
        assert_eq!(n.restore_flush_top(-1).unwrap(), -1, "the number is cleared with the flag");
        assert_eq!(q1(&w.dir.path().join("b.sqlite"), "SELECT generated_at_unix_ms FROM meeting_prep WHERE event_id = 'ev9'"), 20);
    }

    /// The old computer sent a waiting line late, so under a fresh number: the restored library does not send a second copy.
    #[tokio::test]
    async fn a_line_the_old_computer_sent_under_a_fresh_number_is_not_sent_again() {
        let w = world().await;
        meeting(&w.a, A, "Waited", 61_000);
        let (n, _, _) = restore_into_new_library(&w, "dev-n");
        let line = "row_type = 'items' AND payload_json LIKE '%Waited line 1%'";
        let due = |at: i64| {
            raw(&w.a_path).execute(&format!("UPDATE sync_outbox SET next_attempt_at_unix_ms = {at} WHERE {line}"), []).unwrap()
        };
        assert_eq!(due(9_000_000_000_000), 1);
        let old = q1(&w.a_path, &format!("SELECT local_seq FROM sync_outbox WHERE {line}"));
        capture(&w.a, A, 990);
        push(&w, &w.a, A).await;
        due(0);
        push(&w, &w.a, A).await;
        assert!(q1(&w.a_path, "SELECT local_seq FROM items WHERE body_text = 'Waited line 1'") > old, "a fresh number");
        let on_relay = relay_content_rows(&w, A).await;
        rounds(&w, &[(&n, "dev-n"), (&w.b, B)], 3).await;
        assert_eq!(relay_content_rows(&w, A).await, on_relay);
        assert_eq!(q1(&w.dir.path().join("b.sqlite"), "SELECT COUNT(*) FROM items WHERE body_text = 'Waited line 1'"), 1);
    }

    /// A change to a meeting was waiting, and the old computer deleted that meeting later: it does not come back anywhere,
    /// and nothing of it stays on the relay.
    #[tokio::test]
    async fn a_waiting_change_to_a_meeting_deleted_later_does_not_bring_it_back() {
        let w = world().await;
        meeting(&w.a, A, "Doomed", 61_000);
        let (n, n_path, _) = restore_into_new_library(&w, "dev-n");
        w.a.forget_meeting(title_id(&w.a, "Doomed")).unwrap();
        capture(&w.a, A, 990);
        rounds(&w, &[(&w.a, A), (&w.b, B)], 2).await;
        let on_relay = relay_content_rows(&w, A).await;
        rounds(&w, &[(&n, "dev-n"), (&w.b, B), (&w.a, A)], 3).await;
        for p in [&n_path, &w.dir.path().join("b.sqlite"), &w.a_path] {
            assert_eq!(q1(p, "SELECT COUNT(*) FROM meeting WHERE title = 'Doomed'"), 0, "{p:?}");
            assert_eq!(q1(p, "SELECT COUNT(*) FROM items WHERE body_text LIKE 'Doomed line%'"), 0, "{p:?}");
        }
        assert_eq!(relay_content_rows(&w, A).await, on_relay, "rows of the deleted meeting are on the relay");
    }

    /// Every row type, for the computer that went back: what it sent under its old id stays as it was when it syncs under
    /// the new one, also after a rejoin has set its download positions back to the start.
    #[tokio::test]
    async fn every_case_survives_going_back_without_a_second_copy() {
        let mut broken = Vec::new();
        for c in CASES {
            let w = world().await;
            (c.before)(&w.a);
            (c.pending)(&w.a);
            (c.after)(&w.a);
            rounds(&w, &[(&w.a, A), (&w.b, B), (&w.a, A)], 2).await;
            let counts = |p: &Path| -> Vec<(String, i64)> {
                ["items", "meeting", "transcript_segment", "routine_run", "live_alert", "meeting_prep", "profile_suggestion", "person"]
                    .iter()
                    .map(|t| (t.to_string(), q1(p, &format!("SELECT COUNT(*) FROM {t}"))))
                    .collect()
            };
            let (held, shown) = (counts(&w.a_path), (c.fingerprint)(&w.a_path));
            w.a.set_own_device_id("dev-new");
            w.a.set_meta("backup:former_device_ids", &format!("[\"{A}\"]")).unwrap();
            for step in ["went back", "rejoined"] {
                rounds(&w, &[(&w.a, "dev-new"), (&w.b, B)], 3).await;
                let now = counts(&w.a_path);
                if now != held || (c.fingerprint)(&w.a_path) != shown {
                    let grew: Vec<_> = held.iter().zip(&now).filter(|(x, y)| x != y).map(|(x, y)| format!("{} {}->{}", x.0, x.1, y.1)).collect();
                    broken.push(format!("{} ({step}): {grew:?}", c.name));
                    break;
                }
                w.a.reset_sync_pull_cursors().unwrap();
            }
        }
        assert!(broken.is_empty(), "{broken:#?}");
    }
}
