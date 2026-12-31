use std::sync::Arc;

use rusqlite::params;

use crate::embedding::{Embedder, EmbeddingError};
use crate::notes::NoteError;
use crate::topics::seeds::TopicSeedPayload;
use crate::{Store, EMBEDDING_DIM};

const DEV: &str = "pc-1";
const NOW: i64 = 1_800_000_000_000;

/// Text about a thing points one way; everything else points where nothing else does.
struct Marker;

fn marker_vec(text: &str) -> Vec<f32> {
    let t = text.to_lowercase();
    let mut v = vec![0f32; EMBEDDING_DIM];
    let hit = ["offsite", "venue", "boat", "engine"];
    for (i, w) in hit.iter().enumerate() {
        if t.contains(w) {
            v[i / 2] = 1.0;
        }
    }
    if v.iter().all(|x| *x == 0.0) {
        v[2 + crate::topics::fnv1a(t.bytes()) as usize % 300] = 1.0;
    }
    v
}

impl Embedder for Marker {
    fn embed(&self, text: &str) -> Result<Vec<f32>, EmbeddingError> {
        Ok(marker_vec(text))
    }
    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

fn store() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open_with_embedder(&dir.path().join("n.sqlite"), Arc::new(Marker)).unwrap();
    s.set_own_device_id(DEV);
    (dir, s)
}

fn count(s: &Store, sql: &str) -> i64 {
    s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
}

fn note(s: &Store, body: &str) -> String {
    s.create_note(body, DEV, NOW).unwrap().id
}

fn names(s: &Store, note: &str) -> Vec<String> {
    s.note_topics(note).unwrap().into_iter().map(|t| t.name).collect()
}

fn run(s: &Store) {
    while crate::topics::run_topic_batch(s, 50).unwrap() {}
}

fn words(start: &str) -> String {
    format!("{start} {}", "and then some more words ".repeat(5))
}

/// A note's memberships, as `(topic id, origin)`.
fn members(s: &Store, note: &str) -> Vec<(i64, String)> {
    s.conn
        .prepare(
            "SELECT m.topic_id, m.origin FROM items i JOIN topic_source s ON s.kind = 'note' AND s.ref_id = i.id \
             JOIN topic_member m ON m.source_id = s.id WHERE i.external_id = ?1 AND m.origin != 'removed' ORDER BY 1",
        )
        .unwrap()
        .query_map([note], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

#[test]
fn a_note_is_filed_under_two_topics_and_taken_out_of_one() {
    let (_d, s) = store();
    let b = s.create_seed_topic("Birch", &[], None).unwrap();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let n = note(&s, "lunch");
    s.file_note(&n, &b.key, NOW).unwrap();
    s.file_note(&n, &a.key, NOW).unwrap();
    s.file_note(&n, &a.key, NOW + 5).unwrap();
    assert_eq!(names(&s, &n), ["Acme", "Birch"]);
    assert_eq!(count(&s, "SELECT MAX(updated_ms) FROM note_topic"), NOW, "filing twice writes nothing");
    assert_eq!(members(&s, &n), [(b.topic_id, "user".into()), (a.topic_id, "user".into())]);
    for t in [&a, &b] {
        let (notes, total) = s.topic_notes(t.topic_id, 10).unwrap();
        assert_eq!((notes[0].id.as_str(), total), (n.as_str(), 1));
    }
    s.unfile_note(&n, &a.key, NOW + 10).unwrap();
    assert_eq!(names(&s, &n), ["Birch"]);
    assert_eq!(members(&s, &n), [(b.topic_id, "user".into())]);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM note_topic WHERE present = 0"), 1, "the removal is kept, for sync");
}

#[test]
fn unknown_notes_and_topics_are_refused() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let gone = note(&s, "soon gone");
    s.delete_note(&gone, DEV, NOW).unwrap();
    let n = note(&s, "here");
    assert!(matches!(s.file_note("nope", &a.key, NOW), Err(NoteError::NotFound)));
    assert!(matches!(s.file_note(&gone, &a.key, NOW), Err(NoteError::NotFound)));
    assert!(matches!(s.note_topics(&gone), Err(NoteError::NotFound)));
    assert!(matches!(s.suggest_topic(&gone), Err(NoteError::NotFound)));
    assert!(matches!(s.leave_note_unfiled(&gone, NOW), Err(NoteError::NotFound)));
    assert!(matches!(s.file_note(&n, "nope", NOW), Err(NoteError::UnknownTopic)));
    assert!(matches!(s.unfile_note(&n, "nope", NOW), Err(NoteError::UnknownTopic)));
    assert!(matches!(s.topic_notes(999, 5), Err(NoteError::UnknownTopic)));
    s.delete_seed_topic(&a.key).unwrap();
    assert!(matches!(s.file_note(&n, &a.key, NOW), Err(NoteError::UnknownTopic)));
    assert_eq!(count(&s, "SELECT COUNT(*) FROM note_topic"), 0);
}

#[test]
fn a_deleted_topic_keeps_its_links_and_gives_them_back() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let n = note(&s, "about the order");
    s.file_note(&n, &a.key, NOW).unwrap();
    s.delete_seed_topic(&a.key).unwrap();
    assert!(names(&s, &n).is_empty());
    assert!(matches!(s.topic_notes(a.topic_id, 5), Err(NoteError::UnknownTopic)));
    assert!(s.list_notes(None, 0, 10).unwrap()[0].topic_keys.is_empty());
    assert_eq!(count(&s, "SELECT COUNT(*) FROM note_topic WHERE present = 1"), 1);
    // Undone on another computer: the same key, newer.
    let back = TopicSeedPayload {
        key: a.key.clone(),
        name: "Acme".into(),
        aliases: vec!["Acme".into()],
        kind: None,
        merged_into_key: None,
        deleted: false,
        updated_at_unix_ms: i64::MAX / 2,
        exclude_hosted: None,
        keep_months: None,
        control_updated_at_unix_ms: None,
        purged: false,
    };
    s.apply_synced_topic_seed(&back).unwrap();
    assert_eq!(names(&s, &n), ["Acme"]);
    assert_eq!(members(&s, &n).len(), 1);
    assert_eq!(s.topic_notes(a.topic_id, 5).unwrap().1, 1);
}

#[test]
fn notes_follow_a_topic_through_two_merges() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let b = s.create_seed_topic("Birch", &[], None).unwrap();
    let c = s.create_seed_topic("Cedar", &[], None).unwrap();
    let n = note(&s, "about the order");
    s.file_note(&n, &a.key, NOW).unwrap();
    s.merge_topics(b.topic_id, a.topic_id).unwrap();
    assert_eq!(names(&s, &n), ["Birch"]);
    s.merge_topics(c.topic_id, b.topic_id).unwrap();
    assert_eq!(names(&s, &n), ["Cedar"]);
    assert_eq!(s.list_notes(None, 0, 10).unwrap()[0].topic_keys, [c.key.clone()]);
    for id in [a.topic_id, b.topic_id, c.topic_id] {
        assert_eq!(s.topic_notes(id, 5).unwrap().1, 1);
    }
    // A key that was merged away still names the topic it became.
    s.file_note(&n, &a.key, NOW + 1).unwrap();
    assert_eq!(count(&s, "SELECT COUNT(*) FROM note_topic WHERE present = 1"), 1);
    s.unfile_note(&n, &c.key, NOW + 2).unwrap();
    assert!(names(&s, &n).is_empty());
    assert!(members(&s, &n).is_empty());
}

#[test]
fn the_list_has_titles_previews_and_search() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let old = s.create_note("\n Ferry times \nnine and\n\n  Noon", DEV, 1).unwrap();
    let new = s.create_note(&format!("Grüße\n{}", "x ".repeat(400)), DEV, 2).unwrap();
    s.file_note(&old.id, &a.key, NOW).unwrap();
    let list = s.list_notes(None, 0, 10).unwrap();
    assert_eq!(list.iter().map(|n| n.id.as_str()).collect::<Vec<_>>(), [new.id.as_str(), old.id.as_str()]);
    assert_eq!((list[1].title.as_str(), list[1].preview.as_str()), ("Ferry times", "nine and Noon"));
    assert_eq!(list[1].topic_keys, [a.key.clone()]);
    assert!(list[0].preview.chars().count() <= 201 && list[0].preview.ends_with('\u{2026}'));
    let found = |q: &str| s.list_notes(Some(q), 0, 10).unwrap().into_iter().map(|n| n.id).collect::<Vec<_>>();
    assert_eq!(found("noon FERRY"), [old.id.clone()]);
    assert_eq!(found("GRÜSSE grüße"), Vec::<String>::new());
    assert_eq!(found("GRÜ"), [new.id.clone()]);
    assert_eq!(found("  ").len(), 2);
    assert_eq!(s.list_notes(None, 1, 10).unwrap()[0].id, old.id);
    assert_eq!(s.list_notes(Some("e"), 1, 10).unwrap()[0].id, old.id);
    assert!(!format!("{list:?}").contains("Ferry"));
    let item: i64 = s.conn.query_row("SELECT id FROM items WHERE kind = 'note' AND external_id = ?1", [&old.id], |r| r.get(0)).unwrap();
    assert_eq!(s.note_id_for_item(item).unwrap(), Some(old.id));
    assert_eq!(s.note_id_for_item(item + 100).unwrap(), None);
}

#[test]
fn the_index_reads_notes_and_reads_them_again_after_an_edit() {
    let (_d, s) = store();
    let n = note(&s, "first words");
    run(&s);
    let text = |s: &Store| -> Vec<(String, i64)> {
        s.conn
            .prepare("SELECT t.text, s.noise FROM topic_source s JOIN topic_source_text t ON t.source_id = s.id WHERE s.kind = 'note'")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    assert_eq!(text(&s), [("first words\nfirst words".to_string(), 1)]);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source_vec"), 1);
    s.save_note(&n, "second words", DEV, NOW + 1).unwrap();
    run(&s);
    assert_eq!(text(&s), [("second words\nsecond words".to_string(), 1)]);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source_vec"), 1);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM entity_mention"), 0);
}

#[test]
fn a_deleted_note_leaves_the_index_and_undo_files_it_again() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let n = note(&s, "about the order");
    s.file_note(&n, &a.key, NOW).unwrap();
    let gone = s.delete_note(&n, DEV, NOW).unwrap();
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source WHERE kind = 'note'"), 0);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_member"), 0);
    assert_eq!(s.topic_notes(a.topic_id, 5).unwrap(), (vec![], 0));
    s.restore_note(&n, &gone.body, DEV, NOW + 1).unwrap();
    run(&s);
    assert_eq!(names(&s, &n), ["Acme"]);
    assert_eq!(members(&s, &n), [(a.topic_id, "user".into())]);
}

#[test]
fn notes_written_by_an_earlier_build_are_queued_at_the_next_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("n.sqlite");
    {
        let s = Store::open_with_embedder(&path, Arc::new(Marker)).unwrap();
        note(&s, "from before");
        // What a build without the triggers left behind: the note, and nothing queued or indexed.
        s.conn.execute_batch("DELETE FROM topic_dirty; DELETE FROM topic_source;").unwrap();
        s.conn.pragma_update(None, "user_version", 0).unwrap();
    }
    let s = Store::open_with_embedder(&path, Arc::new(Marker)).unwrap();
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_dirty WHERE kind = 'note'"), 1);
    run(&s);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source WHERE kind = 'note'"), 1);
}

/// A note-kind row that is not one of the notes must not stop the index.
#[test]
fn another_row_of_kind_note_does_not_stop_the_index() {
    let (_d, s) = store();
    s.conn.execute("INSERT INTO items (device_id, kind, ts_unix_ms, body_text) VALUES ('d', 'note', 1, 'b')", []).unwrap();
    s.conn.execute("INSERT INTO topic_dirty VALUES ('note', last_insert_rowid())", []).unwrap();
    run(&s);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_dirty"), 0);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source"), 0);
}

/// An email with a note's words: what the queues below do take, so their leaving the note out means something.
fn email(s: &Store, text: &str) {
    s.conn
        .execute(
            "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, refs, external_id) \
             VALUES ('d', 'email', 'imap', ?1, json_array('a@x.com', 'b@y.com'), ?2, ?2, '{}', 'm1')",
            params![crate::now_unix_ms(), text],
        )
        .unwrap();
}

/// The judge is a hosted service and step extraction is a hosted model: neither is ever offered a note.
#[test]
fn a_note_is_never_queued_for_the_judge() {
    let (_d, s) = store();
    let unfiled = note(&s, &words("Acme and Birch both want the Offsite"));
    s.create_seed_topic("Birch", &[], None).unwrap();
    run(&s);
    s.create_topic_and_file("Offsite", &unfiled, NOW).unwrap();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    email(&s, &words("Acme and Birch both want the Offsite"));
    run(&s);
    s.update_seed_topic(&a.key, "Acme", &["want".into()], None).unwrap();
    s.save_note(&unfiled, &words("Acme Birch Offsite again"), DEV, NOW + 1).unwrap();
    run(&s);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source WHERE kind = 'note'"), 1);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_judge_todo"), 1, "the email alone");
}

#[test]
fn a_note_is_never_queued_to_be_judged_again() {
    let (_d, s) = store();
    let n = note(&s, &words("the Offsite venue"));
    email(&s, &words("the Offsite venue"));
    run(&s);
    s.create_topic_and_file("Offsite", &n, NOW).unwrap();
    let v = s.create_seed_topic("Venue", &[], None).unwrap();
    s.update_seed_topic(&v.key, "Venue", &["the".into()], None).unwrap();
    run(&s);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_rejudge"), 1, "the email alone");
}

#[test]
fn a_note_is_never_read_for_steps() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let n = note(&s, &words("Acme: I will send the quote by Friday"));
    s.file_note(&n, &a.key, NOW).unwrap();
    run(&s);
    assert!(s.next_step_sources(10).unwrap().is_empty());
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_member"), 1, "it is filed, and still not read");
    email(&s, &words("Acme: I will send the quote by Friday"));
    run(&s);
    assert_eq!(s.next_step_sources(10).unwrap().len(), 1, "the email alone");
}

#[test]
fn notes_are_never_grouped_into_automatic_topics() {
    let (_d, s) = store();
    for i in 0..6 {
        note(&s, &words(&format!("Project Falcon launch review {i} with Dana Reyes about the offsite")));
    }
    run(&s);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic"), 0);
    assert_eq!(count(&s, "SELECT COUNT(*) FROM topic_source WHERE kind = 'note' AND noise = 1"), 6);
}

#[test]
fn the_topic_page_lists_its_notes_apart_from_its_other_items() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let before = s.topic_page(a.topic_id, NOW).unwrap().unwrap();
    assert_eq!((before.notes.len(), before.notes_total), (0, 0));
    for i in 0..22 {
        let n = s.create_note(&format!("zorbnote {i}\nbody"), DEV, NOW + i).unwrap();
        s.file_note(&n.id, &a.key, NOW).unwrap();
    }
    run(&s);
    let page = s.topic_page(a.topic_id, NOW + 100).unwrap().unwrap();
    assert_eq!((page.notes.len(), page.notes_total), (20, 22));
    assert_eq!(page.notes[0].title, "zorbnote 21", "newest edit first");
    assert_eq!((page.recent.len(), page.recent_total), (0, 0));
    assert_eq!(s.list_seed_topics().unwrap()[0].item_count, 0);
    assert!(s.seed_members(&a.key).unwrap().is_empty());
    let snap = s.build_topic_page_snapshot(a.topic_id, "MacBook", NOW + 100).unwrap().unwrap();
    assert!(!serde_json::to_string(&snap).unwrap().contains("zorbnote"), "phones' snapshots carry no notes");
}

/// With the Notes switch off, filing one changes nothing on Home, nor in the Topics list.
#[test]
fn with_notes_off_filing_leaves_home_and_the_topics_list_alone() {
    crate::topics::threads::NOTES.with(|c| c.set(Some(false)));
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    s.conn
        .execute("INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms) VALUES ('email', 9, 1, 'old', 1)", [])
        .unwrap();
    s.conn
        .execute("INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, last_insert_rowid(), 'user')", params![a.topic_id])
        .unwrap();
    // An open step of mine on a topic quiet for over 60 days is not counted; a note must not wake it.
    s.conn
        .execute(
            "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, \
             asked_at_unix_ms, updated_at_unix_ms) VALUES ('s1', ?1, 'k', 'email', 't', 'send it', 'mine', 1, 1)",
            [&a.key],
        )
        .unwrap();
    let home = |s: &Store| format!("{:?}", s.client_threads(NOW - 1_000, NOW + 1_000, NOW + 100).unwrap());
    let list = |s: &Store| format!("{:?}", s.topic_page_list(NOW).unwrap());
    let before = (home(&s), list(&s));
    let n = note(&s, "new today");
    s.file_note(&n, &a.key, NOW).unwrap();
    assert_eq!(list(&s), before.1);
    assert_eq!(home(&s), before.0);
}

#[test]
fn a_new_topic_is_made_and_filed_in_one_step() {
    let (_d, s) = store();
    let n = note(&s, "about the order");
    let made = s.create_topic_and_file("  Offsite 2027 ", &n, NOW).unwrap();
    assert!(!made.existed);
    assert_eq!(made.topic.name, "Offsite 2027");
    assert_eq!(names(&s, &n), ["Offsite 2027"]);
    for same in ["offsite 2027", " OFFSITE  2027", "Offsite2027"] {
        let m = note(&s, "another");
        let got = s.create_topic_and_file(same, &m, NOW).unwrap();
        assert!(got.existed, "{same}");
        assert_eq!(got.topic, made.topic);
        assert_eq!(names(&s, &m), ["Offsite 2027"]);
    }
    assert_eq!(s.list_seed_topics().unwrap().len(), 1);
    assert!(matches!(s.create_topic_and_file(" \n", &n, NOW), Err(NoteError::EmptyName)));
    assert!(matches!(s.create_topic_and_file("Cedar", "nope", NOW), Err(NoteError::NotFound)));
    assert_eq!(s.list_seed_topics().unwrap().len(), 1);
}

#[test]
fn a_failure_while_filing_under_a_new_topic_leaves_no_topic() {
    let (_d, s) = store();
    let n = note(&s, "about the order");
    let sent = s.list_outbox_operations().unwrap().len();
    super::FAIL_AFTER_TOPIC.with(|f| f.set(true));
    assert!(s.create_topic_and_file("Cedar", &n, NOW).is_err());
    super::FAIL_AFTER_TOPIC.with(|f| f.set(false));
    for t in ["topic", "topic_seed", "note_topic"] {
        assert_eq!(count(&s, &format!("SELECT COUNT(*) FROM {t}")), 0, "{t}");
    }
    assert_eq!(s.list_outbox_operations().unwrap().len(), sent);
}

#[test]
fn a_topic_is_suggested_by_name_then_by_meaning() {
    let (_d, s) = store();
    let venue = s.create_seed_topic("Offsite", &[], None).unwrap();
    let acme = s.create_seed_topic("Acme", &["Roadrunner Co".into()], None).unwrap();
    let suggested = |body: &str| s.suggest_topic(&note(&s, body)).unwrap().map(|t| t.topic_id);
    assert_eq!(suggested(&words("call ROADRUNNER co about the venue")), Some(acme.topic_id), "a name beats meaning");
    assert_eq!(suggested(&words("need a venue near the airport")), Some(venue.topic_id));
    assert_eq!(suggested(&words("nothing of the kind here")), None);
    assert_eq!(suggested("Acme"), None, "under 20 words");
    assert_eq!(suggested(&"Acme ".repeat(19)), None);
    assert_eq!(suggested(&"Acme ".repeat(20)), Some(acme.topic_id));
}

#[test]
fn a_suggestion_stops_once_filed_or_left_unfiled_and_starts_again_when_the_topic_goes() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    let b = s.create_seed_topic("Birch", &[], None).unwrap();
    let body = words("Acme and also Birch");
    let filed = note(&s, &body);
    s.file_note(&filed, &b.key, NOW).unwrap();
    assert_eq!(s.suggest_topic(&filed).unwrap(), None, "filed");
    s.delete_seed_topic(&b.key).unwrap();
    assert_eq!(s.suggest_topic(&filed).unwrap().unwrap().topic_id, a.topic_id, "its topic went");

    let left = note(&s, &body);
    s.leave_note_unfiled(&left, NOW).unwrap();
    s.leave_note_unfiled(&left, NOW + 1).unwrap();
    assert_eq!(s.suggest_topic(&left).unwrap(), None);
    assert!(names(&s, &left).is_empty());
    assert!(s.list_notes(None, 0, 10).unwrap().iter().all(|n| n.id != left || n.topic_keys.is_empty()));

    // A topic the person took the note out of is not offered again.
    let out = note(&s, &words("about Acme"));
    s.file_note(&out, &a.key, NOW).unwrap();
    s.unfile_note(&out, &a.key, NOW + 1).unwrap();
    assert_eq!(s.suggest_topic(&out).unwrap(), None);
}

/// Excluding and forgetting read the links; filing and unfiling must change what they see.
#[test]
fn filing_under_an_excluded_client_hides_the_note_and_unfiling_shows_it_again() {
    let (_d, s) = store();
    let a = s.create_seed_topic("Acme", &[], None).unwrap();
    s.set_client_control(&a.key, &crate::topics::client_controls::ClientControl { exclude_hosted: true, keep_months: None })
        .unwrap();
    let n = note(&s, "lunch on Friday");
    let item: i64 = s.conn.query_row("SELECT id FROM items WHERE kind = 'note' AND external_id = ?1", [&n], |r| r.get(0)).unwrap();
    let hidden = |s: &Store| s.excluded_material_with(&|_| false).unwrap().items.contains(&item);
    assert!(!hidden(&s));
    s.file_note(&n, &a.key, NOW).unwrap();
    assert!(hidden(&s));
    s.unfile_note(&n, &a.key, NOW + 1).unwrap();
    assert!(!hidden(&s));
    let other = s.create_seed_topic("Birch", &[], None).unwrap();
    s.file_note(&n, &other.key, NOW + 2).unwrap();
    assert!(!hidden(&s));
    s.merge_topics(a.topic_id, other.topic_id).unwrap();
    assert!(hidden(&s), "merged into the excluded client");
}

/// The made-up notes [`super::SUGGEST_NEARNESS`] was set on, with the topic each belongs to.
const LABELLED: &[(Option<&str>, &str)] = &[
    (Some("Offsite 2027"), "Need a venue near the airport with a room for thirty people and dinner on the first night. Ask Dana about the budget and whether two nights are enough for the team."),
    (Some("Offsite 2027"), "Agenda ideas for the team retreat: a morning on planning next year, an afternoon walk, then group dinner. Somebody should book the bus from the hotel and check dietary needs."),
    (Some("Website redesign"), "The landing page loads slowly and the pricing table is confusing on phones. Draft new headings, pick two photos, and send the mockups to marketing before we change any of the pages."),
    (Some("Website redesign"), "Visitors leave the home page within seconds. Try a shorter headline, move the sign up button above the fold and remove the carousel nobody clicks on."),
    (Some("Hiring"), "Second interview with the backend candidate went well. Strong on databases, weaker on testing. Check two references this week and prepare an offer with the salary range we agreed."),
    (Some("Hiring"), "We received forty applications for the designer role. Shortlist eight, schedule phone screens next week and write the same five questions so every person is judged the same way."),
    (Some("Office move"), "The new lease starts in March. Get three quotes from movers, label the desks, order the internet line early and tell the post office about the change of address."),
    (Some("Quarterly budget"), "Spending on cloud services is up eighteen percent against forecast. Cut unused seats, move the travel line into next quarter and send finance the revised numbers on Monday."),
    (Some("Mobile app launch"), "Beta testers report the app crashes when they rotate the screen. Fix that before submitting to the store, then write the release description and take new screenshots."),
    (Some("Customer support"), "The ticket queue doubled after the update. Several people are angry about refunds taking two weeks. Write a standard reply and agree who answers urgent messages at the weekend."),
    (Some("Office move"), "Der neue Mietvertrag beginnt im März. Wir brauchen drei Angebote von Umzugsfirmen, müssen die Schreibtische beschriften und den Internetanschluss rechtzeitig bestellen, bevor alle umziehen."),
    (Some("Hiring"), "La segunda entrevista con la candidata fue muy bien. Hay que pedir referencias esta semana y preparar la oferta con el salario que acordamos antes de que acepte otro trabajo."),
    (None, "Slow cooker stew: brown the beef first, add carrots, onions and a little red wine, then leave it on low for eight hours and season with thyme at the very end."),
    (None, "Car is making a rattling noise from the back left wheel when going over bumps. Book the garage for Thursday and ask them to check the tyres and brakes too."),
    (None, "Book idea: a lighthouse keeper who finds letters in bottles from the same stranger over forty years and slowly works out that they were written by her own mother."),
    (None, "Dentist on the twelfth at nine. Remember to ask about the sensitive tooth on the upper right and whether the night guard needs replacing after two years of use."),
    (None, "School concert is Friday evening. She needs a white shirt and black shoes, and we promised to bring cups and juice for the interval so leave work a bit earlier."),
    (None, "Running plan for the half marathon: three easy runs a week, one long run on Sunday that grows by a kilometre each time, and rest completely the week before."),
    (None, "Gift ideas for dad's birthday: a proper whetstone, the gardening gloves he keeps mentioning, or tickets to the steam railway with lunch included for both of them."),
    (None, "Thinking again about why meetings drift. People arrive without having read anything, nobody says what decision is needed, and we end by agreeing to talk about it later."),
    (None, "Password manager migration: export the old vault, import it, check the two factor codes came across and then delete the exported file from the downloads folder for good."),
];

const LABELLED_TOPICS: &[&str] =
    &["Offsite 2027", "Website redesign", "Hiring", "Office move", "Quarterly budget", "Mobile app launch", "Customer support"];

/// Sets the suggestion threshold with the real local model, on made-up notes: no suggestion may be
/// wrong, and some right ones must be offered. Prints each note's nearest topics.
#[test]
#[ignore] // needs real model files in core/memory/models
fn suggestion_threshold_on_made_up_notes() {
    let dir = tempfile::tempdir().unwrap();
    let models = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("models");
    let s = Store::open(&dir.path().join("n.sqlite"), &models).unwrap();
    let topics: Vec<i64> = LABELLED_TOPICS.iter().map(|t| s.create_seed_topic(t, &[], None).unwrap().topic_id).collect();
    let (mut right, mut wrong, mut lowest_right, mut highest_wrong) = (0, Vec::new(), 1.0f64, 0.0f64);
    for (want, body) in LABELLED {
        assert!(body.split_whitespace().count() >= super::MIN_WORDS, "{body}");
        let vec = s.embed_passage(body).unwrap();
        let mut near: Vec<(f64, &str)> = topics
            .iter()
            .zip(LABELLED_TOPICS)
            .map(|(id, name)| {
                let blob: Vec<u8> = s.conn.query_row("SELECT vec FROM topic_seed WHERE topic_id = ?1", [id], |r| r.get(0)).unwrap();
                (crate::topics::cluster::cos(&vec, &crate::topics::cluster::unblob(&blob)), *name)
            })
            .collect();
        near.sort_by(|a, b| b.0.total_cmp(&a.0));
        println!("{:>18} | {:.3} {} | {:.3} {} | {}", want.unwrap_or("-"), near[0].0, near[0].1, near[1].0, near[1].1, &body[..30]);
        if Some(near[0].1) == *want {
            lowest_right = lowest_right.min(near[0].0);
        } else {
            highest_wrong = highest_wrong.max(near[0].0);
        }
        match s.suggest_topic(&note(&s, body)).unwrap() {
            Some(t) if Some(t.name.as_str()) == *want => right += 1,
            Some(t) => wrong.push((t.name, &body[..30])),
            None => {}
        }
    }
    println!("right {right}, wrong {wrong:?}, lowest right {lowest_right:.3}, highest wrong {highest_wrong:.3}");
    assert!(wrong.is_empty(), "{wrong:?}");
    assert!(right >= 5, "only {right} right suggestions");
}
