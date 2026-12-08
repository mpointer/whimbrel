//! "Go back on a working computer" keeps the current library aside for 30 days (spec section 9.3).
//! These helpers only move and list files; the shell decides when.

use std::path::{Path, PathBuf};

use crate::error::{BackupError, Result};

pub const GRACE_MS: i64 = 30 * 24 * 60 * 60 * 1000;
const PREFIX: &str = "before-restore-";
const MARKER: &str = "set-aside.json";

#[derive(serde::Serialize, serde::Deserialize)]
struct Marker {
    set_aside_at_unix_ms: i64,
    file_name: String,
}

/// Writes `bytes` to `path` so a crash leaves the old file or the new one, never half of one: a temporary
/// file beside it, flushed to disk, renamed over, then the folder flushed.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let mut f = std::fs::File::create(&tmp)?;
    f.write_all(bytes)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    sync_dir(path.parent());
    Ok(())
}

/// Flushes a folder's entries to disk (best effort: a folder that cannot be opened is skipped).
pub(crate) fn sync_dir(dir: Option<&Path>) {
    if let Some(Ok(d)) = dir.map(std::fs::File::open) {
        let _ = d.sync_all();
    }
}

pub(crate) fn sidecars(library: &Path) -> Vec<PathBuf> {
    let mut v = vec![library.to_path_buf()];
    for s in ["-wal", "-shm"] {
        let mut p = library.as_os_str().to_owned();
        p.push(s);
        v.push(PathBuf::from(p));
    }
    v
}

/// Moves `library` (and its `-wal` and `-shm`) into a new `before-restore-<n>` folder under `aside_root`.
/// The library must not be open. Returns the folder.
pub fn set_aside(library: &Path, aside_root: &Path, now_unix_ms: i64) -> Result<PathBuf> {
    std::fs::create_dir_all(aside_root)?;
    let mut n = 0u32;
    let dir = loop {
        let d = aside_root.join(format!("{PREFIX}{now_unix_ms}-{n}"));
        match std::fs::create_dir(&d) {
            Ok(()) => break d,
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(e.into()),
        }
    };
    set_aside_into(library, &dir, now_unix_ms)?;
    Ok(dir)
}

/// [`set_aside`] into a folder the caller named, safe to run again after a crash: a file already moved is
/// skipped, and one that exists in both places is an error (nothing is ever overwritten). The marker is
/// written last, and atomically, so a folder is listed only when every file has moved.
pub fn set_aside_into(library: &Path, dir: &Path, now_unix_ms: i64) -> Result<()> {
    let name = library
        .file_name()
        .ok_or_else(|| BackupError::Invalid("library path".into()))?
        .to_string_lossy()
        .into_owned();
    std::fs::create_dir_all(dir)?;
    for f in sidecars(library) {
        if !f.exists() {
            continue;
        }
        let dest = dir.join(f.file_name().expect("has a name"));
        if dest.exists() {
            return Err(BackupError::Invalid("the folder already holds that file".into()));
        }
        std::fs::rename(&f, &dest)?;
    }
    sync_dir(library.parent());
    write_atomic(
        &dir.join(MARKER),
        &serde_json::to_vec(&Marker {
            set_aside_at_unix_ms: now_unix_ms,
            file_name: name,
        })
        .expect("marker"),
    )
}

fn marker(dir: &Path) -> Option<Marker> {
    serde_json::from_slice(&std::fs::read(dir.join(MARKER)).ok()?).ok()
}

/// The folders under `aside_root` this module made, with when each was set aside.
pub fn list_aside(aside_root: &Path) -> Vec<(PathBuf, i64)> {
    let Ok(rd) = std::fs::read_dir(aside_root) else {
        return Vec::new();
    };
    let mut v: Vec<(PathBuf, i64)> = rd
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with(PREFIX))
        .filter_map(|e| marker(&e.path()).map(|m| (e.path(), m.set_aside_at_unix_ms)))
        .collect();
    v.sort_by_key(|(_, t)| *t);
    v
}

/// Deletes the folders set aside more than 30 days before `now`. Only folders with this module's
/// marker are ever touched. Returns what was removed.
pub fn purge_expired(aside_root: &Path, now_unix_ms: i64) -> Result<Vec<PathBuf>> {
    let mut gone = Vec::new();
    for (dir, at) in list_aside(aside_root) {
        if now_unix_ms - at >= GRACE_MS {
            std::fs::remove_dir_all(&dir)?;
            gone.push(dir);
        }
    }
    Ok(gone)
}

/// "Go back to what I had": moves a set-aside library back to `library`. Nothing is overwritten: a file that
/// is in the folder and already at the destination is an error. It is safe to run again after a crash: files
/// already moved are skipped, and the folder goes only when it holds none.
pub fn put_back(aside_dir: &Path, library: &Path) -> Result<()> {
    let m =
        marker(aside_dir).ok_or_else(|| BackupError::Invalid("not a set-aside library".into()))?;
    let name = library
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if name != m.file_name {
        return Err(BackupError::Invalid(
            "this is another library's file".into(),
        ));
    }
    let pending: Vec<(PathBuf, PathBuf)> = sidecars(library)
        .into_iter()
        .map(|f| (aside_dir.join(f.file_name().expect("has a name")), f))
        .filter(|(src, _)| src.exists())
        .collect();
    if pending.iter().any(|(_, dest)| dest.exists()) {
        return Err(BackupError::Invalid(
            "a library already exists there".into(),
        ));
    }
    for (src, dest) in pending {
        std::fs::rename(&src, &dest)?;
    }
    sync_dir(library.parent());
    let _ = std::fs::remove_dir_all(aside_dir);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_aside_keeps_for_30_days_then_purges_and_can_come_back() {
        let d = tempfile::tempdir().unwrap();
        let lib = d.path().join("core-memory.sqlite");
        std::fs::write(&lib, b"db").unwrap();
        std::fs::write(d.path().join("core-memory.sqlite-wal"), b"wal").unwrap();
        let root = d.path().join("aside");
        let day = 86_400_000;
        let folder = set_aside(&lib, &root, 1_000 * day).unwrap();
        assert!(!lib.exists() && folder.join("core-memory.sqlite-wal").exists());
        assert!(
            purge_expired(&root, 1_029 * day).unwrap().is_empty(),
            "day 29: kept"
        );
        // Not a path the module made: untouched.
        std::fs::create_dir_all(root.join("something-else")).unwrap();
        put_back(&folder, &lib).unwrap();
        assert_eq!(std::fs::read(&lib).unwrap(), b"db");
        let folder2 = set_aside(&lib, &root, 1_000 * day).unwrap();
        let _ = &folder;
        let gone = purge_expired(&root, 1_030 * day).unwrap();
        assert_eq!(gone, vec![folder2]);
        assert!(root.join("something-else").exists());
    }

    #[test]
    fn put_back_refuses_to_overwrite() {
        let d = tempfile::tempdir().unwrap();
        let lib = d.path().join("core-memory.sqlite");
        std::fs::write(&lib, b"old").unwrap();
        let folder = set_aside(&lib, &d.path().join("aside"), 5).unwrap();
        std::fs::write(&lib, b"restored").unwrap();
        assert!(put_back(&folder, &lib).is_err());
        assert_eq!(std::fs::read(&lib).unwrap(), b"restored");
    }
}
