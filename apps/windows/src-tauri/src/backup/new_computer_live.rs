//! The real inputs of the restore-on-a-new-computer session (`new_computer`): the hosted server through this PC's
//! sign-in, the staging folder, the staged library's own key, and the sync hold.
//!
//! The staged library is built at `<data folder>/restore-staging/core-memory.restored.sqlite` under its own new key,
//! kept as `db-key-restore`. It never touches `db-key` or `db-key-pending`: the current library keeps opening as before
//! until a later update (task c4) swaps them.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use backup::http::{BackupClient, ServerError};
use backup::keys::BackupKeys;
use backup::newcomputer::{self, NewComputerRestore, RowState};
use backup::recovery::{diagnose_words, RecoveryKey, WordsProblem};
use backup::swap;
use backup::BackupError;

use super::live::{failure_of, SyncAuth};
use super::new_computer::{Diagnosis, Env, Job, KeyInput, Row, RowKind, SyncKey};
use super::scheduler::{Failure, Scheduler};
use crate::db_key::{DbKeyStore, Lookup};
use crate::paths::Paths;
use crate::secrets::{SecretStore, SYNC_SERVICE};
use crate::syncing::controller::SyncController;

/// The staged library's key (32 raw bytes), beside `db-key`, never in its place.
pub const DB_KEY_RESTORE: &str = crate::secrets::accounts::DB_KEY_RESTORE;

/// Whether Restore is offered at all, on a new computer and over the library this one has. One switch: every restore
/// command answers "off" when it is false.
pub fn enabled() -> bool {
    true
}

/// The staged library, relative to the data folder (what core's swap marker records).
const STAGED_REL: &str = "restore-staging/core-memory.restored.sqlite";

pub struct LiveRestoreEnv {
    sync: Arc<SyncController>,
    secrets: Arc<dyn SecretStore>,
    paths: Paths,
    recording: Arc<dyn Fn() -> bool + Send + Sync>,
    restart: Arc<dyn Fn() + Send + Sync>,
    /// A restore over a library this PC already has (spec 9.3). False on a computer with none (9.2).
    existing: bool,
    /// The scheduler that backs up what the person has before it is replaced; none when backups never started.
    scheduler: Option<Arc<Scheduler>>,
    /// The library's `kv_meta` (the I/O lane), where the old device id is put on record; none without a store.
    store: Option<crate::store_actor::StoreHandle>,
    /// The key that enrolled this PC, kept only until the sync key is saved: then it is confirmed on the server.
    to_confirm: Mutex<Option<ToConfirm>>,
}

struct ToConfirm {
    key: RecoveryKey,
    blob: String,
    version: i64,
    device: String,
}

/// Whether the library this restore replaces is encrypted. A library that is encrypted is replaced by an encrypted one
/// and a plain one by a plain one, so no key changes meaning (a restore must never switch encryption on for a person
/// who never set it up). A computer with no library of its own always gets an encrypted one. `Err` when the key store
/// cannot be read: nothing is built then.
fn restored_library_is_keyed(existing: bool, current: &Lookup) -> Result<bool, Failure> {
    match current {
        Lookup::Absent if existing => Ok(false),
        Lookup::Unavailable(_) => Err(Failure::new("io", "the library key could not be read")),
        _ => Ok(true),
    }
}

impl LiveRestoreEnv {
    pub fn new(
        sync: Arc<SyncController>,
        secrets: Arc<dyn SecretStore>,
        paths: Paths,
        recording: Arc<dyn Fn() -> bool + Send + Sync>,
        restart: Arc<dyn Fn() + Send + Sync>,
        existing: bool,
        scheduler: Option<Arc<Scheduler>>,
        store: Option<crate::store_actor::StoreHandle>,
    ) -> Self {
        LiveRestoreEnv { sync, secrets, paths, recording, restart, existing, scheduler, store, to_confirm: Mutex::new(None) }
    }

    fn keyed(&self) -> Result<bool, Failure> {
        restored_library_is_keyed(self.existing, &DbKeyStore::new(self.secrets.clone()).lookup())
    }

    fn client(&self) -> Result<BackupClient, Failure> {
        let base = self.sync.backup_base_url().map_err(|_| failure_of(&BackupError::Server(ServerError::Unauthorized)))?;
        Ok(BackupClient::new(&base, Box::new(SyncAuth(self.sync.clone()))))
    }

    fn staging(&self) -> PathBuf {
        self.paths.root.join("restore-staging")
    }

    fn models_dir(&self) -> &Path {
        &self.paths.minilm
    }
}

fn unix_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

fn row_of(r: newcomputer::PickerRow) -> Row {
    Row {
        id: r.id,
        created_at_ms: r.created_at,
        bytes: r.bytes,
        device_name: r.device_name,
        state: match r.state {
            RowState::Openable => RowKind::Openable,
            RowState::Newer => RowKind::Newer,
            RowState::Unreadable => RowKind::Unreadable,
        },
    }
}

impl Env for LiveRestoreEnv {
    fn now_ms(&self) -> i64 {
        unix_ms()
    }

    fn diagnose(&self, words: &[String]) -> Diagnosis {
        match diagnose_words(words) {
            Ok(()) => Diagnosis::Ok,
            Err(WordsProblem::UnknownWord(n)) => Diagnosis::BadWord(n),
            Err(_) => Diagnosis::BadChecksum,
        }
    }

    fn probe(&self) -> Result<(), Failure> {
        let client = self.client()?;
        newcomputer::recovery_probe(&client).map(|_| ()).map_err(|e| failure_of(&e))
    }

    fn begin_enrol(&self) -> Result<(), String> {
        self.sync.begin_recovery_enrol()?;
        // On a computer that has a library the restored one gets a new identity, made here, before the enrolment is
        // sent (the enrolment signs out every earlier identity, this computer's old one included).
        if self.existing {
            if let Err(e) = self.sync.rotate_identity_for_restore() {
                // Nothing was sent: the marker goes, and the old identity is still this computer's.
                self.sync.end_recovery_enrol_without_key(false);
                return Err(e);
            }
        }
        Ok(())
    }

    fn enrol(&self, key: &KeyInput) -> Result<SyncKey, Failure> {
        let recovery = match key {
            KeyInput::Words(w) => RecoveryKey::from_words(w),
            KeyInput::File { text, passphrase } => RecoveryKey::from_sealed_file(text, passphrase),
        };
        let recovery = match (recovery, key) {
            (Ok(k), _) => k,
            // A file that does not open under the passphrase: the person is asked for the passphrase again. Nothing was sent.
            (Err(_), KeyInput::File { .. }) => return Err(Failure::new("wrong_passphrase", "that file or passphrase does not open a recovery key")),
            (Err(_), KeyInput::Words(_)) => return Err(Failure::new("wrong_key", "those words are not a recovery key")),
        };
        let client = self.client()?;
        let device = self.sync.identity().device_id.clone();
        // ONE attempt: wrong proofs count toward the account's lock, and a success signs out every other computer.
        let got = backup::hosted::recover_enrol(&client, &recovery, &device, Some("windows")).map_err(|e| failure_of(&e))?;
        // A new restore: an unfinished Start fresh from an earlier one no longer applies.
        self.sync.forget_start_fresh_request();
        self.sync.note_sync_database_if_unknown(&got.turso_database_url);
        *self.to_confirm.lock().unwrap_or_else(|p| p.into_inner()) =
            Some(ToConfirm { key: recovery, blob: got.recovery_blob, version: got.recovery_version, device });
        Ok(got.group_key)
    }

    fn end_enrol_without_key(&self, may_have_enrolled: bool) {
        self.sync.end_recovery_enrol_without_key(may_have_enrolled);
        // The server refused the enrolment: nothing changed there, so the old identity is this computer's again. When the
        // answer is unknown the new identity stays (the old secret is kept beside it).
        if self.existing && !may_have_enrolled {
            if let Err(e) = self.sync.rollback_identity_for_restore() {
                tracing::warn!(error = %e, "the earlier device identity could not be put back");
            }
        }
    }

    fn save_key(&self, key: &SyncKey) -> Result<(), String> {
        self.sync.save_recovered_key(key)?;
        // The computer that saved the recovery key has just been signed out, so the server would ask for the key to be
        // confirmed. The person typed it a moment ago: confirm it now, on the side. Only after the sync key is safe, and
        // never a reason for the restore to fail (the Backups card asks instead).
        let Some(c) = self.to_confirm.lock().unwrap_or_else(|p| p.into_inner()).take() else { return Ok(()) };
        let Ok(client) = self.client() else { return Ok(()) };
        std::thread::spawn(move || {
            if let Err(e) = backup::hosted::recovery_confirm_enrolled(&client, &c.key, &c.blob, c.version, &c.device) {
                tracing::warn!(error = %e, "the recovery key was not confirmed after the restore; the Backups card will ask");
            }
        });
        Ok(())
    }

    fn release(&self) {
        if !self.existing {
            self.sync.release_recovery_hold();
            return;
        }
        // An enrolment whose answer is not known: which identity the server holds is not known either, so nothing about
        // the old one is settled until a launch (or another restore) knows.
        if self.sync.recovery_enrol_pending() {
            return;
        }
        // Over a library: the old id is put on record before sync can run (the library still stamps rows with it), and
        // only then is the hold lifted and the old secret dropped. Without the library nothing is released: the next
        // launch settles it.
        let Some(store) = &self.store else {
            tracing::warn!("no library to record the earlier device id in; the restore hold stays until the next launch");
            return;
        };
        let sync = self.sync.clone();
        match super::restore_identity::settle(&*self.secrets, store, &move || sync.release_recovery_hold()) {
            Ok(true) => {}
            // No old identity is kept (nothing was rotated): lift the hold as for any computer.
            Ok(false) => self.sync.release_recovery_hold(),
            Err(e) => tracing::warn!(error = %e, "the earlier device id could not be put on record; the restore hold stays until the next launch"),
        }
    }

    fn held(&self) -> bool {
        self.sync.recovery_hold() || self.sync.recovery_enrol_pending()
    }

    fn other_computers_signed_in(&self) -> bool {
        !self.existing && self.sync.other_approved_devices()
    }

    fn list(&self, key: &SyncKey) -> Result<Vec<Row>, Failure> {
        let client = self.client()?;
        let keys = BackupKeys::from_group_key(key);
        newcomputer::list_restorable(&client, &keys, env!("CARGO_PKG_VERSION")).map(|rows| rows.into_iter().map(row_of).collect()).map_err(|e| failure_of(&e))
    }

    fn free_disk_bytes(&self) -> u64 {
        crate::storage::volume_free_bytes(&self.paths.root).map(|b| b.max(0) as u64).unwrap_or(0)
    }

    fn job(&self, snapshot_id: &str) -> Option<Job> {
        let staging = self.staging();
        // A staged library that was marked ready is being replaced: its record goes before the file does. Only that
        // one: a failed or finished restore's record belongs to the banner.
        if matches!(swap::status(&self.paths.root), Ok(Some(m)) if m.phase == swap::Phase::Ready) {
            let _ = swap::clear_ready(&self.paths.root);
        }
        std::fs::create_dir_all(&staging).ok()?;
        // This computer's own device identity: the restored library syncs as this PC, never as the computer the backup came from.
        Some(Job {
            snapshot_id: snapshot_id.to_string(),
            cache_dir: staging.join("cache"),
            dest_library: staging.join("core-memory.restored.sqlite"),
            new_device_id: self.sync.identity().device_id.clone(),
        })
    }

    fn check(&self, key: &SyncKey, job: &Job, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64)) -> Result<(), Failure> {
        let client = self.client()?;
        let keys = BackupKeys::from_group_key(key);
        newcomputer::check_snapshot(&client, &keys, &job.snapshot_id, env!("CARGO_PKG_VERSION"), &job.cache_dir, Some(cancel), on_bytes)
            .map(|_| ())
            .map_err(|e| failure_of(&e))
    }

    fn run(&self, key: &SyncKey, job: &Job, cancel: &AtomicBool, on_bytes: &mut dyn FnMut(u64)) -> Result<(), Failure> {
        let client = self.client()?;
        let keys = BackupKeys::from_group_key(key);
        // The staged library has its own new key, kept before the file exists so a crash never leaves a file without it.
        // A plain library is replaced by a plain one: no key is made.
        let core_key = if self.keyed()? {
            let mut raw = [0u8; crate::db_key::KEY_LEN];
            crate::db_key::system_random(&mut raw).map_err(|e| Failure::new("io", &e))?;
            let db_key = crate::db_key::KeyBytes::new(raw);
            zeroize::Zeroize::zeroize(&mut raw);
            self.secrets.set(SYNC_SERVICE, DB_KEY_RESTORE, db_key.as_bytes()).map_err(|e| Failure::new("io", &e.to_string()))?;
            Some(db_key.db_key())
        } else {
            None
        };
        // The staged file is removed first on every try (the engine needs the path free); the cache stays so a retry resumes.
        let _ = std::fs::remove_file(&job.dest_library);
        let req = NewComputerRestore {
            snapshot_id: &job.snapshot_id,
            app_version: env!("CARGO_PKG_VERSION"),
            dest_library: &job.dest_library,
            dest_key: core_key.as_ref(),
            models_dir: self.models_dir(),
            new_device_id: &job.new_device_id,
            cache_dir: &job.cache_dir,
        };
        newcomputer::restore_new_computer(&client, &keys, &req, Some(cancel), on_bytes).map(|_| ()).map_err(|e| failure_of(&e))
    }

    fn clear_cache(&self, dir: &Path) {
        newcomputer::clear_cache(dir);
    }

    fn stage(&self, job: &Job) -> Result<(), Failure> {
        debug_assert!(job.dest_library.ends_with("core-memory.restored.sqlite"));
        let keyed = self.keyed()?;
        let key = if keyed {
            let Lookup::Found(key) = DbKeyStore::new(self.secrets.clone()).lookup_restored() else {
                return Err(Failure::new("io", "the restored library's key is not stored"));
            };
            Some(key)
        } else {
            None
        };
        let library = self.paths.db.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "core-memory.sqlite".into());
        let kind = if self.existing { swap::Kind::GoBack } else { swap::Kind::NewComputer };
        let req = swap::StageRequest { kind, library: &library, staged: STAGED_REL, keyed, now_ms: unix_ms() };
        swap::stage_ready(&self.paths.root, &req, &|p| super::swap_launch::check_library(p, key.as_ref())).map(|_| ()).map_err(|e| failure_of(&e))
    }

    fn existing_library(&self) -> bool {
        self.existing
    }

    fn snapshot_current(&self) -> bool {
        // No scheduler (backups never started on this PC): nothing to back up with, and the library is set aside whole.
        let Some(scheduler) = &self.scheduler else { return true };
        scheduler.back_up_before_restore()
    }

    fn window_open(&self) -> bool {
        matches!(swap::status(&self.paths.root), Ok(Some(m)) if m.kind == swap::Kind::GoBack && super::restored_banner::sync_paused_for(&m))
    }

    fn swap_ready(&self) -> bool {
        matches!(swap::status(&self.paths.root), Ok(Some(m)) if m.phase == swap::Phase::Ready)
    }

    fn recording(&self) -> bool {
        (self.recording)()
    }

    fn restart(&self) {
        (self.restart)()
    }

    fn take_switch_failure(&self) -> bool {
        match swap::status(&self.paths.root) {
            Ok(Some(m)) if is_this_screens_failure(&m) => {
                tracing::warn!(failure = ?m.failure, "the restore switch failed and the earlier library was put back");
                let _ = swap::clear_ready(&self.paths.root);
                true
            }
            _ => false,
        }
    }
}

/// A failed switch of a new computer's restore is this screen's to say. A failed restore over an existing library is
/// the banner's (`restored_banner`), so opening this screen must not clear it.
fn is_this_screens_failure(m: &swap::Marker) -> bool {
    m.phase == swap::Phase::Failed && m.kind == swap::Kind::NewComputer
}

#[cfg(test)]
mod failure_tests {
    use super::*;

    fn marker(kind: swap::Kind, phase: swap::Phase) -> swap::Marker {
        swap::Marker { v: 1, kind, phase, library: "l".into(), staged: "s".into(), aside_folder: "a".into(), keyed: true, started_ms: 0, window_ends_ms: 1, promoted: false, failure: None }
    }

    #[test]
    fn a_plain_library_is_replaced_by_a_plain_one_and_an_encrypted_one_by_an_encrypted_one() {
        let found = Lookup::Found(crate::db_key::KeyBytes::new([1; 32]));
        assert_eq!(restored_library_is_keyed(true, &Lookup::Absent).ok(), Some(false), "a plain library stays plain");
        assert_eq!(restored_library_is_keyed(true, &found).ok(), Some(true));
        assert_eq!(restored_library_is_keyed(false, &Lookup::Absent).ok(), Some(true), "a computer with no library gets an encrypted one");
        assert_eq!(restored_library_is_keyed(false, &found).ok(), Some(true));
        assert!(restored_library_is_keyed(true, &Lookup::Unavailable("locked".into())).is_err(), "an unreadable key store builds nothing");
    }

    #[test]
    fn only_a_failed_new_computer_switch_belongs_to_this_screen() {
        assert!(is_this_screens_failure(&marker(swap::Kind::NewComputer, swap::Phase::Failed)));
        assert!(!is_this_screens_failure(&marker(swap::Kind::GoBack, swap::Phase::Failed)), "the banner owns it");
        assert!(!is_this_screens_failure(&marker(swap::Kind::NewComputer, swap::Phase::Active)));
    }
}
