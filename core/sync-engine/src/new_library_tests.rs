//! #1510: a library begun again (Delete everything, a data folder removed by hand) gets a new device identity. Under the
//! old one it counted its row numbers and ids from the start again, so what it sent was ignored or written over the old
//! library's content on the other computers.
//!
//! The apps decide with `api::sync_ops::library_identity` (its decision table is there) and hand the identity over in
//! their own sync sign-in. These tests are what core does once the library has the new id. Computer B runs none of this
//! change: it pulls rows of the same types from a computer it has not seen before.
//! Plan: docs/superpowers/plans/2026-12-27-new-library-new-identity.md

use libsql::Connection;
use memory::{MeetingStatus, MeetingTrigger, NewMeeting, Store};
use sync::GroupKey;

use crate::content::{
    ensure_content_schema, pull_content, push_content, push_marker, ROW_TYPE_CLIENT_CONTROLS_CAPABILITY, ROW_TYPE_DEVICE_RETIRED,
};
use crate::dispatch_outbox;

/// Computer A before, computer A's new identity, computer B.
const A: &str = "device-a";
const A2: &str = "device-a-new";
const B: &str = "device-b";

fn library_as(id: &str) -> Store {
    let s = Store::open_in_memory().unwrap();
    s.set_own_device_id(id);
    s
}

/// The library computer A has had all along.
fn library() -> Store {
    library_as(A)
}

/// The one it begins after Delete everything: a new identity, and the old id on record to be marked as removed, as the
/// app leaves it once the server has removed the old entry.
fn begun_again() -> Store {
    let s = library_as(A2);
    s.set_meta(memory::client_forget::REPLACED_DEVICE_IDS_KEY, &format!("[\"{A}\"]")).unwrap();
    s
}

fn id_of(s: &Store) -> String {
    s.own_device_id().unwrap()
}

fn meeting(s: &Store, title: &str, line: &str) -> i64 {
    let id = s
        .insert_meeting(&NewMeeting {
            device_id: id_of(s),
            start_unix_ms: 1_000,
            end_unix_ms: None,
            title: title.to_string(),
            attendees: vec![],
            trigger: MeetingTrigger::Calendar,
            audio_path: None,
            status: MeetingStatus::Recording,
        })
        .unwrap();
    s.insert_transcript_segments(&[memory::NewTranscriptSegment {
        meeting_id: id,
        start_cs: 0,
        speaker_label: "Me".to_string(),
        text: line.to_string(),
    }])
    .unwrap();
    s.complete_meeting(id, 2_000, None).unwrap();
    id
}

fn capture(s: &Store, text: &str, n: i64) {
    s.insert_capture_item(&memory::NewCaptureItem {
        device_id: id_of(s),
        ts_unix_ms: 1_000 + n,
        app_bundle_id: "com.example.app".to_string(),
        window_title: format!("Window {n}"),
        url: None,
        text: text.to_string(),
        hash: n,
        source: "ax".to_string(),
    })
    .unwrap()
    .expect("a distinct hash is stored");
}


struct World {
    _dir: tempfile::TempDir,
    relay: Connection,
    key: GroupKey,
    peer: Store,
}

impl World {
    async fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        let relay = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap().connect().unwrap();
        ensure_content_schema(&relay).await.unwrap();
        World { _dir: dir, relay, key: GroupKey::generate(), peer: library_as(B) }
    }

    /// Enough rounds for everything `writer` (computer A) holds to reach computer B.
    async fn sync(&self, writer: &Store) {
        let id = id_of(writer);
        for _ in 0..3 {
            push_content(&self.relay, &self.key, writer, &id).await.unwrap();
            pull_content(&self.relay, &self.key, writer, &id).await.unwrap();
            crate::content::publish_retired_devices(&self.relay, &self.key, writer, &id).await;
            dispatch_outbox(&self.relay, &self.key, writer, &id).await.unwrap();
            pull_content(&self.relay, &self.key, &self.peer, B).await.unwrap();
        }
    }

    async fn count(&self, device: &str, row_type: &str) -> i64 {
        let mut rows = self
            .relay
            .query("SELECT COUNT(*) FROM sync_row WHERE device_id = ?1 AND row_type = ?2", libsql::params![device, row_type])
            .await
            .unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    async fn top_seq(&self, device: &str) -> i64 {
        let mut rows = self.relay.query("SELECT COALESCE(MAX(local_seq), 0) FROM sync_row WHERE device_id = ?1", [device]).await.unwrap();
        rows.next().await.unwrap().unwrap().get(0).unwrap()
    }

    fn titles(&self) -> Vec<String> {
        let mut t: Vec<String> = self.peer.recent_meetings(100).unwrap().into_iter().map(|m| m.title).collect();
        t.sort();
        t
    }

    fn texts(&self, kind: &str) -> Vec<String> {
        let mut t: Vec<String> = self.peer.export_items_page(kind, 0, 1000).unwrap().into_iter().map(|r| r.body_text).collect();
        t.sort();
        t
    }

    /// The lines of the meeting titled `title` on computer B.
    fn lines_of(&self, title: &str) -> Vec<String> {
        let m = self.peer.recent_meetings(100).unwrap().into_iter().find(|m| m.title == title).map(|m| m.id);
        let Some(id) = m else { return Vec::new() };
        let mut t: Vec<String> = self.peer.get_transcript_segments_page(id, 0, 1000).unwrap().0.into_iter().map(|s| s.text).collect();
        t.sort();
        t
    }
}

fn run(s: &Store, text: &str) {
    s.seed_builtin_routines().unwrap();
    let routine_id = s.list_routines().unwrap()[0].id;
    s.insert_routine_run(&memory::NewRoutineRun {
        routine_id,
        ran_at_unix_ms: 1_000,
        status: memory::RunStatus::Success,
        output_summary: text.to_string(),
        output_json: "{}".to_string(),
    })
    .unwrap();
}

fn alert(s: &Store, meeting_id: i64, quote: &str) {
    s.insert_live_alert(&memory::live_alert::NewLiveAlert {
        meeting_id,
        meeting_title: "Made-up meeting".to_string(),
        quote: quote.to_string(),
        restatement: quote.to_string(),
        asker: None,
        at_cs: 0,
        created_at_unix_ms: 1_000,
    })
    .unwrap();
}

#[tokio::test]
async fn what_the_new_library_writes_first_reaches_the_other_computer() {
    let w = World::new().await;
    let old = library();
    for n in 0..6 {
        capture(&old, &format!("old capture {n}"), n);
    }
    meeting(&old, "old meeting", "old line");
    w.sync(&old).await;
    assert_eq!(w.texts("capture").len(), 6, "setup: the old library arrived");

    let new = begun_again();
    capture(&new, "new capture", 100);
    meeting(&new, "new meeting", "new line");
    w.sync(&new).await;

    assert!(w.texts("capture").contains(&"new capture".to_string()), "{:?}", w.texts("capture"));
    assert_eq!(w.titles(), ["new meeting", "old meeting"]);
    assert_eq!(w.lines_of("new meeting"), ["new line"]);
    assert_eq!(w.lines_of("old meeting"), ["old line"]);
}

/// Under the old id this replaced the older meeting: same meeting id, numbers past the old ones.
#[tokio::test]
async fn a_new_meeting_does_not_replace_the_older_one() {
    // Both computers pull as a build from before the newer row types: nothing here needs an update on computer B.
    crate::content::OLD_BUILD_PULLER.with(|c| c.set(true));
    let w = World::new().await;
    let old = library();
    let old_id = meeting(&old, "old meeting", "old line");
    w.sync(&old).await;

    let new = begun_again();
    for n in 0..20 {
        capture(&new, &format!("new capture {n}"), 100 + n);
    }
    assert_eq!(meeting(&new, "new meeting", "new line"), old_id, "setup: the meeting id repeats");
    w.sync(&new).await;

    assert_eq!(w.titles(), ["new meeting", "old meeting"]);
    assert_eq!(w.lines_of("old meeting"), ["old line"]);
    assert_eq!(w.lines_of("new meeting"), ["new line"]);
    crate::content::OLD_BUILD_PULLER.with(|c| c.set(false));
}

#[tokio::test]
async fn routine_runs_alerts_and_suggestions_are_all_kept() {
    let w = World::new().await;
    let old = library();
    let id = meeting(&old, "old meeting", "old line");
    alert(&old, id, "old question");
    run(&old, "old run");
    old.add_profile_suggestion("old suggestion", None, 1_000).unwrap();
    w.sync(&old).await;

    let new = begun_again();
    let id = meeting(&new, "new meeting", "new line");
    alert(&new, id, "new question");
    run(&new, "new run");
    new.add_profile_suggestion("new suggestion", None, 2_000).unwrap();
    w.sync(&new).await;

    let mut runs: Vec<String> = w.peer.recent_routine_runs_across_all(100).unwrap().into_iter().map(|r| r.output_summary).collect();
    runs.sort();
    assert_eq!(runs, ["new run", "old run"]);
    let mut alerts = Vec::new();
    for m in w.peer.recent_meetings(100).unwrap() {
        alerts.extend(w.peer.list_live_alerts(m.id).unwrap().into_iter().map(|a| a.quote));
    }
    alerts.sort();
    assert_eq!(alerts, ["new question", "old question"]);
    let mut suggestions: Vec<String> = w.peer.list_profile_suggestions("pending").unwrap().into_iter().map(|s| s.text).collect();
    suggestions.sort();
    assert_eq!(suggestions, ["new suggestion", "old suggestion"]);
}

/// Rows written offline, fewer and more than the old library wrote, with a capture made and deleted before the first
/// round. Under the old id that delete removed an older capture on computer B.
#[tokio::test]
async fn rows_written_and_deleted_offline_take_nothing_from_the_other_computer() {
    for (old_captures, new_captures) in [(8, 3), (3, 30)] {
        let w = World::new().await;
        let old = library();
        for n in 0..old_captures {
            capture(&old, &format!("old capture {n}"), n);
        }
        w.sync(&old).await;

        let new = begun_again();
        for n in 0..new_captures {
            capture(&new, &format!("new capture {n}"), 1_000 + n);
        }
        capture(&new, "deleted offline", 9_000);
        let gone = new.export_items_page("capture", 0, 100).unwrap().into_iter().find(|r| r.body_text == "deleted offline").unwrap().id;
        new.delete_client_item(memory::ClientItemKind::Capture, &gone.to_string()).unwrap();
        w.sync(&new).await;

        assert_eq!(w.texts("capture").len() as i64, old_captures + new_captures, "{:?}", w.texts("capture"));
    }
}

/// The old id's numbers no longer matter: a top lowered by a delete, or a new, empty sync database.
#[tokio::test]
async fn nothing_depends_on_what_the_relay_holds_of_the_old_id() {
    let mut w = World::new().await;
    let old = library();
    for n in 0..6 {
        capture(&old, &format!("old capture {n}"), n);
    }
    w.sync(&old).await;
    let dir = tempfile::tempdir().unwrap();
    w.relay = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap().connect().unwrap();
    ensure_content_schema(&w.relay).await.unwrap();

    let new = begun_again();
    capture(&new, "new capture", 100);
    w.sync(&new).await;

    assert!(w.texts("capture").contains(&"new capture".to_string()), "{:?}", w.texts("capture"));
}

/// What computer A gets back from its old id: everything the server still holds of it, as another computer's. What was
/// deleted stays deleted. Its new meetings and the old ones stay apart on both computers, and it sends none of the old
/// ones again.
#[tokio::test]
async fn the_emptied_computer_gets_its_old_content_back_as_another_computers() {
    let w = World::new().await;
    let old = library();
    let old_meeting = meeting(&old, "old meeting", "old line");
    alert(&old, old_meeting, "old question");
    run(&old, "old run");
    capture(&old, "old capture kept", 1);
    capture(&old, "old capture deleted", 2);
    w.sync(&old).await;
    let gone = old.export_items_page("capture", 0, 100).unwrap().into_iter().find(|r| r.body_text == "old capture deleted").unwrap().id;
    old.delete_client_item(memory::ClientItemKind::Capture, &gone.to_string()).unwrap();
    w.sync(&old).await;

    let new = begun_again();
    w.sync(&new).await;
    let back = |s: &Store| -> (Vec<String>, Vec<String>) {
        let captures = s.export_items_page("capture", 0, 100).unwrap().into_iter().map(|r| r.body_text).collect();
        let meetings = s.recent_meetings(100).unwrap().into_iter().map(|m| format!("{} from {}", m.title, m.device_id)).collect();
        (meetings, captures)
    };
    assert_eq!(back(&new), (vec![format!("old meeting from {A}")], vec!["old capture kept".to_string()]));
    assert_eq!(new.recent_routine_runs_across_all(10).unwrap().len(), 1);

    meeting(&new, "new meeting", "new line");
    w.sync(&new).await;

    assert_eq!(w.titles(), ["new meeting", "old meeting"], "once each on computer B");
    assert_eq!(w.lines_of("old meeting"), ["old line"]);
    assert_eq!(w.lines_of("new meeting"), ["new line"]);
    assert_eq!(new.recent_meetings(100).unwrap().len(), 2);
    assert_eq!(w.count(A2, "meeting").await, 1, "only the new meeting goes up under the new id");
}

/// A phone, newest first, two rows to a page.
#[tokio::test]
async fn a_phone_pulling_newest_first_gets_both_libraries() {
    let w = World::new().await;
    let old = library();
    meeting(&old, "old meeting", "old line");
    w.sync(&old).await;
    let phone = library_as("phone");
    while crate::content::test_pull_newest_first(&w.relay, &w.key, &phone, "phone", 2).await.unwrap() {}

    let new = begun_again();
    meeting(&new, "new meeting", "new line");
    w.sync(&new).await;
    for _ in 0..100 {
        if !crate::content::test_pull_newest_first(&w.relay, &w.key, &phone, "phone", 2).await.unwrap() {
            break;
        }
    }
    let mut titles: Vec<String> = phone.recent_meetings(100).unwrap().into_iter().map(|m| m.title).collect();
    titles.sort();
    assert_eq!(titles, ["new meeting", "old meeting"]);
}

/// The notes branch holds note rows until this library's numbers are past the relay's top for its id, and until every
/// other id with rows has announced notes or been removed. Under a new id the first holds nothing: the top is 0. The
/// second would wait for the old id for good, so the old id is marked removed, although it announced the client marker.
#[tokio::test]
async fn the_replaced_id_holds_nothing_back() {
    let w = World::new().await;
    let old = library();
    capture(&old, "old capture", 1);
    w.sync(&old).await;
    push_marker(&w.relay, &w.key, A, ROW_TYPE_CLIENT_CONTROLS_CAPABILITY).await.unwrap();
    assert_eq!(w.count(A, ROW_TYPE_DEVICE_RETIRED).await, 0, "setup");

    let new = begun_again();
    assert_eq!(w.top_seq(A2).await, 0);
    w.sync(&new).await;

    assert_eq!(w.count(A, ROW_TYPE_DEVICE_RETIRED).await, 1);
    assert!(new.replaced_device_ids().unwrap().is_empty(), "published once");
}

/// A computer added after the old id was marked as removed still gets what it sent.
#[tokio::test]
async fn a_computer_new_to_the_account_gets_both_libraries() {
    let w = World::new().await;
    let old = library();
    meeting(&old, "old meeting", "old line");
    capture(&old, "old capture", 1);
    w.sync(&old).await;
    let new = begun_again();
    meeting(&new, "new meeting", "new line");
    w.sync(&new).await;
    assert_eq!(w.count(A, ROW_TYPE_DEVICE_RETIRED).await, 1, "setup");

    let third = library_as("device-c");
    for _ in 0..3 {
        pull_content(&w.relay, &w.key, &third, "device-c").await.unwrap();
    }

    let mut titles: Vec<String> = third.recent_meetings(100).unwrap().into_iter().map(|m| m.title).collect();
    titles.sort();
    assert_eq!(titles, ["new meeting", "old meeting"]);
    assert!(third.export_items_page("capture", 0, 100).unwrap().iter().any(|r| r.body_text == "old capture"));
}
