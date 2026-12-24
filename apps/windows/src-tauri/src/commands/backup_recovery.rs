//! The Recovery screen's commands (backups phase 3, task d2): make the account recovery key, show its 24 words, copy,
//! save as a sealed file, print (the screen draws the page), ask for three of the words back, then store the key on the
//! server. The key lives in [`RecoverySession`]; only the words cross to the screen (it has to draw and print them) and
//! only the three typed words come back. "Check" is the only way to the server: a wrong word makes no call, and only a
//! stored key turns backups on. Nothing here logs the words or puts them in an error.

use std::sync::{Arc, Mutex};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};

use crate::state::AppState;
use crate::backup::recovery_session::{Confirm, RecoverySession};
use crate::backup::scheduler::{ProveKey, SaveKey, Scheduler};
use backup::recovery::{diagnose_words, RecoveryKey, WordsProblem};
use crate::l10n::tr;

/// The open Recovery screen's key, if any. Managed by the app.
#[derive(Default)]
pub struct RecoveryState(pub Mutex<RecoverySession>);

impl RecoveryState {
    fn lock(&self) -> std::sync::MutexGuard<'_, RecoverySession> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// What opening the screen found. `Words` carries the key's words: they are shown, printed and drawn as a QR, and are
/// not logged (this type has no `Debug`).
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryBegun {
    Words { words: Vec<String>, min_passphrase_chars: u32 },
    /// The account already has a key: the card offers to confirm or replace it.
    AlreadySaved,
    /// The sync key is not on this PC, so the key could not be locked under the words.
    NoSyncKey,
    /// Not signed in, or the server has not said anything about this account yet.
    Unavailable,
}

/// Opens the screen: new words, or the reason there are none. No network call (the card read the status when it opened).
pub fn begin(scheduler: Option<&Arc<Scheduler>>, session: &RecoveryState) -> RecoveryBegun {
    let Some(scheduler) = scheduler else { return RecoveryBegun::Unavailable };
    let card = scheduler.card_inputs();
    let Some(status) = card.status else { return RecoveryBegun::Unavailable };
    if status.recovery_key.exists {
        session.lock().clear();
        return RecoveryBegun::AlreadySaved;
    }
    if !card.group_key_present {
        return RecoveryBegun::NoSyncKey;
    }
    let mut guard = session.lock();
    if guard.current().is_some() {
        guard.clear();
    }
    let words = guard.begin();
    drop(guard);
    RecoveryBegun::Words { words, min_passphrase_chars: api::encrypt_setup::MIN_PASSPHRASE_CHARS as u32 }
}

/// The key on file, as the person gives it: typed, or the file chosen before with its passphrase. Comes in, never out:
/// no `Debug`, no `Serialize`.
#[derive(Deserialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryGiven {
    Words { words: Vec<String> },
    File { passphrase: String },
}

/// How "Confirm key" or "Replace key" went with the key given. Not logged (`NewWords` carries the new key's words).
#[derive(Serialize, JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryProved {
    /// The key given is the one on file, and the server records this PC as the one that saved it.
    Confirmed,
    /// Replacing: the key given is the one on file, and these are the words of the new one, not stored yet.
    NewWords { words: Vec<String>, min_passphrase_chars: u32 },
    /// Word `position` (1 to 24) is not a recovery word. Nothing was sent.
    BadWord { position: u32 },
    /// The words are not a recovery key (a wrong word, order or count). Nothing was sent.
    BadChecksum,
    /// The file does not open under that passphrase. Nothing was sent.
    WrongPassphrase,
    /// A real recovery key, but not the one on file.
    WrongKey,
    Paused { retry_after_s: Option<u32> },
    NoSyncKey,
    Unreachable,
    NotConfirmed,
    /// The screen was closed before the answer came.
    Closed,
}

fn given_key(session: &RecoveryState, given: RecoveryGiven) -> Result<RecoveryKey, RecoveryProved> {
    match given {
        RecoveryGiven::Words { words } => {
            let words = zeroize::Zeroizing::new(words);
            match diagnose_words(&words) {
                Ok(()) => RecoveryKey::from_words(&words).map_err(|_| RecoveryProved::BadChecksum),
                Err(WordsProblem::UnknownWord(n)) => Err(RecoveryProved::BadWord { position: n as u32 }),
                Err(_) => Err(RecoveryProved::BadChecksum),
            }
        }
        RecoveryGiven::File { passphrase } => {
            let passphrase = zeroize::Zeroizing::new(passphrase);
            let Some(file) = session.lock().file() else { return Err(RecoveryProved::Closed) };
            RecoveryKey::from_sealed_file(&file, &passphrase).map_err(|_| RecoveryProved::WrongPassphrase)
        }
    }
}

/// Proves the key given is the one on file by saving it again (issue 1383). That is all "Confirm key" does. "Replace key"
/// proves it first too, so a wrong key is found before new words are written down. A typing mistake is caught here: a
/// wrong key at the server counts toward its limit of 5. The session is not locked during the call.
pub fn prove(scheduler: Option<&Arc<Scheduler>>, session: &RecoveryState, given: RecoveryGiven, replace: bool) -> RecoveryProved {
    let generation = session.lock().generation();
    let key = match given_key(session, given) {
        Ok(k) => k,
        Err(problem) => return problem,
    };
    let Some(scheduler) = scheduler else { return RecoveryProved::Unreachable };
    match scheduler.replace_recovery_key(&key, &key) {
        ProveKey::Done => {}
        ProveKey::WrongKey => return RecoveryProved::WrongKey,
        ProveKey::Paused { retry_after_s } => return RecoveryProved::Paused { retry_after_s: retry_after_s.map(|s| s.min(u64::from(u32::MAX)) as u32) },
        ProveKey::NoSyncKey => return RecoveryProved::NoSyncKey,
        ProveKey::Unreachable => return RecoveryProved::Unreachable,
        ProveKey::NoKeyOnFile | ProveKey::Failed => return RecoveryProved::NotConfirmed,
    }
    let mut guard = session.lock();
    if !replace {
        guard.clear();
        return RecoveryProved::Confirmed;
    }
    if guard.generation() != generation {
        return RecoveryProved::Closed;
    }
    let words = guard.begin_replacing(key);
    RecoveryProved::NewWords { words, min_passphrase_chars: api::encrypt_setup::MIN_PASSPHRASE_CHARS as u32 }
}

#[tauri::command]
pub async fn backup_recovery_prove(app: AppHandle, given: RecoveryGiven, replace: bool) -> RecoveryProved {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let session = app.state::<RecoveryState>();
        prove(state.backups.as_ref(), &session, given, replace)
    })
    .await
    .unwrap_or(RecoveryProved::NotConfirmed)
}

/// What the file picker found. The text stays in the session.
#[derive(Serialize, JsonSchema, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryFileChosen {
    Chosen { name: String },
    Cancelled,
    Unreadable,
}

/// "Open recovery file" on Confirm key and Replace key.
#[tauri::command]
pub async fn backup_recovery_choose_file(app: AppHandle) -> Result<RecoveryFileChosen, ()> {
    Ok(tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<RecoveryState>();
        let generation = state.lock().generation();
        let picked = super::parented_dialog(&app, &tr("Choose your recovery file", &[])).add_filter("Text", &["txt"]).blocking_pick_file();
        let Some(picked) = picked else { return RecoveryFileChosen::Cancelled };
        let Ok(path) = picked.into_path() else { return RecoveryFileChosen::Unreadable };
        let Some(text) = super::launch::read_recovery_file(&path) else { return RecoveryFileChosen::Unreadable };
        let mut guard = state.lock();
        if guard.generation() != generation {
            return RecoveryFileChosen::Cancelled;
        }
        guard.set_file(text);
        RecoveryFileChosen::Chosen { name: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default() }
    })
    .await
    .unwrap_or(RecoveryFileChosen::Unreadable))
}

#[tauri::command]
pub fn backup_recovery_begin(state: State<'_, AppState>, session: State<'_, RecoveryState>) -> RecoveryBegun {
    begin(state.backups.as_ref(), &session)
}

/// "I saved it": three new positions (1 to 24) to type back.
#[tauri::command]
pub fn backup_recovery_ask(session: State<'_, RecoveryState>) -> Option<Vec<u32>> {
    session.lock().ask().map(|p| p.iter().map(|n| *n as u32).collect())
}

#[derive(Serialize, JsonSchema, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryFileResult {
    Saved,
    Cancelled,
    /// The passphrase is shorter than the minimum, or there are no words open.
    Refused,
    Failed,
}

/// "Save as file": the key sealed under `passphrase`, written where the person chooses. The passphrase protects the file only.
#[tauri::command]
pub async fn backup_recovery_save_file(app: AppHandle, passphrase: String) -> Result<RecoveryFileResult, ()> {
    let passphrase = zeroize::Zeroizing::new(passphrase);
    Ok(tauri::async_runtime::spawn_blocking(move || {
        let file = {
            let state = app.state::<RecoveryState>();
            let guard = state.lock();
            guard.sealed_file(&passphrase)
        };
        let Some(file) = file else { return RecoveryFileResult::Refused };
        let picked = super::parented_dialog(&app, &tr("Save your recovery key", &[]))
            .add_filter("Text", &["txt"])
            .set_file_name("Whimbrel account recovery key.txt")
            .blocking_save_file();
        let Some(picked) = picked else { return RecoveryFileResult::Cancelled };
        let Ok(path) = picked.into_path() else { return RecoveryFileResult::Failed };
        match std::fs::write(&path, file.as_bytes()) {
            Ok(()) => RecoveryFileResult::Saved,
            Err(e) => {
                tracing::warn!(error = %e, "could not save the recovery key file");
                RecoveryFileResult::Failed
            }
        }
    })
    .await
    .unwrap_or(RecoveryFileResult::Failed))
}

/// "Copy words": the words on the clipboard, kept out of clipboard history and the cloud clipboard and cleared after
/// 60 seconds unless something else was copied since. False when there is nothing to copy or the clipboard was busy.
#[tauri::command]
pub async fn backup_recovery_copy(app: AppHandle) -> bool {
    tauri::async_runtime::spawn_blocking(move || {
        let text = {
            let state = app.state::<RecoveryState>();
            let guard = state.lock();
            guard.words().map(|w| zeroize::Zeroizing::new(w.join(" ")))
        };
        match text {
            Some(text) => crate::secret_clipboard::copy_and_clear_later(&text).is_ok(),
            None => false,
        }
    })
    .await
    .unwrap_or(false)
}

/// How "Check" ended.
#[derive(Serialize, JsonSchema, Debug, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum RecoveryConfirmed {
    /// The server has the key and backups may start. The words are gone from this PC's memory.
    Saved,
    /// The words typed are not the ones asked for. Nothing was sent.
    Wrong,
    /// The account already has a key (it changed since the screen opened).
    AlreadySaved,
    /// The server could not be reached; the words are still here to try again.
    Unreachable,
    NoSyncKey,
    /// The key was not saved for another reason; the words are still here.
    NotSaved,
    /// The screen was closed (or "Show my words again" was used) before this: nothing happened.
    NotOpen,
}

/// Checks the three words here first, and only a right answer stores the key. The session's lock is held for the
/// call (the screen is busy while it runs), so Cancel cannot clear the key between the check and the store.
pub fn confirm(scheduler: Option<&Arc<Scheduler>>, session: &RecoveryState, typed: &[String]) -> RecoveryConfirmed {
    let typed: Result<[String; 3], _> = typed.to_vec().try_into();
    let mut guard = session.lock();
    let Ok(typed) = typed else {
        return if guard.is_open() { RecoveryConfirmed::Wrong } else { RecoveryConfirmed::NotOpen };
    };
    match guard.confirm(&typed) {
        Confirm::NotOpen => return RecoveryConfirmed::NotOpen,
        Confirm::Wrong => return RecoveryConfirmed::Wrong,
        Confirm::Right => {}
    }
    let Some(scheduler) = scheduler else { return RecoveryConfirmed::Unreachable };
    let Some(key) = guard.key() else { return RecoveryConfirmed::NotOpen };
    if let Some(current) = guard.current() {
        let mut ended = scheduler.replace_recovery_key(current, key);
        if ended == ProveKey::WrongKey {
            // The key on file was proved a moment ago. If an earlier "Check" reached the server and its answer was lost,
            // the new key is already the one on file: ask with that one before saying it was not saved.
            ended = scheduler.replace_recovery_key(key, key);
        }
        return match ended {
            ProveKey::Done => {
                guard.clear();
                RecoveryConfirmed::Saved
            }
            ProveKey::Unreachable => RecoveryConfirmed::Unreachable,
            ProveKey::NoSyncKey => RecoveryConfirmed::NoSyncKey,
            _ => RecoveryConfirmed::NotSaved,
        };
    }
    match scheduler.save_recovery_key(key) {
        SaveKey::Saved => {
            guard.clear();
            RecoveryConfirmed::Saved
        }
        SaveKey::AlreadySaved => {
            guard.clear();
            RecoveryConfirmed::AlreadySaved
        }
        SaveKey::Unreachable => RecoveryConfirmed::Unreachable,
        SaveKey::NoSyncKey => RecoveryConfirmed::NoSyncKey,
        SaveKey::Failed => RecoveryConfirmed::NotSaved,
    }
}

#[tauri::command]
pub async fn backup_recovery_confirm(app: AppHandle, typed: Vec<String>) -> RecoveryConfirmed {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let session = app.state::<RecoveryState>();
        confirm(state.backups.as_ref(), &session, &typed)
    })
    .await
    .unwrap_or(RecoveryConfirmed::NotSaved)
}

/// Cancel, or the screen closing: the words are dropped and nothing was stored.
#[tauri::command]
pub fn backup_recovery_cancel(session: State<'_, RecoveryState>) {
    session.lock().clear();
}
