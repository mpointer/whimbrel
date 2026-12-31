use std::collections::BTreeSet;

use super::sync::read_row;
use super::{NoteRow, SavedFrom};
use crate::Store;

const NOW: i64 = 1_800_000_000_000;

fn store(device: &str) -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("n.sqlite"), &dir.path().join("models")).unwrap();
    s.set_own_device_id(device);
    (dir, s)
}

fn rows(s: &Store) -> Vec<NoteRow> {
    let ids: Vec<String> = s
        .conn
        .prepare("SELECT id FROM note ORDER BY id")
        .unwrap()
        .query_map([], |r| r.get(0))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    ids.iter().map(|id| read_row(&s.conn, id).unwrap().unwrap()).collect()
}

fn send(from: &Store, to: &Store) {
    for row in rows(from) {
        to.apply_synced_note(&row).unwrap();
    }
}

fn texts(s: &Store) -> BTreeSet<String> {
    rows(s).into_iter().filter(|r| !r.deleted).map(|r| r.body).collect()
}

/// `Newer` answered, but the person typed meanwhile and the editor saves again from the old text.
#[test]
fn a_save_after_newer_with_the_old_loaded_text_keeps_both() {
    let (_a, a) = store("pc-1");
    let (_b, b) = store("mac-1");
    let id = a.create_note("first", "pc-1", NOW).unwrap().id;
    send(&a, &b);
    b.save_note(&id, "from the mac", "mac-1", NOW + 1).unwrap();
    send(&b, &a);

    let got = a.save_note_from(&id, "first", "first", "pc-1", NOW + 2).unwrap();
    assert!(matches!(got, SavedFrom::Newer(ref n) if n.body == "from the mac"));
    let got = a.save_note_from(&id, "first", "first and more", "pc-1", NOW + 3).unwrap();
    let SavedFrom::Conflict { note, copy } = got else { panic!("expected a conflict") };
    assert_eq!((note.body.as_str(), copy.body.as_str()), ("first and more", "from the mac"));
    assert_eq!(copy.conflict_of.as_deref(), Some(id.as_str()));
    assert_eq!(texts(&a), BTreeSet::from(["first and more".into(), "from the mac".into()]));
}

#[test]
fn two_edits_made_apart_keep_both_once_on_both_computers() {
    let (_a, a) = store("pc-1");
    let (_b, b) = store("mac-1");
    let id = a.create_note("start", "pc-1", NOW).unwrap().id;
    send(&a, &b);
    a.save_note(&id, "from the pc", "pc-1", NOW + 10).unwrap();
    // The Mac's clock is an hour behind: its text is still not dropped.
    b.save_note(&id, "from the mac", "mac-1", NOW - 3_600_000).unwrap();
    // Each resolves alone, then they exchange.
    let (at_a, at_b) = (rows(&a), rows(&b));
    at_b.iter().for_each(|r| a.apply_synced_note(r).unwrap());
    at_a.iter().for_each(|r| b.apply_synced_note(r).unwrap());
    send(&a, &b);
    send(&b, &a);
    assert_eq!(rows(&a), rows(&b));
    assert_eq!(rows(&a).len(), 2, "exactly one copy");
    assert_eq!(texts(&a), BTreeSet::from(["from the pc".into(), "from the mac".into()]));
    let before = rows(&a);
    send(&a, &b);
    send(&b, &a);
    assert_eq!((rows(&a), rows(&b)), (before.clone(), before));
}

#[test]
fn an_edit_beats_a_delete_that_did_not_see_it() {
    let (_a, a) = store("pc-1");
    let (_b, b) = store("mac-1");
    let id = a.create_note("start", "pc-1", NOW).unwrap().id;
    send(&a, &b);
    a.save_note(&id, "edited", "pc-1", NOW + 1).unwrap();
    b.delete_note(&id, "mac-1", NOW + 9_000).unwrap();
    send(&a, &b);
    send(&b, &a);
    assert_eq!(rows(&a), rows(&b));
    assert_eq!(a.get_note(&id).unwrap().unwrap().body, "edited");
    assert_eq!(rows(&a).len(), 1);
}

/// Three computers, random writes and random, repeated, out-of-order delivery. They must end the same,
/// and every text that no write replaced must still be there.
#[test]
fn random_histories_converge_and_lose_no_text() {
    for seed in 1u64..=60 {
        let mut x = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let mut next = move |n: usize| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x % n as u64) as usize
        };
        let names = ["pc-1", "mac-1", "mac-2"];
        let stores: Vec<_> = names.iter().map(|d| store(d)).collect();
        let (mut written, mut replaced) = (BTreeSet::new(), BTreeSet::new());
        let mut in_flight: Vec<NoteRow> = Vec::new();
        stores[0].1.create_note("t0", names[0], NOW).unwrap();
        written.insert("t0".to_string());
        for step in 1..40 {
            let at = next(3);
            let (s, device) = (&stores[at].1, names[at]);
            let here = rows(s);
            // Clocks disagree by up to an hour either way.
            let now = NOW + step as i64 * 1000 + (next(3) as i64 - 1) * 3_600_000;
            match next(6) {
                0 | 1 if !here.is_empty() => {
                    let row = &here[next(here.len())];
                    if !row.deleted {
                        let text = format!("t{step}");
                        s.save_note(&row.id, &text, device, now).unwrap();
                        replaced.insert(row.body.clone());
                        written.insert(text);
                    }
                }
                2 if !here.is_empty() => {
                    let row = &here[next(here.len())];
                    if !row.deleted {
                        s.delete_note(&row.id, device, now).unwrap();
                        replaced.insert(row.body.clone());
                    }
                }
                3 => in_flight.extend(here),
                _ if !in_flight.is_empty() => {
                    // Delivered rows may stay, so they arrive again.
                    let i = next(in_flight.len());
                    s.apply_synced_note(&in_flight[i]).unwrap();
                }
                _ => in_flight.extend(here),
            }
        }
        // Everything still on the way arrives, oldest last. A draft long replaced may come back as one more copy
        // here (never a loss), and the exchange below carries it to the others.
        for row in in_flight.iter().rev() {
            stores[1].1.apply_synced_note(row).unwrap();
        }
        for _ in 0..4 {
            for from in 0..3 {
                for to in 0..3 {
                    if from != to {
                        send(&stores[from].1, &stores[to].1);
                    }
                }
            }
        }
        let first = rows(&stores[0].1);
        for (_, s) in &stores[1..] {
            assert_eq!(rows(s), first, "seed {seed}");
        }
        let kept = texts(&stores[0].1);
        for text in written.difference(&replaced) {
            assert!(kept.contains(text), "seed {seed}: {text} was lost");
        }
    }
}

/// A note from another computer and a conflict copy are kept from hosted models as soon as they are stored.
#[test]
fn a_pulled_note_and_its_copy_are_excluded_like_a_note_typed_here() {
    use super::NoteTopicRow;
    let (_a, a) = store("pc-1");
    let (_b, b) = store("mac-1");
    let client = a.create_seed_topic("Acme", &[], None).unwrap();
    let control = crate::topics::client_controls::ClientControl { exclude_hosted: true, keep_months: None };
    a.set_client_control(&client.key, &control).unwrap();
    let item = |id: &str| -> i64 {
        a.conn.query_row("SELECT id FROM items WHERE kind = 'note' AND external_id = ?1", [id], |r| r.get(0)).unwrap()
    };
    let hidden = |id: &str| {
        let item = item(id);
        a.excluded_material_with(&|_| false).unwrap().items.contains(&item)
    };
    // Read before each arrival, so a cached answer has to be moved on by the arrival itself.
    let warm = || drop(a.excluded_material_with(&|_| false).unwrap());
    let link = |id: &str| NoteTopicRow { note_id: id.into(), topic_key: client.key.clone(), present: true, updated_ms: NOW };

    let link_first = b.create_note("lunch on Friday", "mac-1", NOW).unwrap().id;
    warm();
    a.apply_synced_note_topic(&link(&link_first)).unwrap();
    a.apply_synced_note(&read_row(&b.conn, &link_first).unwrap().unwrap()).unwrap();
    assert!(hidden(&link_first), "link, then note");

    let note_first = b.create_note("dinner on Monday", "mac-1", NOW).unwrap().id;
    a.apply_synced_note(&read_row(&b.conn, &note_first).unwrap().unwrap()).unwrap();
    assert!(!hidden(&note_first));
    a.apply_synced_note_topic(&link(&note_first)).unwrap();
    assert!(hidden(&note_first), "note, then link");

    // Both edit the filed note: the copy is filed with it.
    send(&a, &b);
    a.save_note(&note_first, "dinner on Tuesday", "pc-1", NOW + 1).unwrap();
    b.save_note(&note_first, "dinner on Sunday", "mac-1", NOW + 2).unwrap();
    warm();
    a.apply_synced_note(&read_row(&b.conn, &note_first).unwrap().unwrap()).unwrap();
    let copy = rows(&a).into_iter().find(|r| r.conflict_of.as_deref() == Some(note_first.as_str())).unwrap();
    assert!(hidden(&note_first) && hidden(&copy.id), "the copy of a filed note");

    // Never filed: what the text itself says is read from the same dirty rows as for a note typed here.
    let noted = |id: &str| -> i64 {
        a.conn
            .query_row("SELECT COUNT(*) FROM exclusion_dirty WHERE tbl = 'items' AND row_id = ?1", [item(id)], |r| r.get(0))
            .unwrap()
    };
    warm();
    let typed = a.create_note("call Acme about the order", "pc-1", NOW).unwrap().id;
    let pulled = b.create_note("call Acme about the offer", "mac-1", NOW).unwrap().id;
    a.apply_synced_note(&read_row(&b.conn, &pulled).unwrap().unwrap()).unwrap();
    assert_eq!((noted(&typed), noted(&pulled)), (1, 1));
    assert_eq!(hidden(&typed), hidden(&pulled));
}

fn ops(s: &Store, row_type: &str) -> i64 {
    s.conn.query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = ?1", [row_type], |r| r.get(0)).unwrap()
}

#[test]
fn a_client_delete_takes_the_copies_queues_a_purge_and_keeps_later_rows_out() {
    let (_a, a) = store("pc-1");
    let (_b, b) = store("mac-1");
    let id = a.create_note("start", "pc-1", NOW).unwrap().id;
    send(&a, &b);
    a.save_note(&id, "from the pc", "pc-1", NOW + 1).unwrap();
    b.save_note(&id, "from the mac", "mac-1", NOW + 2).unwrap();
    send(&b, &a);
    let held = rows(&a);
    assert_eq!(held.len(), 2);
    let item: i64 = a.conn.query_row("SELECT id FROM items WHERE kind = 'note' AND external_id = ?1", [&id], |r| r.get(0)).unwrap();
    let outcome = a.delete_client_item(crate::ClientItemKind::Note, &item.to_string()).unwrap();
    assert_eq!(outcome, Some(crate::client_forget::TombstoneOutcome::Queued));
    assert!(rows(&a).is_empty());
    assert_eq!(ops(&a, "note_purged"), 2, "the note and its copy");
    // A delete that also lists the copy finds it gone, not failed.
    let copy_item = item + 1;
    assert_eq!(a.delete_client_item(crate::ClientItemKind::Note, &copy_item.to_string()).unwrap(), None);
    assert!(!a.client_item_exists(Some(crate::ClientItemKind::Note), &copy_item.to_string()).unwrap());
    held.iter().for_each(|r| a.apply_synced_note(r).unwrap());
    send(&b, &a);
    assert!(rows(&a).is_empty(), "nothing comes back");
    // A copy made elsewhere that this computer never saw is dropped too.
    let mut unseen = held.iter().find(|r| r.conflict_of.is_some()).unwrap().clone();
    unseen.id = "ffffffffffffffffffffffffffffffff".into();
    a.apply_synced_note(&unseen).unwrap();
    assert!(rows(&a).is_empty());
}

/// A deleted note's row could be brought back by Undo: a purged client takes those filed only under it.
#[test]
fn a_purged_client_takes_deleted_notes_filed_only_under_it() {
    let (_d, s) = store("pc-1");
    let acme = s.create_seed_topic("Acme", &[], None).unwrap();
    let other = s.create_seed_topic("Birch", &[], None).unwrap();
    let only = s.create_note("only theirs", "pc-1", NOW).unwrap().id;
    let both = s.create_note("ours too", "pc-1", NOW).unwrap().id;
    s.file_note(&only, &acme.key, NOW).unwrap();
    s.file_note(&both, &acme.key, NOW).unwrap();
    s.file_note(&both, &other.key, NOW).unwrap();
    s.delete_note(&only, "pc-1", NOW + 1).unwrap();
    s.delete_note(&both, "pc-1", NOW + 1).unwrap();
    s.forget_seed_topic(&acme.key).unwrap();
    assert!(s.note_was_purged(&only).unwrap() && !s.note_was_purged(&both).unwrap());
    assert_eq!(ops(&s, "note_purged"), 1);
    assert_eq!(rows(&s).into_iter().map(|r| r.id).collect::<Vec<_>>(), [both]);
}
