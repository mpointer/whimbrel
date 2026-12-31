//! A library that begins again (Delete everything, a data folder removed by hand) under a kept device key counts its row
//! numbers and ids from the start, while the sync server and the other computers still hold the old ones (#1510). Such
//! a library gets a new device identity. The library it was is told by its `sync_entity_epoch`, which the app keeps
//! beside the device key, as a [`LibraryRecord`].
//!
//! The app calls [`check_library`] once per launch, after the database opens and before anything is stamped with a
//! device id. The Keychain or Credential Manager work is the app's.

/// What the app keeps beside the device key: the library last opened under it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LibraryRecord {
    pub device_id: String,
    pub library: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LibraryIdentity {
    /// Leave the identity and the record as they are.
    Unchanged,
    /// Keep the identity and write the record for this key and library.
    Record,
    /// This is another library under the recorded key: it needs a new identity.
    Replace,
}

/// `restore_unsettled`: a restore is under way or not yet chosen about, so the library open now may be a placeholder or
/// be swapped back. `has_own_rows`: the library already holds rows stamped with `device_id`.
pub fn library_identity(
    recorded: Option<&LibraryRecord>,
    device_id: &str,
    library: &str,
    restore_unsettled: bool,
    has_own_rows: bool,
) -> LibraryIdentity {
    if restore_unsettled || device_id.is_empty() || library.is_empty() {
        return LibraryIdentity::Unchanged;
    }
    // Nothing recorded (the first launch of a build that records), or the record is another key's: a restore, a go-back
    // or an earlier replacement changed the key. Either way this library is the key's from here.
    let Some(recorded) = recorded.filter(|r| r.device_id == device_id) else {
        return LibraryIdentity::Record;
    };
    if recorded.library == library {
        LibraryIdentity::Unchanged
    } else if has_own_rows {
        // It has been in use under this key already (begun again under an older build). A new key would leave those
        // rows unsent.
        LibraryIdentity::Record
    } else {
        LibraryIdentity::Replace
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct LibraryCheck {
    pub decision: LibraryIdentity,
    /// The open library's epoch, for the record the app writes.
    pub library: String,
}

/// [`library_identity`] for the open `store`. `recorded` is the record as the app holds it, JSON; `None` when there is
/// none. One that cannot be read counts as none. The app must not call this when reading the record failed.
pub fn check_library(store: &memory::Store, recorded: Option<&str>, device_id: &str, restore_unsettled: bool) -> rusqlite::Result<LibraryCheck> {
    let library = store.sync_entity_epoch()?;
    let recorded: Option<LibraryRecord> = recorded.and_then(|r| serde_json::from_str(r).ok());
    let has_own_rows = store.has_rows_of(device_id)?;
    Ok(LibraryCheck { decision: library_identity(recorded.as_ref(), device_id, &library, restore_unsettled, has_own_rows), library })
}

#[cfg(test)]
mod tests {
    use super::LibraryIdentity::{Record, Replace, Unchanged};
    use super::*;

    #[test]
    fn decision_table() {
        let record = |device: &str, library: &str| LibraryRecord { device_id: device.into(), library: library.into() };
        let same = record("key", "one");
        let other_library = record("key", "zero");
        let other_key = record("earlier", "zero");
        // (recorded, device, library, restore unsettled, own rows) -> decision
        #[allow(clippy::type_complexity)]
        let table: [(Option<&LibraryRecord>, &str, &str, bool, bool, LibraryIdentity, &str); 10] = [
            (None, "key", "one", false, false, Record, "first launch of this build"),
            (None, "key", "one", false, true, Record, "first launch, a library in use"),
            (Some(&same), "key", "one", false, true, Unchanged, "an ordinary launch"),
            (Some(&same), "key", "one", false, false, Unchanged, "an ordinary launch, still empty"),
            (Some(&other_library), "key", "one", false, false, Replace, "Delete everything, or the data folder removed"),
            (Some(&other_library), "key", "one", false, true, Record, "begun again under an older build: in use already"),
            (Some(&other_library), "key", "one", true, false, Unchanged, "a restore under way"),
            (Some(&other_key), "key", "one", false, false, Record, "a restore or an earlier replacement made the key"),
            (Some(&other_library), "", "one", false, false, Unchanged, "no device id"),
            (Some(&other_library), "key", "", false, false, Unchanged, "no epoch"),
        ];
        for (recorded, device, library, restoring, own_rows, want, why) in table {
            assert_eq!(library_identity(recorded, device, library, restoring, own_rows), want, "{why}");
        }
    }

    #[test]
    fn a_new_database_under_a_recorded_key_is_replaced_once() {
        let first = memory::Store::open_in_memory().unwrap();
        let check = |store: &memory::Store, recorded: Option<&str>, device: &str| check_library(store, recorded, device, false).unwrap();
        let written = |device: &str, c: &LibraryCheck| serde_json::to_string(&LibraryRecord { device_id: device.into(), library: c.library.clone() }).unwrap();

        let c = check(&first, None, "old-key");
        assert_eq!(c.decision, Record);
        let record = written("old-key", &c);
        assert_eq!(check(&first, Some(&record), "old-key").decision, Unchanged);

        let again = memory::Store::open_in_memory().unwrap();
        let c = check(&again, Some(&record), "old-key");
        assert_eq!(c.decision, Replace);
        // A stop after the new key was saved and before the record: the next launch records, and replaces nothing.
        assert_eq!(check(&again, Some(&record), "new-key").decision, Record);
        assert_eq!(check(&again, Some(&written("new-key", &c)), "new-key").decision, Unchanged);
        assert_eq!(check(&again, Some("not json"), "new-key").decision, Record);
        // Rows stamped with the key: the library has been in use under it.
        again
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "new-key".to_string(),
                ts_unix_ms: 1,
                app_bundle_id: "com.example.app".to_string(),
                window_title: "Made-up".to_string(),
                url: None,
                text: "made-up words".to_string(),
                hash: 1,
                source: "ax".to_string(),
            })
            .unwrap();
        let record = serde_json::to_string(&LibraryRecord { device_id: "new-key".into(), library: "another".into() }).unwrap();
        assert_eq!(check(&again, Some(&record), "new-key").decision, Record);
    }
}
