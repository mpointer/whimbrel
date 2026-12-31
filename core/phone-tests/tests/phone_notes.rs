//! Notes on a phone (issue 1402, task 6): computers write them through the calls the apps use, and a phone store
//! applies them with the pull-only round the iPhone and Android apps run (`sync_engine::pull_only_with_connection`).
//! The phone reads them as the screens do: one `list_notes`, split by `topic_keys`, and `get_note`. Made-up text only.
//!
//! Notes are not released yet, so this file turns them on with the debug switch. The switch is the process's
//! environment, so the off state has its own test binary (`phone_notes_off`).

use std::collections::BTreeSet;
use std::sync::Once;

use api::client_controls::{delete, inventory, DeleteRequest, Folders};
use memory::Store;
use sync::GroupKey;
use sync_engine::PullOptions;

const CLIENT: &str = "Zorblax";
const MAC: &str = "mac-a";
const PC: &str = "pc-b";
const PHONE: &str = "phone-c";

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

fn notes_on() {
    static ON: Once = Once::new();
    ON.call_once(|| std::env::set_var("WHIMBREL_NOTES", "1"));
    assert!(memory::notes::notes_enabled(), "a debug test build turns notes on");
}

/// Two rounds: the first pass that finds every device ready queues the notes, and the next one sends them.
async fn mac_round(conn: &libsql::Connection, key: &GroupKey, store: &Store, device: &str) {
    for _ in 0..2 {
        one_round(conn, key, store, device).await;
    }
}

async fn one_round(conn: &libsql::Connection, key: &GroupKey, store: &Store, device: &str) {
    // Sends the saves still waiting out their ten seconds, as closing the editor does.
    for note in store.list_notes(None, 0, 1000).unwrap() {
        store.note_editor_closed(&note.id).unwrap();
    }
    sync_engine::ensure_content_schema(conn).await.unwrap();
    sync_engine::push_content(conn, key, store, device).await.unwrap();
    sync_engine::pull_content(conn, key, store, device).await.unwrap();
    sync_engine::dispatch_outbox(conn, key, store, device).await.unwrap();
}

async fn phone_round(conn: &libsql::Connection, key: &GroupKey, store: &Store) {
    sync_engine::pull_only_with_connection(conn, key, store, PHONE, &PullOptions::default()).await.unwrap();
}

/// `(id, text, conflict_of, topic keys)` of every note the store lists.
fn notes(s: &Store) -> BTreeSet<(String, String, Option<String>, Vec<String>)> {
    s.list_notes(None, 0, 1000)
        .unwrap()
        .into_iter()
        .map(|n| (n.id.clone(), s.get_note(&n.id).unwrap().unwrap().body, n.conflict_of, n.topic_keys))
        .collect()
}

async fn phone_rows_on_relay(conn: &libsql::Connection) -> Vec<i64> {
    let mut rows = conn.query("SELECT local_seq FROM sync_row WHERE device_id = ?1", [PHONE]).await.unwrap();
    let mut out = Vec::new();
    while let Some(r) = rows.next().await.unwrap() {
        out.push(r.get(0).unwrap());
    }
    out
}

#[tokio::test]
async fn phone_pull_applies_notes_edits_deletes_conflicts_and_purges() {
    notes_on();
    let dir = tempfile::tempdir().unwrap();
    let relay = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap();
    let conn = relay.connect().unwrap();
    let key = GroupKey::generate();

    let mac = Store::open(&dir.path().join("mac.db"), dir.path()).unwrap();
    mac.set_own_device_id(MAC);
    let pc = Store::open(&dir.path().join("pc.db"), dir.path()).unwrap();
    pc.set_own_device_id(PC);
    let phone = Store::open_in_memory().unwrap();
    phone.set_own_device_id(PHONE);

    let seed = mac.create_seed_topic(CLIENT, &[], None).unwrap();
    let topic_key = seed.key.clone();
    let now = now_ms();
    mac.publish_topic_page_snapshots("MacBook", now).unwrap();

    // The computers only send notes once every other device has said it reads them, the phone too.
    mac_round(&conn, &key, &mac, MAC).await;
    mac_round(&conn, &key, &pc, PC).await;
    phone_round(&conn, &key, &phone).await;

    let filed = mac.create_note("Kickoff agenda\nMade-up line", MAC, now).unwrap().id;
    mac.file_note(&filed, &topic_key, now).unwrap();
    let loose = mac.create_note("Book ideas", MAC, now + 1).unwrap().id;
    let gone = mac.create_note("Shopping list", MAC, now + 2).unwrap().id;
    mac_round(&conn, &key, &mac, MAC).await;
    phone_round(&conn, &key, &phone).await;
    assert_eq!(notes(&phone), notes(&mac), "filed and unfiled notes reach the phone");
    assert_eq!(phone.topic_page_snapshot(&topic_key).unwrap().unwrap().topic_key, topic_key);
    assert_eq!(phone.list_notes(None, 0, 10).unwrap().iter().find(|n| n.id == filed).unwrap().topic_keys, [topic_key.clone()]);
    assert_eq!(phone.list_notes(None, 0, 10).unwrap()[0].id, gone, "newest edit first");

    // An edit, and an ordinary delete.
    mac.save_note(&loose, "Book ideas\nA second made-up line", MAC, now + 10).unwrap();
    mac.delete_note(&gone, MAC, now + 11).unwrap();
    mac_round(&conn, &key, &mac, MAC).await;
    phone_round(&conn, &key, &phone).await;
    assert_eq!(notes(&phone), notes(&mac));
    assert_eq!(phone.get_note(&loose).unwrap().unwrap().body, "Book ideas\nA second made-up line");
    assert!(phone.get_note(&gone).unwrap().is_none(), "a deleted note is gone from the phone");

    // Two computers edit one note apart: the phone ends with both texts, the other one marked.
    mac_round(&conn, &key, &pc, PC).await;
    mac.save_note(&loose, "Book ideas, from the Mac", MAC, now + 20).unwrap();
    pc.save_note(&loose, "Book ideas, from the PC", PC, now + 30).unwrap();
    for _ in 0..2 {
        mac_round(&conn, &key, &mac, MAC).await;
        mac_round(&conn, &key, &pc, PC).await;
    }
    phone_round(&conn, &key, &phone).await;
    assert_eq!(notes(&phone), notes(&mac));
    let copies: Vec<_> = notes(&phone).into_iter().filter(|n| n.2.as_deref() == Some(loose.as_str())).collect();
    assert_eq!(copies.len(), 1, "one conflict copy");

    // Deleting the client purges its note, on the phone too.
    let folders = Folders { media_roots: vec![], vault: None, vault_sync_off: false };
    let found = inventory(&mac, &seed.key, &folders).unwrap();
    assert!(!found.linked.is_empty(), "the client's note is in the review: {found:?}");
    let request = DeleteRequest { key: seed.key.clone(), include_possible: vec![], delete_exports: false, folders };
    let done = delete(&mac, &request, Some(MAC), Some(&key)).unwrap();
    assert!(done.complete, "{done:?}");
    assert!(mac.get_note(&filed).unwrap().is_none(), "the computer removed the client's note");
    mac_round(&conn, &key, &mac, MAC).await;
    phone_round(&conn, &key, &phone).await;
    assert!(phone.get_note(&filed).unwrap().is_none(), "the purge reaches the phone");
    assert!(phone.note_was_purged(&filed).unwrap());
    assert_eq!(notes(&phone), notes(&mac));

    // The phone applied all of it and wrote only its markers.
    let written = phone_rows_on_relay(&conn).await;
    assert!(!written.is_empty() && written.iter().all(|seq| *seq == 0), "the phone never writes a note: {written:?}");
}
