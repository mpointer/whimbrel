//! Home's client threads on a phone (issue 1403), without a real Turso: a Mac publishes its topic pages
//! through a relay (a local libsql file), and a phone store does the pull-only round the apps run. The
//! phone's Clients list then shows the Mac's rows.
//!
//! The only test in this file: it sets the switch for its whole process, which works in debug builds only.
#![cfg(debug_assertions)]

use memory::topics::threads::ThreadStatus;
use memory::{MeetingStatus, MeetingTrigger, NewMeeting, Store};
use sync::GroupKey;

const DAY: i64 = 86_400_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64
}

#[tokio::test]
async fn a_phone_lists_the_macs_clients() {
    std::env::set_var("WHIMBREL_CLIENT_THREADS", "1");
    let dir = tempfile::tempdir().unwrap();
    let relay = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap();
    let conn = relay.connect().unwrap();
    let key = GroupKey::generate();
    let now = now_ms();

    let mac = Store::open_in_memory().unwrap();
    mac.set_own_device_id("mac-a");
    for name in ["Recentco", "Quietco", "Nothingco"] {
        mac.create_seed_topic(name, &[], None).unwrap();
    }
    for (title, days) in [("Recentco review", 1), ("Quietco review", 20)] {
        let start = now - days * DAY;
        let id = mac
            .insert_meeting(&NewMeeting {
                device_id: "mac-a".into(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.into(),
                attendees: vec![],
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Recording,
            })
            .unwrap();
        mac.complete_meeting(id, start + 60_000, None).unwrap();
    }
    while memory::topics::index::run_topic_index_job(&mac, 200).unwrap() {}
    while memory::topics::cluster::run_topic_cluster_job(&mac, 200).unwrap() {}
    assert_eq!(mac.publish_topic_page_snapshots("mac-a", now).unwrap(), 3);
    sync_engine::ensure_content_schema(&conn).await.unwrap();
    sync_engine::push_content(&conn, &key, &mac, "mac-a").await.unwrap();
    sync_engine::pull_content(&conn, &key, &mac, "mac-a").await.unwrap();
    sync_engine::dispatch_outbox(&conn, &key, &mac, "mac-a").await.unwrap();

    let phone = Store::open_in_memory().unwrap();
    phone.set_own_device_id("phone-1");
    let options = sync_engine::PullOptions::default();
    sync_engine::pull_only_with_connection(&conn, &key, &phone, "phone-1", &options).await.unwrap();

    let rows = phone.client_threads_phone(now).unwrap().rows;
    let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.status)).collect();
    assert_eq!(got, [("Recentco", Some(ThreadStatus::OnTrack)), ("Quietco", Some(ThreadStatus::Quiet))]);
}
