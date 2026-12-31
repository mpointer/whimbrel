use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use crate::secrets::MemorySecrets;

/// Secrets that stop working after `writes` sets or deletes, as a crash would.
struct StopsAfter<'a> {
    inner: &'a MemorySecrets,
    writes: AtomicUsize,
}

impl StopsAfter<'_> {
    fn spend(&self) -> Result<(), SecretError> {
        self.writes
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .map(|_| ())
            .map_err(|_| SecretError::Backend("stopped".into()))
    }
}

impl SecretStore for StopsAfter<'_> {
    fn get(&self, service: &str, account: &str) -> Result<Option<Vec<u8>>, SecretError> {
        self.inner.get(service, account)
    }
    fn set(&self, service: &str, account: &str, value: &[u8]) -> Result<(), SecretError> {
        self.spend()?;
        self.inner.set(service, account, value)
    }
    fn delete(&self, service: &str, account: &str) -> Result<(), SecretError> {
        self.spend()?;
        self.inner.delete(service, account)
    }
}

fn get(secrets: &dyn SecretStore, account: &str) -> Option<String> {
    secrets.get_string(SYNC_SERVICE, account).unwrap()
}

fn put(secrets: &dyn SecretStore, account: &str, value: &str) {
    secrets.set_string(SYNC_SERVICE, account, value).unwrap();
}

fn own_id(secrets: &dyn SecretStore) -> String {
    DeviceIdentity::load_or_create(secrets).unwrap().0.device_id
}

fn recorded(secrets: &dyn SecretStore) -> Option<LibraryRecord> {
    get(secrets, accounts::LIBRARY_RECORD).map(|r| serde_json::from_str(&r).unwrap())
}

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whimbrel-1510-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn settings(root: &Path) -> Mutex<SettingsFile> {
    Mutex::new(SettingsFile::load(&root.join("settings.json")))
}

fn open(root: &Path, name: &str) -> StoreHandle {
    StoreHandle::open(root.join(name), root.join("models")).unwrap()
}

#[test]
fn a_library_begun_again_gets_a_new_identity_once() {
    let root = scratch("again");
    let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    let file = settings(&root);
    let old = own_id(&*secrets);
    put(&*secrets, accounts::GROUP_KEY, "group");
    file.lock().unwrap().set_primary_device_id(&old);

    let first = open(&root, "first.sqlite");
    at_launch(&root, &secrets, &file, &first);
    at_launch(&root, &secrets, &file, &first);
    assert_eq!(own_id(&*secrets), old, "the same library keeps its identity");
    assert_eq!(recorded(&*secrets).unwrap().device_id, old);

    let again = open(&root, "again.sqlite");
    at_launch(&root, &secrets, &file, &again);
    let new = own_id(&*secrets);
    assert_ne!(new, old);
    assert_eq!(crate::identity::replaced_device_id(&*secrets).unwrap(), Some(old.clone()));
    assert_eq!(settings(&root).lock().unwrap().primary_device_id(), new, "the routines computer is still this one, on disk");
    assert_eq!(recorded(&*secrets).unwrap().device_id, new);
    at_launch(&root, &secrets, &file, &again);
    assert_eq!(own_id(&*secrets), new);

    // Delete everything twice before any handover keeps the approved key aside.
    let third = open(&root, "third.sqlite");
    at_launch(&root, &secrets, &file, &third);
    assert_ne!(own_id(&*secrets), new);
    assert_eq!(crate::identity::replaced_device_id(&*secrets).unwrap(), Some(old));
}

#[test]
fn with_no_sync_there_is_nothing_to_hand_over_but_a_removed_computer_keeps_its_old_key() {
    let root = scratch("removed");
    let file = settings(&root);
    for removed in [false, true] {
        let secrets = MemorySecrets::default();
        let old = own_id(&secrets);
        if removed {
            put(&secrets, accounts::SYNC_REMOVED, "1");
        }
        replace(&secrets, &file, &old, "library").unwrap();
        assert_eq!(handover_owed(&secrets), removed);
        assert_ne!(own_id(&secrets), old);
    }
}

#[test]
fn a_stop_between_any_two_writes_never_loses_the_approved_key() {
    let root = scratch("stops");
    let file = settings(&root);
    for writes in 0..3 {
        let secrets = MemorySecrets::default();
        let old = own_id(&secrets);
        put(&secrets, accounts::GROUP_KEY, "group");
        write_record(&secrets, &old, "before").unwrap();
        let stopping = StopsAfter { inner: &secrets, writes: AtomicUsize::new(writes) };
        assert!(replace(&stopping, &file, &old, "after").is_err(), "stop after {writes}");

        // The next launch decides again from what was left.
        let now = own_id(&secrets);
        if recorded(&secrets).unwrap().device_id == now {
            replace(&secrets, &file, &now, "after").unwrap();
        }
        let aside = crate::identity::replaced_device_id(&secrets).unwrap();
        assert!(aside == Some(old.clone()) || own_id(&secrets) == old, "stop after {writes}: the approved key is kept");
    }
}

#[test]
fn an_unsettled_restore_is_left_alone() {
    let root = scratch("unsettled");
    let file = settings(&root);
    for marker in [accounts::SYNC_RECOVERY_HOLD, accounts::SYNC_RECOVERY_ENROL_PENDING] {
        let secrets: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
        let old = own_id(&*secrets);
        write_record(&*secrets, &old, "another library").unwrap();
        put(&*secrets, marker, "1");
        at_launch(&root, &secrets, &file, &open(&root, "restoring.sqlite"));
        assert_eq!(own_id(&*secrets), old, "{marker}");
        assert_eq!(recorded(&*secrets).unwrap().library, "another library");
    }
}

#[test]
fn a_replaced_id_is_put_on_record_once() {
    let root = scratch("record");
    let store = open(&root, "library.sqlite");
    record_replaced(&store, "a").unwrap();
    record_replaced(&store, "b").unwrap();
    record_replaced(&store, "a").unwrap();
    assert_eq!(Kv::get(&store, REPLACED_DEVICE_IDS_KEY).unwrap().as_deref(), Some(r#"["a","b"]"#));
}
