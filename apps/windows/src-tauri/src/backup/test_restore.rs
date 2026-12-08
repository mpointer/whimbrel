//! "Test restore now" and the monthly run (backups phase 3, task c5; spec section 12): a backup that was never restored
//! is a hope, so the newest one is downloaded, every piece is opened, a temporary library is built from it and checked,
//! and then everything is deleted.
//!
//! The test touches nothing the person uses. It builds under its own folder (`test-restore/<random>/`), under a random
//! key held only in memory, and never uses `restore-staging/`, `db-key-restore` or the swap record, which belong to a real
//! restore (during a restored library's 30 days `db-key-restore` opens the library in use). The folder is removed on every
//! way out, and a folder an earlier crash left behind is swept at the start.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use backup::http::{BackupClient, SnapshotInfo};
use backup::keys::BackupKeys;
use backup::newcomputer::{self, NewComputerRestore};

use super::live::failure_of;
use super::scheduler::Failure;

/// Where the temporary libraries live, relative to the data folder.
const FOLDER: &str = "test-restore";

/// The newest daily snapshot, or none.
pub fn newest(mut listed: Vec<SnapshotInfo>) -> Option<SnapshotInfo> {
    listed.retain(|s| s.kind == "daily");
    listed.into_iter().max_by_key(|s| s.created_at)
}

/// Runs `f` with a fresh empty folder, removes it afterwards however `f` ends, and first removes any a crash left.
pub fn with_work_dir<R>(root: &Path, f: impl FnOnce(&Path) -> R) -> Result<R, Failure> {
    let base = root.join(FOLDER);
    let _ = std::fs::remove_dir_all(&base);
    let mut tag = [0u8; 8];
    crate::db_key::system_random(&mut tag).map_err(|e| Failure::new("io", &e))?;
    let dir: PathBuf = base.join(tag.iter().map(|b| format!("{b:02x}")).collect::<String>());
    std::fs::create_dir_all(&dir).map_err(|e| Failure::new("io", &e.to_string()))?;
    // A panic in `f` still removes the folder.
    struct Cleanup<'a>(&'a Path);
    impl Drop for Cleanup<'_> {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0);
        }
    }
    let _cleanup = Cleanup(&base);
    Ok(f(&dir))
}

/// The test. `Ok` is a pass. See [`super::scheduler::Env::test_restore`] for which failures are a failed test.
pub fn run(client: &BackupClient, keys: &BackupKeys, root: &Path, models_dir: &Path, app_version: &str, cancel: &AtomicBool) -> Result<(), Failure> {
    let listed = client.snapshots().map_err(|e| failure_of(&e.into()))?;
    let Some(snapshot) = newest(listed.snapshots) else {
        return Err(Failure::new("no_backup", "there is no backup to test"));
    };
    with_work_dir(root, |dir| {
        let cache = dir.join("cache");
        // The dry run first (every piece exists, opens and holds the rows the manifest says), then the build.
        newcomputer::check_snapshot(client, keys, &snapshot.id, app_version, &cache, Some(cancel), &mut |_| {}).map_err(|e| failure_of(&e))?;
        // A key that lives and dies with this call: the temporary library is never plain on disk.
        let mut raw = [0u8; crate::db_key::KEY_LEN];
        crate::db_key::system_random(&mut raw).map_err(|e| Failure::new("io", &e))?;
        let key = crate::db_key::KeyBytes::new(raw);
        zeroize::Zeroize::zeroize(&mut raw);
        let core_key = key.db_key();
        // A throwaway device id: the newest snapshot is usually this computer's own, and the engine wants a different one.
        let mut id = [0u8; 16];
        crate::db_key::system_random(&mut id).map_err(|e| Failure::new("io", &e))?;
        let device_id = format!("test-restore-{}", id.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let dest = dir.join("library.sqlite");
        let req = NewComputerRestore {
            snapshot_id: &snapshot.id,
            app_version,
            dest_library: &dest,
            dest_key: Some(&core_key),
            models_dir,
            new_device_id: &device_id,
            cache_dir: &cache,
        };
        newcomputer::restore_new_computer(client, keys, &req, Some(cancel), &mut |_| {}).map(|_| ()).map_err(|e| failure_of(&e))
    })?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str, kind: &str, at: i64) -> SnapshotInfo {
        SnapshotInfo { id: id.into(), series: "s".into(), kind: kind.into(), created_at: at, bytes: 1, chunks: 1, keep_until: None }
    }

    #[test]
    fn the_newest_daily_snapshot_is_the_one_tested() {
        let pick = newest(vec![info("a", "daily", 1), info("c", "before_restore", 9), info("b", "daily", 5)]).unwrap();
        assert_eq!(pick.id, "b");
        assert!(newest(vec![info("c", "before_restore", 9)]).is_none());
        assert!(newest(Vec::new()).is_none());
    }

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("whimbrel-testrestore-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_work_folder_is_gone_afterwards_and_an_old_one_is_swept_first() {
        let root = scratch("clean");
        let leftover = root.join(FOLDER).join("left-by-a-crash");
        std::fs::create_dir_all(&leftover).unwrap();
        let mut seen = None;
        with_work_dir(&root, |dir| {
            assert!(!leftover.exists(), "swept before the test starts");
            std::fs::write(dir.join("library.sqlite"), b"x").unwrap();
            seen = Some(dir.to_path_buf());
        })
        .unwrap();
        assert!(!seen.unwrap().exists());
        assert!(!root.join(FOLDER).exists(), "the whole folder goes, not just the run's");
    }

    #[test]
    fn a_panic_in_the_test_still_removes_the_folder() {
        let root = scratch("panic");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = with_work_dir(&root, |dir| {
                std::fs::write(dir.join("library.sqlite"), b"x").unwrap();
                panic!("scripted");
            });
        }));
        assert!(r.is_err());
        assert!(!root.join(FOLDER).exists());
    }
}
