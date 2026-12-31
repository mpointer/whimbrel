//! With notes off, as in every release until they are finished, a phone still says it reads them, so computers do
//! not wait for it once notes are turned on. Its own binary: the switch is the process's environment.

use memory::Store;
use sync::GroupKey;
use sync_engine::PullOptions;

#[tokio::test]
async fn the_phone_announces_the_notes_marker_with_notes_off() {
    std::env::remove_var("WHIMBREL_NOTES");
    assert!(!memory::notes::notes_enabled());
    let dir = tempfile::tempdir().unwrap();
    let relay = libsql::Builder::new_local(dir.path().join("relay.db")).build().await.unwrap();
    let conn = relay.connect().unwrap();
    let phone = Store::open_in_memory().unwrap();
    phone.set_own_device_id("phone-c");
    sync_engine::ensure_content_schema(&conn).await.unwrap();
    sync_engine::pull_only_with_connection(&conn, &GroupKey::generate(), &phone, "phone-c", &PullOptions::default())
        .await
        .unwrap();

    let mut rows = conn
        .query("SELECT COUNT(*) FROM sync_row WHERE device_id = 'phone-c' AND row_type = 'notes_capability'", ())
        .await
        .unwrap();
    assert_eq!(rows.next().await.unwrap().unwrap().get::<i64>(0).unwrap(), 1);
}
