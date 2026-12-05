//! Restoring on a new computer (spec section 9.2): what the shell drives after the recovery enrolment.
//!
//! The picker lists the account's snapshots with the computer name each one carries (read from its
//! encrypted manifest). The dry run and the restore read chunks through a [`CachingSource`]: a sealed chunk
//! is downloaded once and kept in a cache folder, so the restore after the dry run does not download
//! again and a "Try again" after an interrupted restore picks up where it stopped. Every chunk is still
//! opened and hash-checked each time it is read.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::error::{BackupError, Result};
use crate::hosted::{open_remote_snapshot, HttpSource};
use crate::http::{BackupClient, ServerError};
use crate::keys::BackupKeys;
use crate::restore::{
    open_snapshot, restore_snapshot, verify_snapshot, RestoreOutcome, RestoreRequest, VerifyReport,
};
use crate::snapshot::Hooks;
use crate::store::ChunkSource;

/// Rows the picker reads a manifest for. Series are bounded by the server; this bounds the reads.
pub const MAX_PICKER_ROWS: usize = 40;

/// Whether a listed snapshot can be opened by this app.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RowState {
    Openable,
    /// Made by a newer Whimbrel.
    Newer,
    /// The manifest is missing or does not open under the group key.
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PickerRow {
    pub id: String,
    pub series: String,
    pub kind: String,
    pub created_at: i64,
    pub bytes: u64,
    pub device_name: Option<String>,
    pub state: RowState,
}

/// "Does this account have a recovery key?" for a computer that is not enrolled yet. The challenge is the one
/// route that answers for a device the server has not approved. A 404 is `RecoveryUnavailable`.
pub fn recovery_probe(client: &BackupClient) -> Result<String> {
    Ok(client.recovery_challenge()?.account_id)
}

/// The account's snapshots, newest first, each with the computer name from its manifest. An empty list is
/// not an error. `begin(restore)` is only asked when there is something to read.
pub fn list_restorable(
    client: &BackupClient,
    keys: &BackupKeys,
    app_version: &str,
) -> Result<Vec<PickerRow>> {
    let listed = client.snapshots()?;
    let mut infos = listed.snapshots;
    infos.sort_by_key(|s| std::cmp::Reverse(s.created_at));
    infos.truncate(MAX_PICKER_ROWS);
    if infos.is_empty() {
        return Ok(Vec::new());
    }
    let session = client.begin(crate::http::BeginRequest {
        mode: crate::http::Mode::Restore,
        kind: crate::http::Kind::Daily,
        manual: false,
    })?;
    let mut rows = Vec::with_capacity(infos.len());
    for info in infos {
        let (device_name, state) = match client.get_manifest(&session, &info.id) {
            Ok(sealed) => match open_snapshot(keys, &session.account_id, &sealed, app_version) {
                Ok(m) => (Some(m.device_name.clone()), RowState::Openable),
                Err(BackupError::NewerThanThisApp { .. }) => (None, RowState::Newer),
                Err(_) => (None, RowState::Unreadable),
            },
            Err(ServerError::NotFound) => (None, RowState::Unreadable),
            Err(e) => return Err(e.into()),
        };
        rows.push(PickerRow {
            id: info.id,
            series: info.series,
            kind: info.kind,
            created_at: info.created_at,
            bytes: info.bytes,
            device_name,
            state,
        });
    }
    Ok(rows)
}

/// Reads sealed chunks from `inner`, keeping each in `cache_dir` so it is fetched once. Reports the bytes
/// handed to the caller (cached or fetched) so a screen can say "1.2 of 2.1 GB".
pub struct CachingSource<'a> {
    inner: Box<dyn ChunkSource + 'a>,
    cache_dir: PathBuf,
    pub bytes_read: u64,
    on_bytes: Option<&'a mut dyn FnMut(u64)>,
}

fn is_chunk_id(id: &str) -> bool {
    id.len() == 64 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

impl<'a> CachingSource<'a> {
    pub fn new(
        inner: Box<dyn ChunkSource + 'a>,
        cache_dir: &Path,
        on_bytes: Option<&'a mut dyn FnMut(u64)>,
    ) -> Result<Self> {
        std::fs::create_dir_all(cache_dir)?;
        Ok(CachingSource {
            inner,
            cache_dir: cache_dir.to_path_buf(),
            bytes_read: 0,
            on_bytes,
        })
    }
}

impl ChunkSource for CachingSource<'_> {
    fn get_chunk(&mut self, id: &str) -> Result<Vec<u8>> {
        // The id names a file: nothing but 64 hex characters may.
        if !is_chunk_id(id) {
            return Err(BackupError::Tampered("chunk id"));
        }
        let path = self.cache_dir.join(id);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => {
                let b = self.inner.get_chunk(id)?;
                // Written beside and renamed, so a stopped run never leaves half a chunk that looks whole.
                let tmp = self.cache_dir.join(format!("{id}.part"));
                std::fs::write(&tmp, &b)?;
                std::fs::rename(&tmp, &path)?;
                b
            }
        };
        self.bytes_read += bytes.len() as u64;
        if let Some(f) = self.on_bytes.as_mut() {
            f(self.bytes_read);
        }
        Ok(bytes)
    }
}

/// Removes the cache folder (after a restore, or when the person gives up). Missing is fine.
pub fn clear_cache(cache_dir: &Path) {
    let _ = std::fs::remove_dir_all(cache_dir);
}

/// The dry run: opens a restore session, then checks that every chunk the snapshot lists exists, opens and
/// holds the rows the manifest says. Writes nothing but the cache.
pub fn check_snapshot(
    client: &BackupClient,
    keys: &BackupKeys,
    snapshot_id: &str,
    app_version: &str,
    cache_dir: &Path,
    cancel: Option<&AtomicBool>,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<VerifyReport> {
    let (session, manifest) = open_remote_snapshot(client, keys, snapshot_id, app_version)?;
    let mut source = CachingSource::new(
        Box::new(HttpSource {
            client,
            session: &session,
        }),
        cache_dir,
        Some(on_bytes),
    )?;
    let hooks = Hooks {
        cancel,
        progress: None,
    };
    verify_snapshot(keys, &session.account_id, &manifest, &mut source, &hooks)
}

pub struct NewComputerRestore<'a> {
    pub snapshot_id: &'a str,
    pub app_version: &'a str,
    /// The new library file. It must not exist.
    pub dest_library: &'a Path,
    pub dest_key: Option<&'a memory::DbKey>,
    pub models_dir: &'a Path,
    /// The device id the restored library syncs as. It must differ from the snapshot's computer.
    pub new_device_id: &'a str,
    pub cache_dir: &'a Path,
}

/// Builds the new library from a snapshot, through the cache. The caller has run [`check_snapshot`] first. On
/// success the cache is removed; on failure the cache stays (so "Try again" resumes) and the new library
/// file is removed by the engine.
pub fn restore_new_computer(
    client: &BackupClient,
    keys: &BackupKeys,
    req: &NewComputerRestore<'_>,
    cancel: Option<&AtomicBool>,
    on_bytes: &mut dyn FnMut(u64),
) -> Result<RestoreOutcome> {
    let (session, manifest) = open_remote_snapshot(client, keys, req.snapshot_id, req.app_version)?;
    let mut source = CachingSource::new(
        Box::new(HttpSource {
            client,
            session: &session,
        }),
        req.cache_dir,
        Some(on_bytes),
    )?;
    let mut hooks = Hooks {
        cancel,
        progress: None,
    };
    let outcome = restore_snapshot(
        &RestoreRequest {
            dest_library: req.dest_library,
            dest_key: req.dest_key,
            models_dir: req.models_dir,
            new_device_id: req.new_device_id,
            app_version: req.app_version,
            account_id: &session.account_id,
        },
        keys,
        &manifest,
        &mut source,
        &mut hooks,
    )?;
    clear_cache(req.cache_dir);
    Ok(outcome)
}
