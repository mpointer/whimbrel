//! Ticket checks for the relay. The format lives in `relay-proto`, shared with the app.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub use relay_proto::{is_valid_label, verify_ticket, Ticket, TicketError};

/// The longest a ticket may run ahead of the relay's clock: its one-hour life plus 5 minutes of
/// clock skew. A ticket expiring later is refused, so a leaked signing mistake cannot mint a
/// ticket that lasts for years.
pub const MAX_TICKET_AHEAD_SECS: u64 = 3600 + 300;

/// True when `exp_unix` is further ahead of `now` than a real ticket can be.
pub fn expires_too_late(exp_unix: u64, now: u64) -> bool {
    exp_unix > now.saturating_add(MAX_TICKET_AHEAD_SECS)
}

/// Seconds since the Unix epoch, by the system clock.
pub fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Time left until `exp_unix`, by the system clock. Zero if it has passed.
pub fn time_left(exp_unix: u64) -> Duration {
    let exp = UNIX_EPOCH + Duration::from_secs(exp_unix);
    exp.duration_since(SystemTime::now()).unwrap_or(Duration::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_left_counts_down_to_zero() {
        assert_eq!(time_left(0), Duration::ZERO);
        assert_eq!(time_left(now_unix().saturating_sub(5)), Duration::ZERO);
        let left = time_left(now_unix() + 60);
        assert!(left > Duration::from_secs(58) && left <= Duration::from_secs(60), "{left:?}");
    }
}
