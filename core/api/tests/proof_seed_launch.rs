//! The Mac proof job opens a library the seed program made, with no key in the Keychain. The
//! launch must plan a plain open and nothing that waits for a person (no recovery setup, no
//! migration), or the job's window would sit on a screen nobody can answer.

#[path = "../../memory/examples/proof_seed.rs"]
#[allow(dead_code)]
mod proof_seed;

use std::path::Path;

use api::launch_decision::{launch_decision, observe_files, KeyPresence, LaunchAction, LaunchInput, ThisLaunch};
use api::settings::LaunchSettings;

#[test]
fn a_seeded_plain_library_with_no_keys_plans_a_plain_open() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("core-memory.sqlite");
    {
        let store = memory::Store::open(&db, Path::new("")).unwrap();
        proof_seed::seed(&store, dir.path(), chrono::Utc::now().timestamp_millis(), 0);
    }
    let input = LaunchInput {
        files: observe_files(&db),
        db_key: KeyPresence::Absent,
        pending_key: KeyPresence::Absent,
        migrate_at_next_launch: false,
        recording: false,
        settings: LaunchSettings::default(),
        physical_ram_bytes: 64 * 1024 * 1024 * 1024,
        good_launches: 0,
        this_launch: ThisLaunch::default(),
    };
    let plan = launch_decision(&input);
    assert_eq!(plan.steps, vec![LaunchAction::OpenPlain, LaunchAction::StartMcpServer]);
}

#[test]
fn an_empty_data_folder_would_ask_for_the_recovery_setup() {
    // Why the seed runs first: a fresh folder with no database is a new install.
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("core-memory.sqlite");
    let input = LaunchInput {
        files: observe_files(&db),
        db_key: KeyPresence::Absent,
        pending_key: KeyPresence::Absent,
        migrate_at_next_launch: false,
        recording: false,
        settings: LaunchSettings::default(),
        physical_ram_bytes: 8 * 1024 * 1024 * 1024,
        good_launches: 0,
        this_launch: ThisLaunch::default(),
    };
    assert_eq!(launch_decision(&input).steps, vec![LaunchAction::NewInstallOnboarding { reuse_pending_key: false }]);
}
