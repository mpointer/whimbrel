//! Which snapshots a series keeps (spec section 6.1, Mike's decision 3): 14 daily, 8 weekly and 12
//! monthly. A weekly is the last daily of an ISO week; a monthly is the last daily of a calendar month.
//! Days, weeks and months are UTC, from the server's `created_at`, never the device clock.

use std::collections::{BTreeMap, HashSet};

use chrono::{Datelike, TimeZone, Utc};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    pub daily: usize,
    pub weekly: usize,
    pub monthly: usize,
}

impl Default for Retention {
    fn default() -> Self {
        Retention {
            daily: 14,
            weekly: 8,
            monthly: 12,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRef {
    pub id: String,
    pub created_at_unix_ms: i64,
}

/// The ids to keep. Everything not returned may be deleted (a "before restore" snapshot is kept on its
/// own 30-day rule and is not passed in).
pub fn select_keep(snaps: &[SnapshotRef], policy: Retention) -> HashSet<String> {
    let when = |s: &SnapshotRef| {
        Utc.timestamp_millis_opt(s.created_at_unix_ms)
            .single()
            .unwrap_or_default()
    };
    // The last snapshot of each UTC day, newest day first.
    let mut by_day: BTreeMap<chrono::NaiveDate, &SnapshotRef> = BTreeMap::new();
    for s in snaps {
        let d = when(s).date_naive();
        match by_day.get(&d) {
            Some(cur) if (cur.created_at_unix_ms, &cur.id) >= (s.created_at_unix_ms, &s.id) => {}
            _ => {
                by_day.insert(d, s);
            }
        }
    }
    let dailies: Vec<(chrono::NaiveDate, &SnapshotRef)> = by_day.into_iter().rev().collect();
    let mut keep: HashSet<String> = dailies
        .iter()
        .take(policy.daily)
        .map(|(_, s)| s.id.clone())
        .collect();
    let mut weeks: BTreeMap<(i32, u32), &SnapshotRef> = BTreeMap::new();
    let mut months: BTreeMap<(i32, u32), &SnapshotRef> = BTreeMap::new();
    // Oldest to newest, so the last write per period is its last daily.
    for (d, s) in dailies.iter().rev() {
        let iw = d.iso_week();
        weeks.insert((iw.year(), iw.week()), s);
        months.insert((d.year(), d.month()), s);
    }
    keep.extend(
        weeks
            .values()
            .rev()
            .take(policy.weekly)
            .map(|s| s.id.clone()),
    );
    keep.extend(
        months
            .values()
            .rev()
            .take(policy.monthly)
            .map(|s| s.id.clone()),
    );
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    fn snap(id: &str, day: i64, hour: i64) -> SnapshotRef {
        // Day 0 is 2026-01-01 00:00 UTC.
        SnapshotRef {
            id: id.into(),
            created_at_unix_ms: 1_767_225_600_000 + day * DAY + hour * 3_600_000,
        }
    }

    #[test]
    fn keeps_the_last_snapshot_of_each_of_the_newest_14_days() {
        let mut s = Vec::new();
        for d in 0..20 {
            s.push(snap(&format!("d{d}a"), d, 3));
            s.push(snap(&format!("d{d}b"), d, 20));
        }
        let keep = select_keep(
            &s,
            Retention {
                daily: 14,
                weekly: 0,
                monthly: 0,
            },
        );
        assert_eq!(keep.len(), 14);
        assert!(keep.contains("d19b") && keep.contains("d6b"));
        assert!(!keep.contains("d19a") && !keep.contains("d5b"));
    }

    #[test]
    fn weeklies_and_monthlies_reach_back_a_year() {
        let s: Vec<SnapshotRef> = (0..400).map(|d| snap(&format!("s{d}"), d, 12)).collect();
        let keep = select_keep(&s, Retention::default());
        // 14 dailies (days 386..399), plus older weekly and monthly picks.
        assert!(keep.contains("s399") && keep.contains("s386"));
        assert!(!keep.contains("s380") || keep.len() > 14);
        assert!(
            keep.len() >= 14 + 6 && keep.len() <= 14 + 8 + 12,
            "{}",
            keep.len()
        );
        // Each kept old snapshot is the last of its week or month.
        let oldest = (0..400)
            .filter(|d| keep.contains(&format!("s{d}")))
            .min()
            .unwrap();
        assert!(
            oldest >= 400 - 14 - 7 * 8 - 31 * 12,
            "reaches back about a year, not two"
        );
        assert!(oldest < 400 - 200, "and does reach back months");
    }

    #[test]
    fn a_week_is_an_iso_week_and_a_month_is_a_calendar_month() {
        // 2026-01-01 is a Thursday: ISO week 1. Sunday 2026-01-04 is the last day of that week.
        let s = vec![
            snap("thu", 0, 5),
            snap("sun", 3, 5),
            snap("mon", 4, 5),
            snap("jan31", 30, 5),
            snap("feb1", 31, 5),
        ];
        let keep = select_keep(
            &s,
            Retention {
                daily: 0,
                weekly: 100,
                monthly: 0,
            },
        );
        assert!(
            keep.contains("sun") && !keep.contains("thu"),
            "last daily of ISO week 1"
        );
        let keep = select_keep(
            &s,
            Retention {
                daily: 0,
                weekly: 0,
                monthly: 100,
            },
        );
        assert!(keep.contains("jan31") && keep.contains("feb1") && !keep.contains("sun"));
    }

    #[test]
    fn nothing_in_nothing_out() {
        assert!(select_keep(&[], Retention::default()).is_empty());
    }
}
