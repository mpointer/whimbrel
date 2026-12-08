//! The banner after a restore over an existing library (c4b), driven by marker fixtures: nothing on Windows creates a
//! `GoBack` marker until c4c, so the states are built the way the swap builds them.

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use backup::swap::{self, Kind, Marker, Phase, StageRequest};
use backup::BackupError;

use super::*;
use crate::backup::swap_launch::resume_with_check;
use crate::db_key::{DbKeyStore, KeyBytes, Lookup};
use crate::secrets::{MemorySecrets, SecretStore, SYNC_SERVICE};

const LIB: &str = "core-memory.sqlite";
const STAGED: &str = "restore-staging/core-memory.restored.sqlite";
const DAY: i64 = 86_400_000;
const START: i64 = 2_000;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("whimbrel-banner-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("restore-staging")).unwrap();
    dir
}

fn secrets() -> Arc<dyn SecretStore> {
    let s: Arc<dyn SecretStore> = Arc::new(MemorySecrets::default());
    s.set(SYNC_SERVICE, "db-key", &[1u8; 32]).unwrap();
    s.set(SYNC_SERVICE, "db-key-restore", &[2u8; 32]).unwrap();
    s
}

fn ok(_: &Path, _: Option<&KeyBytes>) -> Result<(), BackupError> {
    Ok(())
}

/// A restore over an existing library, switched to at `START`: the restored library is live, the old one is set aside.
fn active(tag: &str, kind: Kind) -> (PathBuf, Arc<dyn SecretStore>) {
    let root = scratch(tag);
    std::fs::write(root.join(LIB), b"old library").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    let s = secrets();
    resume_with_check(&root, &s, START, &ok).unwrap();
    (root, s)
}

fn marker(kind: Kind, phase: Phase) -> Marker {
    Marker {
        v: 1,
        kind,
        phase,
        library: LIB.into(),
        staged: STAGED.into(),
        aside_folder: "aside/x".into(),
        keyed: true,
        started_ms: START,
        window_ends_ms: START + 30 * DAY,
        promoted: false,
        failure: None,
    }
}

struct Calls {
    forgot: Cell<u32>,
    woke: Cell<u32>,
}

fn calls() -> Calls {
    Calls { forgot: Cell::new(0), woke: Cell::new(0) }
}

fn run<R>(c: &Calls, f: impl FnOnce(&Hooks<'_>) -> R) -> R {
    let forget = || c.forgot.set(c.forgot.get() + 1);
    let wake = || c.woke.set(c.woke.get() + 1);
    f(&Hooks { forget_old_identity: &forget, wake_sync: &wake })
}

#[test]
fn sync_is_paused_only_for_a_restore_over_a_library_in_its_open_phases() {
    for (phase, paused) in [
        (Phase::Ready, false),
        (Phase::Moving, true),
        (Phase::Active, true),
        (Phase::GoingBack, true),
        (Phase::WentBack, false),
        (Phase::Kept, false),
        (Phase::Failed, false),
    ] {
        assert_eq!(sync_paused_for(&marker(Kind::GoBack, phase)), paused, "go back, {phase:?}");
        assert!(!sync_paused_for(&marker(Kind::NewComputer, phase)), "a new computer never pauses sync, {phase:?}");
    }
}

#[test]
fn no_marker_shows_nothing_and_pauses_nothing() {
    let root = scratch("none");
    assert_eq!(shown(&root, START), Shown::None);
    assert!(!sync_paused(&root));
}

#[test]
fn a_new_computer_shows_no_banner() {
    let (root, _) = active("newcomp", Kind::NewComputer);
    assert_eq!(shown(&root, START + DAY), Shown::None);
    assert!(!sync_paused(&root));
}

#[test]
fn the_choice_is_offered_until_day_30_and_sync_waits_for_it() {
    let (root, _) = active("choose", Kind::GoBack);
    assert_eq!(shown(&root, START + DAY), Shown::Choose { until_ms: START + 30 * DAY });
    assert!(sync_paused(&root));
}

#[test]
fn a_failed_switch_is_shown_and_pauses_nothing() {
    let root = scratch("failed");
    std::fs::write(root.join(LIB), b"old library").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind: Kind::GoBack, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    resume_with_check(&root, &secrets(), START, &|_: &Path, _: Option<&KeyBytes>| Err(BackupError::Invalid("bad".into()))).unwrap();
    assert_eq!(shown(&root, START), Shown::Failed);
    assert!(!sync_paused(&root));
}

#[test]
fn keep_lifts_the_pause_makes_the_restore_key_db_key_and_wakes_sync() {
    let (root, s) = active("keep", Kind::GoBack);
    let c = calls();
    run(&c, |h| keep(&root, &s, h)).unwrap();
    let m = swap::status(&root).unwrap().unwrap();
    assert_eq!((m.phase, m.promoted), (Phase::Kept, true));
    assert!(!sync_paused(&root));
    assert_eq!(shown(&root, START + DAY), Shown::None, "kept inside the window: nothing to say");
    assert_eq!((c.forgot.get(), c.woke.get()), (1, 1));
    assert!(matches!(DbKeyStore::new(s.clone()).lookup(), Lookup::Found(k) if k == KeyBytes::new([2; 32])), "db-key is the restored library's key");
    assert_eq!(s.get(SYNC_SERVICE, "db-key-previous").unwrap(), Some(vec![1u8; 32]), "the old key is kept in a previous slot");
}

#[test]
fn keep_with_nothing_to_keep_does_not_touch_anything() {
    let root = scratch("nokeep");
    let c = calls();
    assert!(run(&c, |h| keep(&root, &secrets(), h)).is_err());
    assert_eq!((c.forgot.get(), c.woke.get()), (0, 0));
}

#[test]
fn go_back_is_a_wish_for_the_next_launch_and_sync_stays_paused() {
    let (root, _) = active("goback", Kind::GoBack);
    go_back(&root, START + DAY).unwrap();
    assert_eq!(shown(&root, START + DAY), Shown::RestartToGoBack);
    assert!(sync_paused(&root), "still the restored library until the restart");
}

#[test]
fn going_back_is_refused_after_the_window() {
    let (root, _) = active("late", Kind::GoBack);
    assert!(go_back(&root, START + 31 * DAY).is_err());
    assert_eq!(shown(&root, START + DAY), Shown::Choose { until_ms: START + 30 * DAY }, "nothing changed");
}

#[test]
fn the_next_launch_after_go_back_puts_the_old_library_back_and_clears_the_pause() {
    let (root, s) = active("wentback", Kind::GoBack);
    go_back(&root, START + DAY).unwrap();
    resume_with_check(&root, &s, START + 2 * DAY, &ok).unwrap();
    assert_eq!(std::fs::read(root.join(LIB)).unwrap(), b"old library");
    assert!(!sync_paused(&root));
    assert_eq!(shown(&root, START + 2 * DAY), Shown::None);
    assert!(matches!(DbKeyStore::new(s).lookup(), Lookup::Found(k) if k == KeyBytes::new([1; 32])), "db-key never moved");
}

#[test]
fn day_30_keeps_the_library_and_says_so_once() {
    let (root, s) = active("day30", Kind::GoBack);
    let late = START + 31 * DAY;
    resume_with_check(&root, &s, late, &ok).unwrap();
    swap_launch::promote_if_kept(&root, &DbKeyStore::new(s.clone()));
    assert_eq!(shown(&root, late), Shown::Removed { on_ms: START + 30 * DAY });
    let c = calls();
    run(&c, |h| dismiss(&root, late, h));
    assert_eq!(c.forgot.get(), 1, "the old identity goes when the line is read");
    assert_eq!(shown(&root, late), Shown::None);
    assert!(swap::status(&root).unwrap().is_none(), "the record is cleared");
}

#[test]
fn dismissing_a_failure_clears_it_and_forgets_nothing() {
    let root = scratch("dismissfail");
    std::fs::write(root.join(LIB), b"old library").unwrap();
    std::fs::write(root.join(STAGED), b"restored library").unwrap();
    swap::stage_ready(&root, &StageRequest { kind: Kind::GoBack, library: LIB, staged: STAGED, keyed: true, now_ms: START }, &|_| Ok(())).unwrap();
    resume_with_check(&root, &secrets(), START, &|_: &Path, _: Option<&KeyBytes>| Err(BackupError::Invalid("bad".into()))).unwrap();
    let c = calls();
    run(&c, |h| dismiss(&root, START, h));
    assert_eq!(c.forgot.get(), 0);
    assert!(swap::status(&root).unwrap().is_none());
}

#[test]
fn the_indexing_line_applies_while_a_restored_library_is_in_use_of_either_kind() {
    let root = scratch("indexing-none");
    assert!(!indexing_applies(&root), "no restore on record");
    for (tag, kind) in [("indexing-new", Kind::NewComputer), ("indexing-go", Kind::GoBack)] {
        let (root, s) = active(tag, kind);
        assert!(indexing_applies(&root), "{tag}: active");
        if kind == Kind::GoBack {
            go_back(&root, START + DAY).unwrap();
            assert!(!indexing_applies(&root), "going back: the restored library is on its way out");
            resume_with_check(&root, &s, START + 2 * DAY, &ok).unwrap();
            assert!(!indexing_applies(&root), "went back");
        }
    }
}

#[test]
fn the_indexing_percent_is_never_shown_for_a_finished_or_empty_index_and_never_reaches_100() {
    assert_eq!(indexing_percent(0, 0), None, "nothing to build");
    assert_eq!(indexing_percent(10, 10), None, "finished");
    assert_eq!(indexing_percent(11, 10), None);
    assert_eq!(indexing_percent(0, 10), Some(0));
    assert_eq!(indexing_percent(4, 10), Some(40));
    assert_eq!(indexing_percent(999, 1000), Some(99));
    assert_eq!(indexing_percent(-5, 10), Some(0));
}
