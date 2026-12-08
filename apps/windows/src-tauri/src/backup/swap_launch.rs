//! The switch onto a restored library, as the launch sees it (backups phase 3, task c4a; the Windows port of the Mac's
//! `RestoreSwapLaunch`, `RestoreAwareKeys` and `RestoreSwapAfterLaunch`). The marker file and the crash-safe moves are
//! core's (`backup::swap`); this file only decides when to run them and which key opens the library.
//!
//! * [`resume_at_launch`] runs BEFORE anything opens the library: it finishes or undoes a half-done switch.
//! * [`RestoreAwareKeys`] serves `db-key-restore` while the restored library is the live one. `db-key` keeps the key
//!   of the library that was set aside, untouched, until the restore is kept.
//! * [`finish_new_computer`] runs once the app is up: a new computer has no old library to choose about, so the
//!   restored one is kept at once, its key becomes `db-key` (the old one is copied to a `db-key-previous*` slot first),
//!   and the sync hold is released. The hold is released only here, after the switch, so the placeholder library
//!   never syncs.

use std::path::Path;
use std::sync::Arc;

use backup::swap::{self, Kind, Marker, Phase};
use backup::BackupError;

use crate::db_key::{DbKeyError, DbKeyStore, KeyBytes, Lookup};
use crate::launch::live::LiveKeys;
use crate::launch::traits::LaunchKeys;
use crate::secrets::SecretStore;
use crate::syncing::controller::SyncController;

pub fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Opens `path` with `key` and runs the full `integrity_check` (the same check the Mac runs).
pub(crate) fn check_library(path: &Path, key: Option<&KeyBytes>) -> Result<(), BackupError> {
    let core_key = key.map(|k| k.db_key());
    let conn = memory::backup_io::open_raw(path, core_key.as_ref()).map_err(|_| BackupError::Invalid("the library did not open".into()))?;
    let verdict: String = conn.query_row("PRAGMA integrity_check", [], |r| r.get(0))?;
    if verdict != "ok" {
        return Err(BackupError::Invalid(format!("integrity_check: {}", verdict.chars().take(120).collect::<String>())));
    }
    Ok(())
}

/// Finishes or undoes a half-done switch (core's `resume`) before the library is opened. Returns what is on record
/// afterwards. A restored library that needs its key but has none stored is left alone (the switch waits), never half
/// done. Any failure leaves the marker as it was: running this again is safe.
pub fn resume_at_launch(root: &Path, secrets: &Arc<dyn SecretStore>, now_ms: i64) -> Option<Marker> {
    resume_with_check(root, secrets, now_ms, &check_library)
}

pub(crate) fn resume_with_check(root: &Path, secrets: &Arc<dyn SecretStore>, now_ms: i64, check: &dyn Fn(&Path, Option<&KeyBytes>) -> Result<(), BackupError>) -> Option<Marker> {
    let before = match swap::status(root) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(error = %e, "the restore marker could not be read; the library is opened as it is");
            return None;
        }
    };
    let keys = DbKeyStore::new(secrets.clone());
    let mut key: Option<KeyBytes> = None;
    if let Some(b) = &before {
        if b.keyed && matches!(b.phase, Phase::Ready | Phase::Moving) {
            match keys.lookup_restored() {
                Lookup::Found(k) => key = Some(k),
                _ => {
                    tracing::warn!("a restored library is waiting but its key is not stored; the switch waits");
                    return before;
                }
            }
        }
    }
    match swap::resume(root, now_ms, &|p| check(p, key.as_ref())) {
        Ok(state) => {
            if let Some(s) = &state {
                tracing::info!(phase = ?s.phase, kind = ?s.kind, "restore swap checked at launch");
            }
            state
        }
        Err(e) => {
            tracing::warn!(error = %e, "the restore switch did not finish; it is tried again at the next launch");
            before
        }
    }
}

/// The launch's key store: [`LiveKeys`], except that while a restored library is the live one `lookup` returns the
/// restore key. The marker is read at each lookup, so a switch that finished during this launch is seen.
pub struct RestoreAwareKeys {
    pub base: LiveKeys,
    pub root: std::path::PathBuf,
}

impl RestoreAwareKeys {
    fn restored_is_live(&self) -> bool {
        match swap::status(&self.root) {
            Ok(Some(m)) => m.restored_is_live(),
            Ok(None) => false,
            Err(e) => {
                tracing::warn!(error = %e, "the restore marker could not be read; db-key is used");
                false
            }
        }
    }
}

impl LaunchKeys for RestoreAwareKeys {
    fn lookup(&self) -> Lookup {
        if self.restored_is_live() {
            self.base.0.lookup_restored()
        } else {
            self.base.lookup()
        }
    }
    fn lookup_pending(&self) -> Lookup {
        self.base.lookup_pending()
    }
    fn store_pending(&self, key: &KeyBytes) -> Result<(), DbKeyError> {
        self.base.store_pending(key)
    }
    fn store_key(&self, key: &KeyBytes) -> Result<(), DbKeyError> {
        self.base.store_key(key)
    }
    fn replace_after_recovery(&self, proven: &KeyBytes, replacing: Option<&KeyBytes>) -> Result<(), DbKeyError> {
        self.base.replace_after_recovery(proven, replacing)
    }
    fn promote_pending_key(&self, opened_with: &KeyBytes, replacing: Option<&KeyBytes>) -> Result<bool, DbKeyError> {
        self.base.promote_pending_key(opened_with, replacing)
    }
    fn delete_pending(&self) -> Result<(), DbKeyError> {
        self.base.delete_pending()
    }
    fn with_migration_writer(&self, key: &KeyBytes, f: &mut dyn FnMut(&dyn Fn(&str, &memory::DbKey) -> Result<(), String>)) {
        self.base.with_migration_writer(key, f)
    }
}

/// Once the restored library is kept, its key becomes `db-key`. The key it replaces is copied to a `db-key-previous*`
/// slot first, so no key is lost. Safe to run again after a crash: the marker's `promoted` flag is set last.
pub fn promote_if_kept(root: &Path, keys: &DbKeyStore) {
    let Ok(Some(m)) = swap::status(root) else { return };
    if m.phase != Phase::Kept || !m.keyed || m.promoted {
        return;
    }
    let Lookup::Found(restored) = keys.lookup_restored() else { return };
    let current = match keys.lookup() {
        Lookup::Found(k) => Some(k),
        _ => None,
    };
    let done = if current.as_ref() == Some(&restored) { Ok(()) } else { keys.lock().replace_after_recovery(&restored, current.as_ref()) };
    match done {
        Ok(()) => {
            if let Err(e) = swap::mark_promoted(root) {
                tracing::warn!(error = %e, "the restored library's key is db-key, but the marker could not say so; tried again at the next launch");
            }
        }
        // The library stays on the restore key (the marker still says so) and the next launch tries again.
        Err(e) => tracing::warn!(error = %e, "the restored library's key could not be made db-key; tried again at the next launch"),
    }
}

/// Run at every launch once the library has opened (the Mac runs `promoteIfKept` there for every kind): a restored
/// library that was kept, by the person's choice or by day 30, whose key did not become `db-key` yet gets it now.
pub fn promote_at_launch(root: &Path, secrets: &Arc<dyn SecretStore>) {
    promote_if_kept(root, &DbKeyStore::new(secrets.clone()));
}

/// What the app does once the restored library of a new computer is the open one: keep it at once, make its key
/// `db-key`, release the sync hold. Does nothing for any other state.
pub fn finish_new_computer(root: &Path, secrets: &Arc<dyn SecretStore>, sync: Option<&Arc<SyncController>>) {
    let Ok(Some(m)) = swap::status(root) else { return };
    if m.kind != Kind::NewComputer || !matches!(m.phase, Phase::Active | Phase::Kept) {
        return;
    }
    // Release first: the hold only exists to keep the placeholder library from syncing, and that library is set aside.
    if let Some(sync) = sync {
        if sync.recovery_hold() {
            sync.release_recovery_hold();
        }
    }
    if m.phase == Phase::Active {
        if let Err(e) = swap::keep(root) {
            tracing::warn!(error = %e, "the restored library could not be marked kept; tried again at the next launch");
            return;
        }
    }
    promote_if_kept(root, &DbKeyStore::new(secrets.clone()));
}

#[cfg(test)]
#[path = "swap_launch_tests.rs"]
mod tests;
