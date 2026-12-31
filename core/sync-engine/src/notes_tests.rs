//! Notes across computers (issue 1402, task 3): two and three stores over a local relay, made-up text only.
//! Review focus numbers are the plan's.

use std::collections::BTreeSet;

use memory::{
    ClientItemKind, MeetingStatus, MeetingTrigger, NewCalendarEventItem, NewCaptureItem, NewMeeting, NewTranscriptSegment,
    Store,
};

use crate::content::{NOTES_RELEASED, OLD_NOTES_BUILD};
use crate::restore_tests::{open, restore_into_new_library, world, World, A, B};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = 3_600_000;

async fn setup() -> World {
    NOTES_RELEASED.with(|c| c.set(Some(true)));
    OLD_NOTES_BUILD.with(|c| c.set(false));
    let w = world().await;
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    w
}

/// One desktop round, then the saves still waiting out their ten seconds.
async fn round(w: &World, s: &Store, id: &str) {
    for note in s.list_notes(None, 0, 1000).unwrap() {
        s.note_editor_closed(&note.id).unwrap();
    }
    crate::content_round(&w.relay, &w.key, s, id, &|_| {}).await.unwrap();
}

async fn sync(w: &World, devices: &[(&Store, &str)]) {
    for _ in 0..3 {
        for (s, id) in devices {
            round(w, s, id).await;
        }
    }
}

/// As the build before notes synced: no marker, note rows skipped.
async fn old_round(w: &World, s: &Store, id: &str) {
    OLD_NOTES_BUILD.with(|c| c.set(true));
    crate::content_round(&w.relay, &w.key, s, id, &|_| {}).await.unwrap();
    OLD_NOTES_BUILD.with(|c| c.set(false));
}

/// `(id, text, conflict_of)` of every live note.
fn notes(s: &Store) -> BTreeSet<(String, String, Option<String>)> {
    s.list_notes(None, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|n| (n.id.clone(), s.get_note(&n.id).unwrap().unwrap().body, n.conflict_of))
        .collect()
}

fn texts(s: &Store) -> Vec<String> {
    let mut t: Vec<String> = notes(s).into_iter().map(|n| n.1).collect();
    t.sort();
    t
}

fn new(s: &Store, id: &str, body: &str) -> String {
    s.create_note(body, id, NOW).unwrap().id
}

fn save(s: &Store, device: &str, note: &str, body: &str, at: i64) {
    s.save_note(note, body, device, at).unwrap();
}

async fn count(w: &World, sql: &str) -> i64 {
    w.relay.query(sql, ()).await.unwrap().next().await.unwrap().unwrap().get(0).unwrap()
}

async fn note_rows(w: &World) -> i64 {
    count(w, "SELECT COUNT(*) FROM sync_row WHERE row_type IN ('note', 'note_topic', 'note_purged')").await
}

async fn top(w: &World) -> i64 {
    count(w, "SELECT MAX(local_seq) FROM sync_row").await
}

fn item_of(s: &Store, note: &str) -> String {
    (1..10_000i64).find(|i| s.note_id_for_item(*i).unwrap().as_deref() == Some(note)).unwrap().to_string()
}

// Review focus 1, and a clock an hour wrong.
#[tokio::test]
async fn edits_made_apart_keep_both_texts_once_and_then_stay_still() {
    let w = setup().await;
    let id = new(&w.a, A, "start");
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(texts(&w.b), ["start"]);
    save(&w.a, A, &id, "from the pc", NOW + 10);
    save(&w.b, B, &id, "from the mac", NOW - HOUR);
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(notes(&w.a), notes(&w.b));
    assert_eq!(texts(&w.a), ["from the mac", "from the pc"]);
    let before = (notes(&w.a), top(&w).await);
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!((notes(&w.a), top(&w).await), before, "nothing more is sent");
}

#[tokio::test]
async fn three_computers_end_with_every_text() {
    let w = setup().await;
    let (c, _) = open(w.dir.path(), "c.sqlite", "dev-c");
    let all = [(&w.a, A), (&w.b, B), (&c, "dev-c")];
    sync(&w, &all).await;
    let id = new(&w.a, A, "start");
    sync(&w, &all).await;
    save(&w.a, A, &id, "one", NOW + 1);
    save(&w.b, B, &id, "two", NOW + 2);
    save(&c, "dev-c", &id, "three", NOW + 3);
    sync(&w, &all).await;
    assert_eq!(texts(&w.a), ["one", "three", "two"]);
    assert_eq!(notes(&w.a), notes(&w.b));
    assert_eq!(notes(&w.a), notes(&c));
}

// Review focus 2.
#[tokio::test]
async fn a_long_autosave_offline_sends_one_row_and_makes_no_copy() {
    let w = setup().await;
    let id = new(&w.a, A, "d");
    for n in 0..40 {
        save(&w.a, A, &id, &format!("draft {n}"), NOW + n);
    }
    round(&w, &w.a, A).await;
    assert_eq!(note_rows(&w).await, 1);
    round(&w, &w.b, B).await;
    assert_eq!(texts(&w.b), ["draft 39"]);
    // Typing that goes on: the older row leaves the server once the newer one is there.
    for n in 40..43 {
        save(&w.a, A, &id, &format!("draft {n}"), NOW + n);
        sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    }
    assert_eq!(texts(&w.b), ["draft 42"]);
    assert_eq!(note_rows(&w).await, 1);
}

#[tokio::test]
async fn a_save_waits_ten_seconds_unless_the_editor_closes() {
    let w = setup().await;
    let id = new(&w.a, A, "still typing");
    crate::content_round(&w.relay, &w.key, &w.a, A, &|_| {}).await.unwrap();
    assert_eq!(note_rows(&w).await, 0);
    w.a.note_editor_closed(&id).unwrap();
    crate::content_round(&w.relay, &w.key, &w.a, A, &|_| {}).await.unwrap();
    assert_eq!(note_rows(&w).await, 1);
}

// Review focus 3.
#[tokio::test]
async fn an_older_backup_restored_and_edited_keeps_the_newer_synced_text() {
    let w = setup().await;
    let id = new(&w.a, A, "version one");
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    let (restored, _, _) = restore_into_new_library(&w, "dev-a2");
    save(&w.b, B, &id, "version two, on the mac", NOW + 100);
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    save(&restored, "dev-a2", &id, "version one, changed after the restore", NOW + 200);
    sync(&w, &[(&restored, "dev-a2"), (&w.b, B)]).await;
    assert_eq!(texts(&w.b), ["version one, changed after the restore", "version two, on the mac"]);
    assert_eq!(notes(&w.b), notes(&restored));
}

// Review focus 5, and a build without the marker loses nothing.
#[tokio::test]
async fn an_older_build_holds_notes_back_until_it_updates() {
    let w = setup().await;
    let (c, _) = open(w.dir.path(), "c.sqlite", "dev-c");
    old_round(&w, &c, "dev-c").await;
    old_round(&w, &c, "dev-c").await;
    let id = new(&w.a, A, "kept here");
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(note_rows(&w).await, 0);
    assert_eq!(w.a.notes_waiting_device_ids().unwrap(), ["dev-c"]);
    save(&w.a, A, &id, "kept here, edited", NOW + 1);
    old_round(&w, &c, "dev-c").await;
    // It updates: everything goes, including what was written while it waited.
    sync(&w, &[(&c, "dev-c"), (&w.a, A), (&w.b, B)]).await;
    assert_eq!(texts(&c), ["kept here, edited"]);
    assert_eq!(texts(&w.b), ["kept here, edited"]);
    assert!(w.a.notes_waiting_device_ids().unwrap().is_empty());
}

#[tokio::test]
async fn removing_the_device_lets_notes_sync() {
    let w = setup().await;
    let (c, _) = open(w.dir.path(), "c.sqlite", "dev-c");
    // It has the client marker already, so only notes wait for it.
    old_round(&w, &c, "dev-c").await;
    new(&w.a, A, "waiting");
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(w.a.notes_waiting_device_ids().unwrap(), ["dev-c"]);
    assert!(w.a.queue_retired_device("dev-c").unwrap());
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(texts(&w.b), ["waiting"]);
}

#[tokio::test]
async fn nothing_of_a_note_is_sent_until_notes_are_released() {
    let w = setup().await;
    NOTES_RELEASED.with(|c| c.set(Some(false)));
    let kept = new(&w.a, A, "stays");
    let gone = new(&w.a, A, "purged");
    w.a.leave_note_unfiled(&kept, NOW).unwrap();
    w.a.delete_client_item(ClientItemKind::Note, &item_of(&w.a, &gone)).unwrap();
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(note_rows(&w).await, 0);
    assert!(w.a.notes_waiting_device_ids().unwrap().is_empty());
    NOTES_RELEASED.with(|c| c.set(Some(true)));
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert_eq!(texts(&w.b), ["stays"]);
    assert!(w.b.note_was_purged(&gone).unwrap(), "the purge goes too");
}

#[tokio::test]
async fn an_ordinary_delete_leaves_no_earlier_text_on_the_server_and_an_edit_beats_it() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let id = new(&w.a, A, "first");
    let other = new(&w.a, A, "second");
    sync(&w, &both).await;
    // Both computers have sent this one's text.
    save(&w.b, B, &id, "first, from the mac", NOW + 1);
    sync(&w, &both).await;
    w.a.delete_note(&id, A, NOW + 2).unwrap();
    sync(&w, &both).await;
    let left = count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type = 'note' AND device_id = 'dev-b'").await;
    assert_eq!(left, 0, "the text the other computer sent is gone too");
    w.a.delete_note(&other, A, NOW + 1).unwrap();
    save(&w.b, B, &other, "second, edited on the mac", NOW + 2);
    sync(&w, &both).await;
    assert_eq!(texts(&w.a), ["second, edited on the mac"]);
    assert_eq!(notes(&w.a), notes(&w.b));
}

// Review focus 7.
#[tokio::test]
async fn a_client_delete_wins_over_an_edit_made_apart() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let id = new(&w.a, A, "about them");
    sync(&w, &both).await;
    // A conflict copy first, so the delete has one to take with it.
    save(&w.a, A, &id, "about them, pc", NOW + 1);
    save(&w.b, B, &id, "about them, mac", NOW + 2);
    sync(&w, &both).await;
    assert_eq!(texts(&w.a).len(), 2);
    save(&w.b, B, &id, "edited while it was being deleted", NOW + 3);
    w.a.delete_client_item(ClientItemKind::Note, &item_of(&w.a, &id)).unwrap();
    sync(&w, &both).await;
    sync(&w, &both).await;
    assert!(texts(&w.a).is_empty() && texts(&w.b).is_empty());
    assert!(w.b.note_was_purged(&id).unwrap());
    assert_eq!(count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type IN ('note', 'note_topic')").await, 0);
    assert!(count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type = 'note_purged'").await > 0);
}

#[tokio::test]
async fn links_and_the_delete_of_a_link_follow_the_note() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let topic = w.a.create_seed_topic("Harbour", &[], None).unwrap();
    let id = new(&w.a, A, "tide times");
    w.a.file_note(&id, &topic.key, NOW).unwrap();
    sync(&w, &both).await;
    let keys = |s: &Store| s.note_topics(&id).unwrap().into_iter().map(|t| t.key).collect::<Vec<_>>();
    assert_eq!(keys(&w.b), [topic.key.clone()]);
    w.b.unfile_note(&id, &topic.key, NOW + 5).unwrap();
    sync(&w, &both).await;
    assert!(keys(&w.a).is_empty());
}

#[tokio::test]
async fn an_editor_that_saves_after_a_pull_keeps_both() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let id = new(&w.a, A, "loaded");
    sync(&w, &both).await;
    let _ = memory::notes::take_changed_note_ids();
    save(&w.b, B, &id, "from the mac", NOW + 1);
    sync(&w, &both).await;
    assert!(memory::notes::take_changed_note_ids().contains(&id));
    w.a.save_note_from(&id, "loaded", "typed on the pc", A, NOW + 2).unwrap();
    sync(&w, &both).await;
    assert_eq!(texts(&w.b), ["from the mac", "typed on the pc"]);
    assert_eq!(notes(&w.a), notes(&w.b));
}

#[tokio::test]
async fn start_fresh_sends_every_note_link_and_delete_again() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let topic = w.a.create_seed_topic("Harbour", &[], None).unwrap();
    let kept = new(&w.a, A, "kept");
    w.a.file_note(&kept, &topic.key, NOW).unwrap();
    let deleted = new(&w.a, A, "deleted");
    let purged = new(&w.a, A, "purged");
    sync(&w, &both).await;
    w.a.delete_note(&deleted, A, NOW + 1).unwrap();
    w.a.delete_client_item(ClientItemKind::Note, &item_of(&w.a, &purged)).unwrap();
    sync(&w, &both).await;

    w.relay.execute("DELETE FROM sync_row", ()).await.unwrap();
    w.a.begin_start_fresh_repush().unwrap();
    w.a.reset_sync_pull_cursors().unwrap();
    w.b.reset_sync_pull_cursors().unwrap();
    sync(&w, &both).await;
    let (c, _) = open(w.dir.path(), "c.sqlite", "dev-c");
    sync(&w, &[(&c, "dev-c"), (&w.a, A), (&w.b, B)]).await;
    assert_eq!(texts(&c), ["kept"]);
    assert_eq!(c.note_topics(&kept).unwrap().len(), 1);
    assert!(c.note_was_purged(&purged).unwrap());
    assert!(c.restore_note(&deleted, "deleted", "dev-c", NOW + 9).is_ok(), "the delete went as a delete");
}

fn meeting(s: &Store, device: &str, title: &str) {
    s.insert_meeting(&NewMeeting {
        device_id: device.to_string(),
        start_unix_ms: NOW,
        end_unix_ms: Some(NOW + 1000),
        title: title.to_string(),
        attendees: vec![],
        trigger: MeetingTrigger::Manual,
        audio_path: None,
        status: MeetingStatus::Completed,
    })
    .unwrap();
}

fn meeting_titles(s: &Store) -> BTreeSet<String> {
    s.recent_meetings(100).unwrap().into_iter().map(|m| m.title).collect()
}

/// What a computer holds: every meeting, line, capture, calendar event and note, with its text.
fn held(s: &Store) -> BTreeSet<String> {
    let mut out: BTreeSet<String> = meeting_titles(s).into_iter().map(|t| format!("meeting {t}")).collect();
    for kind in ["transcript", "capture", "calendar_event"] {
        for r in s.export_items_page(kind, 0, 1000).unwrap() {
            out.insert(format!("{kind} {:?} {}", r.title, r.body_text));
        }
    }
    out.extend(texts(s).into_iter().map(|t| format!("note {t}")));
    out
}

/// A meeting with a line, a capture and a calendar event, all naming `tag`.
fn activity(s: &Store, device: &str, tag: &str) {
    meeting(s, device, &format!("{tag} meeting"));
    let id = s.recent_meetings(100).unwrap().into_iter().find(|m| m.title == format!("{tag} meeting")).unwrap().id;
    s.insert_transcript_segments(&[NewTranscriptSegment {
        meeting_id: id,
        start_cs: 0,
        speaker_label: "S1".into(),
        text: format!("{tag} line"),
    }])
    .unwrap();
    s.insert_capture_item(&NewCaptureItem {
        device_id: device.into(),
        ts_unix_ms: NOW,
        app_bundle_id: "com.example.app".into(),
        window_title: format!("{tag} window"),
        url: None,
        text: format!("{tag} capture"),
        hash: tag.bytes().map(i64::from).sum::<i64>() * 31 + tag.len() as i64,
        source: "ax".into(),
    })
    .unwrap();
    s.upsert_calendar_event_items(&[NewCalendarEventItem {
        device_id: device.into(),
        source: "google_calendar".into(),
        external_id: format!("{tag} event"),
        ts_unix_ms: NOW,
        title: format!("{tag} event"),
        actors: vec![],
    }])
    .unwrap();
}

/// Delete everything is this computer only: a new, empty library under the same device id. Returns what the other
/// computer holds afterwards, but for its notes.
async fn after_delete_everything(released: bool) -> BTreeSet<String> {
    let w = setup().await;
    NOTES_RELEASED.with(|c| c.set(Some(released)));
    let both = [(&w.a, A), (&w.b, B)];
    let from_a = new(&w.a, A, "written on the pc");
    let from_b = new(&w.b, B, "written on the mac");
    for n in 0..3 {
        activity(&w.a, A, &format!("pc {n}"));
    }
    activity(&w.b, B, "mac");
    sync(&w, &both).await;
    let before = held(&w.b);
    assert!(before.iter().any(|h| h == "meeting pc 0 meeting"), "{before:?}");
    assert!(before.iter().any(|h| h.contains("pc 0 line")) && before.iter().any(|h| h.contains("pc 0 capture")));

    let (emptied, _) = open(w.dir.path(), "a-emptied.sqlite", A);
    sync(&w, &[(&emptied, A), (&w.b, B)]).await;
    activity(&emptied, A, "after");
    let again = new(&emptied, A, "after emptying");
    let sent = note_rows(&w).await;
    sync(&w, &[(&emptied, A), (&w.b, B)]).await;
    let now = held(&w.b);
    assert!(before.is_subset(&now), "the other computer lost {:?}", before.difference(&now).collect::<Vec<_>>());
    assert!(!w.b.note_was_purged(&from_a).unwrap());
    assert_eq!(count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type = 'note_purged'").await, 0);
    if released {
        // It receives the other computer's note again. Its own new one is held, not counted as sent: peers have
        // read past this library's numbers and would never see it.
        assert!(emptied.get_note(&from_b).unwrap().is_some());
        assert_eq!(note_rows(&w).await, sent);
        // Once its numbers are past what the server holds, it goes. (Set by hand here: nothing raises them.)
        emptied.raise_local_seq_floor(top(&w).await + 1).unwrap();
        sync(&w, &[(&emptied, A), (&w.b, B)]).await;
        assert!(w.b.get_note(&again).unwrap().is_some());
        assert!(before.is_subset(&held(&w.b)));
    }
    now.into_iter().filter(|h| !h.starts_with("note ")).collect()
}

/// The peer keeps everything it had, and releasing notes changes nothing about the rest.
#[tokio::test]
async fn delete_everything_takes_nothing_from_the_other_computer() {
    assert_eq!(after_delete_everything(true).await, after_delete_everything(false).await);
}

/// A computer can send an edit after the purge was made and before it hears of it: that row goes too.
#[tokio::test]
async fn a_row_sent_after_a_purge_was_made_still_leaves_the_server() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let id = new(&w.a, A, "about them");
    sync(&w, &both).await;
    w.a.delete_client_item(ClientItemKind::Note, &item_of(&w.a, &id)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20));
    save(&w.b, B, &id, "typed before hearing of it", NOW + 1);
    w.b.note_editor_closed(&id).unwrap();
    crate::outbox::dispatch_outbox(&w.relay, &w.key, &w.b, B).await.unwrap();
    assert!(count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type = 'note' AND device_id = 'dev-b'").await > 0);
    sync(&w, &both).await;
    sync(&w, &both).await;
    assert!(texts(&w.a).is_empty() && texts(&w.b).is_empty());
    assert_eq!(count(&w, "SELECT COUNT(*) FROM sync_row WHERE row_type = 'note'").await, 0);
}

/// Both send, both pull, each resolves alone, and only then do they exchange what they made of it.
#[tokio::test]
async fn two_computers_that_resolve_alone_agree_and_stay_still() {
    let w = setup().await;
    let both = [(&w.a, A), (&w.b, B)];
    let id = new(&w.a, A, "start");
    sync(&w, &both).await;
    save(&w.a, A, &id, "from the pc", NOW + 1);
    save(&w.b, B, &id, "vom Mac", NOW + 2);
    for (s, device) in both {
        s.note_editor_closed(&id).unwrap();
        crate::outbox::dispatch_outbox(&w.relay, &w.key, s, device).await.unwrap();
    }
    for (s, device) in both {
        crate::content::pull_content(&w.relay, &w.key, s, device).await.unwrap();
        assert_eq!(texts(s), ["from the pc", "vom Mac"], "resolved alone");
    }
    assert_eq!(notes(&w.a), notes(&w.b));
    sync(&w, &both).await;
    let before = (notes(&w.a), top(&w).await);
    sync(&w, &both).await;
    assert_eq!((notes(&w.a), top(&w).await), before);
}

/// What the cloud runner does: it pulls only what its routines may read, and notes are not among it.
#[tokio::test]
async fn a_pull_limited_to_other_row_types_takes_no_notes() {
    let w = setup().await;
    let topic = w.a.create_seed_topic("Harbour", &[], None).unwrap();
    let id = new(&w.a, A, "tide times");
    w.a.file_note(&id, &topic.key, NOW).unwrap();
    sync(&w, &[(&w.a, A), (&w.b, B)]).await;
    assert!(note_rows(&w).await > 0);
    let runner = Store::open_in_memory().unwrap();
    let options = crate::PullOptions { row_type_allowlist: Some(vec!["meeting".into()]), ..Default::default() };
    crate::pull_only_with_connection(&w.relay, &w.key, &runner, "runner", &options).await.unwrap();
    assert!(notes(&runner).is_empty());
}
