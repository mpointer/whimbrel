//! Hosted backups on Windows (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, PR (d)).
//!
//! d1a is the engine side only: the scheduler (`scheduler`) and its live inputs (`live`). The Backups card, the
//! Recovery screen and the restore screens come in d1b, d2 and d3; until the Recovery screen saves a key
//! nothing turns backups on, so this runs and does nothing.

pub mod live;
pub mod new_computer;
pub mod new_computer_live;
pub mod recovery_session;
pub mod scheduler;
pub mod start_fresh;
pub mod restore_identity;
pub mod restored_banner;
pub mod swap_launch;
pub mod test_restore;

#[cfg(test)]
mod new_computer_tests;
#[cfg(test)]
mod scheduler_tests;
