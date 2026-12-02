//! When a computer should back up (spec sections 5, 12 and 14). Pure decisions over facts the shell reads
//! (clock, power, free disk, the numbers kept in the library `kv`): no I/O, so Mac and Windows share the
//! rules and the tests pin them.

pub const HOUR_MS: i64 = 60 * 60 * 1000;
pub const DAY_MS: i64 = 24 * HOUR_MS;
/// A verified snapshot younger than this means nothing is due (matches the server's 20 hour rule).
pub const MIN_INTERVAL_MS: i64 = 20 * HOUR_MS;
/// At most this many attempts a day, however they ended.
pub const MAX_ATTEMPTS_PER_DAY: u32 = 6;
/// Free space must be at least this many times the temporary snapshot size.
pub const DISK_MARGIN_NUM: u64 = 12;
pub const DISK_MARGIN_DEN: u64 = 10;
pub const AMBER_AFTER_MS: i64 = 2 * DAY_MS;
pub const RED_AFTER_MS: i64 = 7 * DAY_MS;
pub const RED_AFTER_FAILURES: u32 = 3;
/// The restore dry run happens about once a month.
pub const TEST_RESTORE_EVERY_MS: i64 = 30 * DAY_MS;
const BACKOFF_BASE_MS: i64 = 5 * 60 * 1000;
const BACKOFF_MAX_MS: i64 = 4 * HOUR_MS;

/// What the shell remembers between runs (library `kv`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SchedulerState {
    /// The person turned backups on.
    pub enabled: bool,
    /// The recovery key was saved and the three words typed back (spec section 8.3).
    pub key_confirmed: bool,
    pub last_verified_ms: Option<i64>,
    pub last_attempt_ms: Option<i64>,
    /// Attempts started since the start of the current day (the shell resets it each local day).
    pub attempts_today: u32,
    pub failures_in_row: u32,
    pub last_test_restore_ms: Option<i64>,
}

/// What the shell can see right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Conditions {
    pub signed_in: bool,
    pub on_ac: bool,
    /// Real sleep (a locked screen on AC is not asleep).
    pub asleep: bool,
    pub free_disk_bytes: u64,
    /// `snapshot::scratch_bytes_needed(library)`.
    pub scratch_needed_bytes: u64,
    /// The connection is metered or in low-data mode.
    pub metered: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Wait {
    Off,
    NeedsKey,
    SignedOut,
    NotDue,
    Asleep,
    Power,
    Disk {
        needed_bytes: u64,
    },
    DailyLimit,
    /// A failed attempt backs off; try again at this time.
    Backoff {
        until_ms: i64,
    },
    Wifi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Run,
    Wait(Wait),
}

fn disk_needed(c: &Conditions) -> u64 {
    c.scratch_needed_bytes.saturating_mul(DISK_MARGIN_NUM) / DISK_MARGIN_DEN
}

fn common(s: &SchedulerState, c: &Conditions) -> Option<Wait> {
    if !s.enabled {
        return Some(Wait::Off);
    }
    if !s.key_confirmed {
        return Some(Wait::NeedsKey);
    }
    if !c.signed_in {
        return Some(Wait::SignedOut);
    }
    if c.asleep {
        return Some(Wait::Asleep);
    }
    let needed = disk_needed(c);
    if c.free_disk_bytes < needed {
        return Some(Wait::Disk {
            needed_bytes: needed,
        });
    }
    None
}

/// The scheduled run. A computer that slept for days runs once when it wakes, not once per missed day,
/// because a verified snapshot makes nothing due again.
pub fn decide(now_ms: i64, s: &SchedulerState, c: &Conditions) -> Decision {
    if let Some(w) = common(s, c) {
        return Decision::Wait(w);
    }
    if let Some(v) = s.last_verified_ms {
        if now_ms - v < MIN_INTERVAL_MS {
            return Decision::Wait(Wait::NotDue);
        }
    }
    if !c.on_ac {
        return Decision::Wait(Wait::Power);
    }
    if s.attempts_today >= MAX_ATTEMPTS_PER_DAY {
        return Decision::Wait(Wait::DailyLimit);
    }
    if s.failures_in_row > 0 {
        if let Some(last) = s.last_attempt_ms {
            let exp = s.failures_in_row.min(10);
            let delay = (BACKOFF_BASE_MS << exp.saturating_sub(1)).min(BACKOFF_MAX_MS);
            if now_ms < last + delay {
                return Decision::Wait(Wait::Backoff {
                    until_ms: last + delay,
                });
            }
        }
    }
    Decision::Run
}

/// "Back up now": skips the 20 hour rule, the power rule, the backoff and the daily limit, but never
/// the facts that make it impossible (off, no key, signed out, asleep, no disk).
pub fn decide_manual(s: &SchedulerState, c: &Conditions) -> Decision {
    match common(s, c) {
        Some(w) => Decision::Wait(w),
        None => Decision::Run,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    /// Nothing verified yet.
    NoBackupYet,
    Healthy,
    /// Amber: 2 days or more.
    Behind,
    /// Red: 7 days or more.
    Overdue,
    /// Red: 3 failures in a row.
    Failing,
}

pub fn health(now_ms: i64, last_verified_ms: Option<i64>, failures_in_row: u32) -> Health {
    if failures_in_row >= RED_AFTER_FAILURES {
        return Health::Failing;
    }
    let Some(v) = last_verified_ms else {
        return Health::NoBackupYet;
    };
    let age = now_ms - v;
    if age >= RED_AFTER_MS {
        Health::Overdue
    } else if age >= AMBER_AFTER_MS {
        Health::Behind
    } else {
        Health::Healthy
    }
}

/// The monthly dry run: due after 30 days, on AC, and not on a metered connection. The "Test restore now"
/// button does not use this.
pub fn test_restore_decision(now_ms: i64, s: &SchedulerState, c: &Conditions) -> Decision {
    if let Some(w) = common(s, c) {
        return Decision::Wait(w);
    }
    if s.last_verified_ms.is_none() {
        return Decision::Wait(Wait::NotDue);
    }
    if let Some(t) = s.last_test_restore_ms {
        if now_ms - t < TEST_RESTORE_EVERY_MS {
            return Decision::Wait(Wait::NotDue);
        }
    }
    if !c.on_ac {
        return Decision::Wait(Wait::Power);
    }
    if c.metered {
        return Decision::Wait(Wait::Wifi);
    }
    Decision::Run
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000_000;

    fn ready() -> SchedulerState {
        SchedulerState {
            enabled: true,
            key_confirmed: true,
            last_verified_ms: Some(NOW - 21 * HOUR_MS),
            ..Default::default()
        }
    }
    fn good() -> Conditions {
        Conditions {
            signed_in: true,
            on_ac: true,
            asleep: false,
            free_disk_bytes: 10_000,
            scratch_needed_bytes: 1_000,
            metered: false,
        }
    }

    #[test]
    fn runs_when_due_on_power_awake_with_disk() {
        assert_eq!(decide(NOW, &ready(), &good()), Decision::Run);
        let first = SchedulerState {
            last_verified_ms: None,
            ..ready()
        };
        assert_eq!(decide(NOW, &first, &good()), Decision::Run);
    }

    #[test]
    fn nothing_is_due_inside_twenty_hours() {
        let s = SchedulerState {
            last_verified_ms: Some(NOW - 19 * HOUR_MS),
            ..ready()
        };
        assert_eq!(decide(NOW, &s, &good()), Decision::Wait(Wait::NotDue));
    }

    #[test]
    fn each_blocker_waits_with_its_reason() {
        let off = SchedulerState {
            enabled: false,
            ..ready()
        };
        assert_eq!(decide(NOW, &off, &good()), Decision::Wait(Wait::Off));
        let nokey = SchedulerState {
            key_confirmed: false,
            ..ready()
        };
        assert_eq!(decide(NOW, &nokey, &good()), Decision::Wait(Wait::NeedsKey));
        let out = Conditions {
            signed_in: false,
            ..good()
        };
        assert_eq!(decide(NOW, &ready(), &out), Decision::Wait(Wait::SignedOut));
        let asleep = Conditions {
            asleep: true,
            ..good()
        };
        assert_eq!(decide(NOW, &ready(), &asleep), Decision::Wait(Wait::Asleep));
        let battery = Conditions {
            on_ac: false,
            ..good()
        };
        assert_eq!(decide(NOW, &ready(), &battery), Decision::Wait(Wait::Power));
    }

    #[test]
    fn disk_needs_one_point_two_times_the_scratch_size() {
        let tight = Conditions {
            free_disk_bytes: 1_199,
            ..good()
        };
        assert_eq!(
            decide(NOW, &ready(), &tight),
            Decision::Wait(Wait::Disk {
                needed_bytes: 1_200
            })
        );
        let enough = Conditions {
            free_disk_bytes: 1_200,
            ..good()
        };
        assert_eq!(decide(NOW, &ready(), &enough), Decision::Run);
    }

    #[test]
    fn a_long_sleep_runs_once_not_once_per_missed_day() {
        let mut s = SchedulerState {
            last_verified_ms: Some(NOW - 5 * DAY_MS),
            ..ready()
        };
        assert_eq!(decide(NOW, &s, &good()), Decision::Run);
        s.last_verified_ms = Some(NOW);
        assert_eq!(
            decide(NOW + HOUR_MS, &s, &good()),
            Decision::Wait(Wait::NotDue)
        );
    }

    #[test]
    fn failures_back_off_and_the_day_is_capped_at_six_attempts() {
        let s = SchedulerState {
            failures_in_row: 1,
            last_attempt_ms: Some(NOW - 60_000),
            attempts_today: 1,
            ..ready()
        };
        assert_eq!(
            decide(NOW, &s, &good()),
            Decision::Wait(Wait::Backoff {
                until_ms: NOW - 60_000 + 5 * 60_000
            })
        );
        assert_eq!(decide(NOW + 5 * 60_000, &s, &good()), Decision::Run);
        let two = SchedulerState {
            failures_in_row: 2,
            ..s.clone()
        };
        assert_eq!(
            decide(NOW, &two, &good()),
            Decision::Wait(Wait::Backoff {
                until_ms: NOW - 60_000 + 10 * 60_000
            })
        );
        let huge = SchedulerState {
            failures_in_row: 40,
            ..s.clone()
        };
        assert_eq!(
            decide(NOW, &huge, &good()),
            Decision::Wait(Wait::Backoff {
                until_ms: NOW - 60_000 + 4 * HOUR_MS
            })
        );
        let capped = SchedulerState {
            attempts_today: 6,
            failures_in_row: 0,
            ..s
        };
        assert_eq!(
            decide(NOW, &capped, &good()),
            Decision::Wait(Wait::DailyLimit)
        );
    }

    #[test]
    fn back_up_now_skips_the_rules_that_are_only_about_timing() {
        let s = SchedulerState {
            last_verified_ms: Some(NOW - HOUR_MS),
            attempts_today: 6,
            failures_in_row: 3,
            last_attempt_ms: Some(NOW),
            ..ready()
        };
        let battery = Conditions {
            on_ac: false,
            ..good()
        };
        assert_eq!(decide_manual(&s, &battery), Decision::Run);
        let asleep = Conditions {
            asleep: true,
            ..good()
        };
        assert_eq!(decide_manual(&s, &asleep), Decision::Wait(Wait::Asleep));
        let nokey = SchedulerState {
            key_confirmed: false,
            ..s
        };
        assert_eq!(
            decide_manual(&nokey, &good()),
            Decision::Wait(Wait::NeedsKey)
        );
    }

    #[test]
    fn health_goes_amber_at_two_days_and_red_at_seven_or_three_failures() {
        assert_eq!(health(NOW, None, 0), Health::NoBackupYet);
        assert_eq!(health(NOW, Some(NOW - 47 * HOUR_MS), 0), Health::Healthy);
        assert_eq!(health(NOW, Some(NOW - 48 * HOUR_MS), 0), Health::Behind);
        assert_eq!(health(NOW, Some(NOW - 7 * DAY_MS), 0), Health::Overdue);
        assert_eq!(health(NOW, Some(NOW), 2), Health::Healthy);
        assert_eq!(health(NOW, Some(NOW), 3), Health::Failing);
        assert_eq!(health(NOW, None, 3), Health::Failing);
    }

    #[test]
    fn monthly_test_restore_waits_for_power_wifi_and_a_month() {
        let s = SchedulerState {
            last_test_restore_ms: Some(NOW - 31 * DAY_MS),
            ..ready()
        };
        assert_eq!(test_restore_decision(NOW, &s, &good()), Decision::Run);
        let young = SchedulerState {
            last_test_restore_ms: Some(NOW - 10 * DAY_MS),
            ..ready()
        };
        assert_eq!(
            test_restore_decision(NOW, &young, &good()),
            Decision::Wait(Wait::NotDue)
        );
        let battery = Conditions {
            on_ac: false,
            ..good()
        };
        assert_eq!(
            test_restore_decision(NOW, &s, &battery),
            Decision::Wait(Wait::Power)
        );
        let metered = Conditions {
            metered: true,
            ..good()
        };
        assert_eq!(
            test_restore_decision(NOW, &s, &metered),
            Decision::Wait(Wait::Wifi)
        );
        let never = SchedulerState {
            last_verified_ms: None,
            ..ready()
        };
        assert_eq!(
            test_restore_decision(NOW, &never, &good()),
            Decision::Wait(Wait::NotDue)
        );
        // Never tested before, with a verified snapshot: due.
        assert_eq!(test_restore_decision(NOW, &ready(), &good()), Decision::Run);
    }
}
