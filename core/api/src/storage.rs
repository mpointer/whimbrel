//! When to compact the database (`memory::Store::compact`): only when it gives back a real
//! amount of disk, and never when the disk can't hold the rewrite. `VACUUM` writes a new copy of
//! the database before dropping the old one, and in WAL mode the compacted pages also pass
//! through the WAL, so it needs about twice the file's size in free space.

use memory::DbSpace;

/// Free space inside the file below which compacting isn't worth holding the store for.
pub const MIN_FREE_BYTES: i64 = 256 * 1024 * 1024;

/// The share of the file that must be free, in percent. Was a quarter, which a 3.9 GB database with
/// 582 MB (15%) free never reached (perf review item 39). Automatic compaction runs only while the
/// computer is idle and on power (the shells' hourly check), so a lower bar costs no one a wait.
pub const MIN_FREE_PERCENT: i64 = 10;

/// Whether `space` has enough free pages to be worth a compaction (the disk rule aside).
pub fn worth_compacting(space: &DbSpace) -> bool {
    let free = space.free_bytes();
    free * 100 >= space.file_bytes() * MIN_FREE_PERCENT && free >= MIN_FREE_BYTES
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompactDecision {
    Run,
    /// Less than `MIN_FREE_PERCENT` of the file, or under `MIN_FREE_BYTES`, is free.
    NotWorthIt,
    /// The volume has less free space than the rewrite needs (twice the file).
    NotEnoughDisk { need_bytes: i64 },
}

/// `forced` (the user asked) skips the worth-it rule, never the disk rule.
pub fn decide(space: &DbSpace, volume_free_bytes: i64, forced: bool) -> CompactDecision {
    let file = space.file_bytes();
    if volume_free_bytes < 2 * file {
        return CompactDecision::NotEnoughDisk { need_bytes: 2 * file };
    }
    if forced {
        return CompactDecision::Run;
    }
    if worth_compacting(space) {
        CompactDecision::Run
    } else {
        CompactDecision::NotWorthIt
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: i64 = 1024 * 1024 * 1024;
    const MB: i64 = 1024 * 1024;

    /// A file of `file` bytes with `free` of them free, in 4 KB pages.
    fn space(file: i64, free: i64) -> DbSpace {
        DbSpace { page_size: 4096, page_count: file / 4096, freelist_count: free / 4096 }
    }

    #[test]
    fn forced_runs_when_disk_fits() {
        assert_eq!(decide(&space(3 * GB, 0), 10 * GB, true), CompactDecision::Run);
    }

    #[test]
    fn forced_refused_without_disk() {
        assert_eq!(
            decide(&space(3 * GB, GB), GB, true),
            CompactDecision::NotEnoughDisk { need_bytes: 6 * GB }
        );
    }

    #[test]
    fn needs_twice_the_file() {
        // WAL mode: a temporary copy plus the compacted pages in the WAL.
        assert_eq!(
            decide(&space(3 * GB, GB), 5 * GB, true),
            CompactDecision::NotEnoughDisk { need_bytes: 6 * GB }
        );
        assert_eq!(decide(&space(3 * GB, GB), 6 * GB, true), CompactDecision::Run);
    }

    #[test]
    fn small_free_space_not_worth_it() {
        assert_eq!(decide(&space(3 * GB, 100 * MB), 10 * GB, false), CompactDecision::NotWorthIt);
    }

    #[test]
    fn quarter_free_runs() {
        assert_eq!(decide(&space(3 * GB, GB), 10 * GB, false), CompactDecision::Run);
    }

    #[test]
    fn a_tenth_free_runs() {
        // The measured case (perf review item 39): 3.9 GB with 582 MB free.
        assert_eq!(decide(&space(3_900 * MB, 582 * MB), 10 * GB, false), CompactDecision::Run);
        assert_eq!(decide(&space(3 * GB, 300 * MB), 10 * GB, false), CompactDecision::NotWorthIt, "just under a tenth");
    }

    #[test]
    fn under_a_tenth_not_worth_it() {
        assert_eq!(decide(&space(10 * GB, 900 * MB), 30 * GB, false), CompactDecision::NotWorthIt);
    }

    #[test]
    fn a_large_share_of_a_small_file_is_still_not_worth_it() {
        assert_eq!(decide(&space(400 * MB, 200 * MB), 10 * GB, false), CompactDecision::NotWorthIt);
    }

    #[test]
    fn worth_compacting_matches_the_decision() {
        assert!(worth_compacting(&space(3 * GB, GB)));
        assert!(!worth_compacting(&space(3 * GB, 100 * MB)));
    }
}
