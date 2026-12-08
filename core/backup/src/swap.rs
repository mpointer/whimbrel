//! The swap onto a restored library (spec section 9.2 and 9.3): the restored library is built beside the live
//! one; the switch happens at the next launch, before anything opens the database.
//!
//! One file, `restore-swap.json` in the data folder, is the commit point. Every step below is written so a
//! crash or power loss anywhere leaves a library at the live path that opens with the key the shell resolves
//! for it, with the other library kept whole:
//!
//! 1. `stage_ready`: the staged file is built, closed, checked, and has no write-ahead log. The marker is
//!    written (`Ready`). Nothing is moved yet, so a crash here changes nothing.
//! 2. `resume` (the next launch, before the library is opened): marker `Moving`, then the live library and its
//!    `-wal` and `-shm` move into the set-aside folder, then the staged file is renamed to the live path (one
//!    atomic rename on one volume), then the installed file is checked, then marker `Active`. Every step looks at
//!    which files exist, so running `resume` again after a crash at any point finishes the job. A failed check
//!    puts everything back (`Failed`).
//! 3. The old library stays in the set-aside folder, with its key untouched (the shell keeps the old key where it
//!    is), until the window ends. "Go back" (`GoingBack`) is the same kind of step list the other way.
//!
//! Nothing here deletes a library. A write-ahead log is moved with its database, never alone and never removed.

use std::cell::Cell;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::aside::{self, sidecars, sync_dir, write_atomic, GRACE_MS};
use crate::error::{BackupError, Result};

pub const MARKER_FILE: &str = "restore-swap.json";
const ASIDE_DIR: &str = "aside";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// A computer with no library of its own (9.2): the placeholder library is set aside.
    NewComputer,
    /// A computer with a library (9.3): syncing stays paused until the person keeps the restored one.
    GoBack,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Built and checked, waiting for the next launch.
    Ready,
    /// The switch has begun. `resume` finishes it.
    Moving,
    /// The restored library is the live one. The old one is set aside.
    Active,
    /// "Go back" was chosen: `resume` puts the old library back.
    GoingBack,
    /// The old library is back (terminal).
    WentBack,
    /// The person (or day 30) kept the restored library (terminal).
    Kept,
    /// The switch did not work and everything was put back (terminal).
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Marker {
    pub v: u32,
    pub kind: Kind,
    pub phase: Phase,
    /// The live library's file name, e.g. `core-memory.sqlite`.
    pub library: String,
    /// The staged file, relative to the data folder.
    pub staged: String,
    /// The set-aside folder for the old library, relative to the data folder.
    pub aside_folder: String,
    /// Whether the restored library is encrypted (with the shell's restore key).
    pub keyed: bool,
    pub started_ms: i64,
    /// After this the restored library is kept for good (`started_ms` plus 30 days).
    pub window_ends_ms: i64,
    /// The shell has made the restore key the library key (set after the window; see the shell).
    pub promoted: bool,
    pub failure: Option<String>,
}

impl Marker {
    /// Whether the restored library is the live one and its key is the one to open it with.
    pub fn restored_is_live(&self) -> bool {
        matches!(self.phase, Phase::Active | Phase::Kept) && self.keyed && !self.promoted
    }
}

fn marker_path(root: &Path) -> PathBuf {
    root.join(MARKER_FILE)
}

pub fn aside_root(root: &Path) -> PathBuf {
    root.join(ASIDE_DIR)
}

/// The marker, or `None` when there is no restore in progress or on record.
pub fn status(root: &Path) -> Result<Option<Marker>> {
    match std::fs::read(marker_path(root)) {
        Ok(b) => serde_json::from_slice(&b)
            .map(Some)
            .map_err(|_| BackupError::Invalid("the restore marker is unreadable".into())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// Counts the steps of a run and stops it (as a crash would) at the chosen one. Only tests set a stop.
#[derive(Default)]
pub struct Steps {
    stop_at: Option<usize>,
    seen: Cell<usize>,
}

impl Steps {
    pub fn stopping_at(n: usize) -> Self {
        Steps { stop_at: Some(n), seen: Cell::new(0) }
    }

    pub fn count(&self) -> usize {
        self.seen.get()
    }

    /// Called before each durable step.
    fn point(&self) -> Result<()> {
        let n = self.seen.get();
        self.seen.set(n + 1);
        if self.stop_at == Some(n) {
            return Err(BackupError::Invalid("stopped (test)".into()));
        }
        Ok(())
    }
}

fn save(root: &Path, m: &Marker, steps: &Steps) -> Result<()> {
    steps.point()?;
    write_atomic(&marker_path(root), &serde_json::to_vec(m).expect("marker"))
}

fn rename(from: &Path, to: &Path, steps: &Steps) -> Result<()> {
    steps.point()?;
    std::fs::rename(from, to)?;
    Ok(())
}

pub struct StageRequest<'a> {
    pub kind: Kind,
    /// The live library's file name.
    pub library: &'a str,
    /// The staged file, relative to the data folder. It must exist, closed.
    pub staged: &'a str,
    pub keyed: bool,
    pub now_ms: i64,
}

/// Records that the staged library is built and ready for the switch. `check` opens the staged file with its
/// key and runs the full integrity check (it may take minutes: call it off the main thread). Refuses while a
/// restore is moving or its window is open: the person keeps or goes back first.
pub fn stage_ready(root: &Path, req: &StageRequest<'_>, check: &dyn Fn(&Path) -> Result<()>) -> Result<Marker> {
    if let Some(m) = status(root)? {
        let open_window = m.phase == Phase::Active;
        if matches!(m.phase, Phase::Moving | Phase::GoingBack) || open_window {
            return Err(BackupError::Invalid("a restore is already in progress".into()));
        }
    }
    let staged = root.join(req.staged);
    if !staged.is_file() {
        return Err(BackupError::Invalid("there is no staged library".into()));
    }
    check(&staged)?;
    // The switch is one rename: the staged file must carry no write-ahead log (the builder checkpoints and
    // closes it). An empty one is removed; one with content is a library that is not closed cleanly.
    for side in sidecars(&staged).into_iter().skip(1) {
        match std::fs::metadata(&side) {
            Ok(md) if md.len() == 0 => std::fs::remove_file(&side)?,
            Ok(_) => return Err(BackupError::Invalid("the staged library is not closed".into())),
            Err(_) => {}
        }
    }
    let live = root.join(req.library);
    if live == staged {
        return Err(BackupError::Invalid("the staged library is the live one".into()));
    }
    let mut n = 0u32;
    let folder = loop {
        let f = format!("{ASIDE_DIR}/before-restore-{}-{n}", req.now_ms);
        if !root.join(&f).exists() {
            break f;
        }
        n += 1;
    };
    let m = Marker {
        v: 1,
        kind: req.kind,
        phase: Phase::Ready,
        library: req.library.to_string(),
        staged: req.staged.to_string(),
        aside_folder: folder,
        keyed: req.keyed,
        started_ms: req.now_ms,
        window_ends_ms: req.now_ms + GRACE_MS,
        promoted: false,
        failure: None,
    };
    save(root, &m, &Steps::default())?;
    Ok(m)
}

/// Forgets a staged library that was never switched to (the person started the restore again), or a finished
/// record once it has been read. Only a `Ready`, `WentBack`, `Failed` or promoted `Kept` marker is cleared: a switch
/// in progress, an open window, and a kept library whose key has not been made the library key yet are left alone.
pub fn clear_ready(root: &Path) -> Result<()> {
    match status(root)? {
        Some(m) if matches!(m.phase, Phase::Ready | Phase::WentBack | Phase::Failed) || (m.phase == Phase::Kept && m.promoted) => {
            match std::fs::remove_file(marker_path(root)) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(e.into()),
            }
        }
        _ => Ok(()),
    }
}

/// What a launch should know after `resume`.
pub type Outcome = Option<Marker>;

/// Run first thing at launch, before the library is opened. Finishes or undoes any switch a crash left half done,
/// keeps the restored library once its window is over, and removes set-aside folders past their 30 days.
/// `check` is the integrity check of the installed library with the shell's restore key.
pub fn resume(root: &Path, now_ms: i64, check: &dyn Fn(&Path) -> Result<()>) -> Result<Outcome> {
    resume_with(root, now_ms, check, &Steps::default())
}

pub fn resume_with(root: &Path, now_ms: i64, check: &dyn Fn(&Path) -> Result<()>, steps: &Steps) -> Result<Outcome> {
    let Some(mut m) = status(root)? else {
        // No restore on record: still tidy folders that are past their time.
        let _ = aside::purge_expired(&aside_root(root), now_ms);
        return Ok(None);
    };
    match m.phase {
        Phase::Ready | Phase::Moving => forward(root, &mut m, check, steps)?,
        Phase::GoingBack => back(root, &mut m, steps)?,
        Phase::Active if now_ms >= m.window_ends_ms => {
            // After 30 days Whimbrel keeps the restored library.
            m.phase = Phase::Kept;
            save(root, &m, steps)?;
        }
        _ => {}
    }
    if matches!(m.phase, Phase::Kept | Phase::WentBack | Phase::Failed) {
        let _ = aside::purge_expired(&aside_root(root), now_ms);
    }
    Ok(Some(m))
}

fn forward(root: &Path, m: &mut Marker, check: &dyn Fn(&Path) -> Result<()>, steps: &Steps) -> Result<()> {
    let live = root.join(&m.library);
    let staged = root.join(&m.staged);
    let aside_dir = root.join(&m.aside_folder);
    if m.phase == Phase::Ready {
        m.phase = Phase::Moving;
        save(root, m, steps)?;
    }
    if staged.exists() {
        // The live files (if any) are the old library: move them, main file first, each only if present.
        std::fs::create_dir_all(&aside_dir)?;
        for f in sidecars(&live) {
            if !f.exists() {
                continue;
            }
            let dest = aside_dir.join(f.file_name().expect("has a name"));
            if dest.exists() {
                return Err(BackupError::Invalid("the set-aside folder already holds that file".into()));
            }
            rename(&f, &dest, steps)?;
        }
        sync_dir(live.parent());
        steps.point()?;
        aside::set_aside_into(&live, &aside_dir, m.started_ms)?;
        rename(&staged, &live, steps)?;
        sync_dir(live.parent());
        sync_dir(staged.parent());
    } else if !live.exists() {
        // Neither library is at its place: the old one is in the set-aside folder. Put it back.
        return undo(root, m, "the restored library is missing", steps);
    }
    steps.point()?;
    if let Err(e) = check(&live) {
        return undo(root, m, &e.to_string(), steps);
    }
    m.phase = Phase::Active;
    save(root, m, steps)
}

/// The switch did not work: the (bad) new library goes back to its staged name and the old one comes home.
fn undo(root: &Path, m: &mut Marker, why: &str, steps: &Steps) -> Result<()> {
    let live = root.join(&m.library);
    let staged = root.join(&m.staged);
    if live.exists() && !staged.exists() {
        rename(&live, &staged, steps)?;
        sync_dir(live.parent());
    }
    let aside_dir = root.join(&m.aside_folder);
    if aside_dir.exists() {
        steps.point()?;
        aside::put_back(&aside_dir, &live)?;
    }
    m.phase = Phase::Failed;
    m.failure = Some(why.chars().take(200).collect());
    save(root, m, steps)
}

/// "Go back to what I had" (spec 9.3). The restored library must not be open, so this only records the wish; the
/// next launch (`resume`) does the move. Allowed while the window is open.
pub fn request_go_back(root: &Path, now_ms: i64) -> Result<Marker> {
    let Some(mut m) = status(root)? else {
        return Err(BackupError::Invalid("there is nothing to go back to".into()));
    };
    if m.kind != Kind::GoBack || m.phase != Phase::Active || now_ms >= m.window_ends_ms {
        return Err(BackupError::Invalid("going back is not possible now".into()));
    }
    if !root.join(&m.aside_folder).join(&m.library).exists() {
        return Err(BackupError::Invalid("the library you had is no longer there".into()));
    }
    m.phase = Phase::GoingBack;
    save(root, &m, &Steps::default())?;
    Ok(m)
}

fn back(root: &Path, m: &mut Marker, steps: &Steps) -> Result<()> {
    let live = root.join(&m.library);
    let aside_dir = root.join(&m.aside_folder);
    if aside_dir.exists() {
        // While the old main file is still in its folder, whatever is at the live path is the restored library.
        // It moves, whole, to a folder of its own (never deleted here). Once the old main file is back, only the
        // rest of its files (log, shared memory) are left to move, and the live path holds the old library.
        if aside_dir.join(&m.library).exists() {
            let undone = root.join(format!("restore-staging/undone-{}", m.started_ms));
            std::fs::create_dir_all(&undone)?;
            for f in sidecars(&live) {
                if f.exists() {
                    rename(&f, &undone.join(f.file_name().expect("has a name")), steps)?;
                }
            }
            sync_dir(live.parent());
        }
        steps.point()?;
        aside::put_back(&aside_dir, &live)?;
    } else if !live.exists() {
        return Err(BackupError::Invalid("no library to go back to".into()));
    }
    m.phase = Phase::WentBack;
    save(root, m, steps)
}

/// "Keep this library": the restored library is the one to have. Nothing is deleted; the set-aside folder goes
/// when its 30 days are over. For a new computer the shell calls this once the library is in use.
pub fn keep(root: &Path) -> Result<Marker> {
    let Some(mut m) = status(root)? else {
        return Err(BackupError::Invalid("there is nothing to keep".into()));
    };
    match m.phase {
        Phase::Kept => return Ok(m),
        Phase::Active => {}
        _ => return Err(BackupError::Invalid("there is no restored library to keep".into())),
    }
    m.phase = Phase::Kept;
    save(root, &m, &Steps::default())?;
    Ok(m)
}

/// The shell made the restore key the library key; the marker no longer redirects the key lookup.
pub fn mark_promoted(root: &Path) -> Result<Marker> {
    let Some(mut m) = status(root)? else {
        return Err(BackupError::Invalid("there is no restore on record".into()));
    };
    if m.phase != Phase::Kept {
        return Err(BackupError::Invalid("the restored library is not kept yet".into()));
    }
    m.promoted = true;
    save(root, &m, &Steps::default())?;
    Ok(m)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;

    fn write(p: &Path, c: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, c).unwrap();
    }

    fn read(p: &Path) -> Option<String> {
        std::fs::read_to_string(p).ok()
    }

    /// A data folder with an old library (with a log and a shared-memory file) and a staged new one.
    fn world(kind: Kind) -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        write(&root.join("core-memory.sqlite"), "OLD");
        write(&root.join("core-memory.sqlite-wal"), "OLD-WAL");
        write(&root.join("core-memory.sqlite-shm"), "OLD-SHM");
        write(&root.join("restore-staging/core-memory.restored.sqlite"), "NEW");
        let ok = |_: &Path| Ok(());
        stage_ready(
            &root,
            &StageRequest {
                kind,
                library: "core-memory.sqlite",
                staged: "restore-staging/core-memory.restored.sqlite",
                keyed: true,
                now_ms: 100 * DAY,
            },
            &ok,
        )
        .unwrap();
        (d, root)
    }

    /// The test stand-in for the integrity check: the file must say it is the new library.
    fn good(p: &Path) -> Result<()> {
        if read(p).as_deref() == Some("NEW") {
            Ok(())
        } else {
            Err(BackupError::Invalid("not the new library".into()))
        }
    }

    fn bad(_: &Path) -> Result<()> {
        Err(BackupError::Invalid("integrity_check failed".into()))
    }

    /// Whatever the state, the old library is whole somewhere and a library is at the live path or on its way.
    fn old_survives(root: &Path) {
        let m = status(root).unwrap().unwrap();
        let live = root.join(&m.library);
        let aside = root.join(&m.aside_folder).join(&m.library);
        let found = [&live, &aside, &root.join("restore-staging/core-memory.restored.sqlite")]
            .iter()
            .filter_map(|p| read(p))
            .collect::<Vec<_>>();
        assert!(found.iter().any(|c| c == "OLD"), "the old library is lost: {found:?}");
        // Its log travels with it: it is where the main file is, never alone and never gone.
        let wal_home = [
            root.join("core-memory.sqlite-wal"),
            root.join(&m.aside_folder).join("core-memory.sqlite-wal"),
        ];
        assert!(wal_home.iter().any(|p| read(p).as_deref() == Some("OLD-WAL")), "the old log is lost");
    }

    #[test]
    fn happy_path_sets_the_old_library_aside_and_installs_the_new_one() {
        let (_d, root) = world(Kind::GoBack);
        assert_eq!(status(&root).unwrap().unwrap().phase, Phase::Ready);
        let m = resume(&root, 101 * DAY, &good).unwrap().unwrap();
        assert_eq!(m.phase, Phase::Active);
        assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("NEW"));
        let aside = root.join(&m.aside_folder);
        assert_eq!(read(&aside.join("core-memory.sqlite")).as_deref(), Some("OLD"));
        assert_eq!(read(&aside.join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"));
        assert_eq!(read(&aside.join("core-memory.sqlite-shm")).as_deref(), Some("OLD-SHM"));
        assert!(!root.join("core-memory.sqlite-wal").exists(), "no stale log beside the new library");
        assert!(m.restored_is_live());
        // A second launch changes nothing.
        assert_eq!(resume(&root, 102 * DAY, &good).unwrap().unwrap(), m);
    }

    /// A stop (power loss) at every durable step of the switch, then a fresh launch: the new library is installed,
    /// the old one is whole in its folder, and the stopped launch lost nothing. Also stops the recovery itself.
    #[test]
    fn a_stop_at_any_step_then_the_next_launch_finishes_the_switch() {
        let probe = Steps::default();
        let (_d, root) = world(Kind::GoBack);
        resume_with(&root, 101 * DAY, &good, &probe).unwrap();
        let total = probe.count();
        assert!(total >= 8, "the switch has several durable steps ({total})");
        for k in 0..total {
            let (_d, root) = world(Kind::GoBack);
            assert!(resume_with(&root, 101 * DAY, &good, &Steps::stopping_at(k)).is_err());
            old_survives(&root);
            // The stopped launch is followed by one that is also stopped, at every step of the recovery.
            let recovery_total = {
                let (_d2, r2) = world(Kind::GoBack);
                let _ = resume_with(&r2, 101 * DAY, &good, &Steps::stopping_at(k));
                let s = Steps::default();
                resume_with(&r2, 101 * DAY, &good, &s).unwrap();
                s.count()
            };
            for j in 0..recovery_total {
                let (_d3, r3) = world(Kind::GoBack);
                let _ = resume_with(&r3, 101 * DAY, &good, &Steps::stopping_at(k));
                let _ = resume_with(&r3, 101 * DAY, &good, &Steps::stopping_at(j));
                old_survives(&r3);
                let m = resume(&r3, 101 * DAY, &good).unwrap().unwrap();
                assert_eq!(m.phase, Phase::Active, "stop {k} then {j}");
                assert_eq!(read(&r3.join("core-memory.sqlite")).as_deref(), Some("NEW"));
            }
            let m = resume(&root, 101 * DAY, &good).unwrap().unwrap();
            assert_eq!(m.phase, Phase::Active, "stop at step {k}");
            assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("NEW"));
            assert_eq!(read(&root.join(&m.aside_folder).join("core-memory.sqlite")).as_deref(), Some("OLD"));
            assert_eq!(read(&root.join(&m.aside_folder).join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"));
            assert!(!root.join("core-memory.sqlite-wal").exists());
        }
    }

    /// The installed library fails its check: the old one comes home, the new one keeps its staged name, and a
    /// stop at any step of that undo still ends with the old library at the live path.
    #[test]
    fn a_failed_check_puts_everything_back_even_when_stopped_midway() {
        let probe = Steps::default();
        let (_d, root) = world(Kind::GoBack);
        let m = resume_with(&root, 101 * DAY, &bad, &probe).unwrap().unwrap();
        assert_eq!(m.phase, Phase::Failed);
        assert!(m.failure.as_deref().unwrap().contains("integrity_check"));
        assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("OLD"));
        assert_eq!(read(&root.join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"));
        assert_eq!(read(&root.join(&m.staged)).as_deref(), Some("NEW"), "the restored file is kept");
        for k in 0..probe.count() {
            let (_d, root) = world(Kind::GoBack);
            let _ = resume_with(&root, 101 * DAY, &bad, &Steps::stopping_at(k));
            old_survives(&root);
            let m = resume(&root, 101 * DAY, &bad).unwrap().unwrap();
            assert_eq!(m.phase, Phase::Failed, "stop at step {k}");
            assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("OLD"));
            assert_eq!(read(&root.join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"));
            assert_eq!(read(&root.join(&m.staged)).as_deref(), Some("NEW"));
        }
    }

    #[test]
    fn a_new_computer_with_no_library_at_all_installs_too() {
        let (_d, root) = world(Kind::NewComputer);
        for f in ["core-memory.sqlite", "core-memory.sqlite-wal", "core-memory.sqlite-shm"] {
            std::fs::remove_file(root.join(f)).unwrap();
        }
        let m = resume(&root, 101 * DAY, &good).unwrap().unwrap();
        assert_eq!(m.phase, Phase::Active);
        assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("NEW"));
    }

    #[test]
    fn go_back_returns_the_old_library_and_keeps_the_restored_one_in_a_folder() {
        let (_d, root) = world(Kind::GoBack);
        resume(&root, 101 * DAY, &good).unwrap();
        let probe = Steps::default();
        {
            // measure the steps on a copy of the situation
            let (_d2, r2) = world(Kind::GoBack);
            resume(&r2, 101 * DAY, &good).unwrap();
            request_go_back(&r2, 110 * DAY).unwrap();
            resume_with(&r2, 111 * DAY, &good, &probe).unwrap();
        }
        request_go_back(&root, 110 * DAY).unwrap();
        let m = resume(&root, 111 * DAY, &good).unwrap().unwrap();
        assert_eq!(m.phase, Phase::WentBack);
        assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("OLD"));
        assert_eq!(read(&root.join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"));
        let undone = root.join(format!("restore-staging/undone-{}", m.started_ms));
        assert_eq!(read(&undone.join("core-memory.sqlite")).as_deref(), Some("NEW"));
        assert!(!m.restored_is_live());
        // At every step a stop is recovered by the next launch.
        for k in 0..probe.count() {
            let (_d, r) = world(Kind::GoBack);
            resume(&r, 101 * DAY, &good).unwrap();
            request_go_back(&r, 110 * DAY).unwrap();
            let _ = resume_with(&r, 111 * DAY, &good, &Steps::stopping_at(k));
            let m = resume(&r, 111 * DAY, &good).unwrap().unwrap();
            assert_eq!(m.phase, Phase::WentBack, "stop at step {k}");
            assert_eq!(read(&r.join("core-memory.sqlite")).as_deref(), Some("OLD"), "stop at step {k}");
            assert_eq!(read(&r.join("core-memory.sqlite-wal")).as_deref(), Some("OLD-WAL"), "stop at step {k}");
            let undone = r.join(format!("restore-staging/undone-{}", m.started_ms));
            assert_eq!(read(&undone.join("core-memory.sqlite")).as_deref(), Some("NEW"), "stop at step {k}");
        }
    }

    #[test]
    fn going_back_is_only_possible_inside_the_window_and_only_for_go_back() {
        let (_d, root) = world(Kind::GoBack);
        resume(&root, 101 * DAY, &good).unwrap();
        assert!(request_go_back(&root, 130 * DAY).is_err(), "day 30: the window is over");
        let (_d, root) = world(Kind::NewComputer);
        resume(&root, 101 * DAY, &good).unwrap();
        assert!(request_go_back(&root, 102 * DAY).is_err(), "a new computer has nothing to go back to");
        let (_d, root) = world(Kind::GoBack);
        assert!(request_go_back(&root, 101 * DAY).is_err(), "not switched yet");
    }

    #[test]
    fn after_30_days_the_restored_library_is_kept_and_the_old_one_is_removed() {
        let (_d, root) = world(Kind::GoBack);
        let m = resume(&root, 101 * DAY, &good).unwrap().unwrap();
        let aside = root.join(&m.aside_folder);
        let m = resume(&root, 129 * DAY, &good).unwrap().unwrap();
        assert_eq!(m.phase, Phase::Active, "day 29: still the person's choice");
        assert!(aside.exists());
        let m = resume(&root, 130 * DAY + 1, &good).unwrap().unwrap();
        assert_eq!(m.phase, Phase::Kept);
        assert_eq!(read(&root.join("core-memory.sqlite")).as_deref(), Some("NEW"));
        assert!(!aside.exists(), "the old library goes with its 30 days, not before");
    }

    #[test]
    fn keep_deletes_nothing_and_a_restore_cannot_start_over_a_live_window() {
        let (_d, root) = world(Kind::GoBack);
        let m = resume(&root, 101 * DAY, &good).unwrap().unwrap();
        write(&root.join("restore-staging/core-memory.restored.sqlite"), "NEW2");
        let req = StageRequest { kind: Kind::GoBack, library: "core-memory.sqlite", staged: "restore-staging/core-memory.restored.sqlite", keyed: true, now_ms: 102 * DAY };
        assert!(stage_ready(&root, &req, &|_| Ok(())).is_err(), "keep or go back first");
        let kept = keep(&root).unwrap();
        assert_eq!(kept.phase, Phase::Kept);
        assert_eq!(read(&root.join(&m.aside_folder).join("core-memory.sqlite")).as_deref(), Some("OLD"));
        assert!(kept.restored_is_live());
        assert!(mark_promoted(&root).unwrap().promoted);
        assert!(!status(&root).unwrap().unwrap().restored_is_live());
        stage_ready(&root, &req, &|_| Ok(())).unwrap();
    }

    #[test]
    fn staging_refuses_an_unchecked_or_unclosed_library() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        write(&root.join("core-memory.sqlite"), "OLD");
        write(&root.join("restore-staging/s.sqlite"), "NEW");
        let req = StageRequest { kind: Kind::GoBack, library: "core-memory.sqlite", staged: "restore-staging/s.sqlite", keyed: true, now_ms: 5 };
        assert!(stage_ready(root, &req, &bad).is_err());
        assert!(status(root).unwrap().is_none(), "a failed check leaves no marker");
        write(&root.join("restore-staging/s.sqlite-wal"), "pending writes");
        assert!(stage_ready(root, &req, &|_| Ok(())).is_err());
        write(&root.join("restore-staging/s.sqlite-wal"), "");
        stage_ready(root, &req, &|_| Ok(())).unwrap();
        assert!(!root.join("restore-staging/s.sqlite-wal").exists(), "an empty log is dropped");
        clear_ready(root).unwrap();
        assert!(status(root).unwrap().is_none());
    }

    #[test]
    fn a_record_that_still_redirects_the_key_is_never_cleared() {
        let (_d, root) = world(Kind::GoBack);
        resume(&root, 101 * DAY, &good).unwrap();
        clear_ready(&root).unwrap();
        assert_eq!(status(&root).unwrap().unwrap().phase, Phase::Active, "the window is open");
        keep(&root).unwrap();
        clear_ready(&root).unwrap();
        assert_eq!(status(&root).unwrap().unwrap().phase, Phase::Kept, "the restore key is still the library key");
        mark_promoted(&root).unwrap();
        clear_ready(&root).unwrap();
        assert!(status(&root).unwrap().is_none());
    }
}
