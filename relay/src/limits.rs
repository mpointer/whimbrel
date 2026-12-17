//! Abuse limits for public connections: per label and per source address.
//!
//! Fixed one-minute windows, kept per label and per address and pruned once a minute. The clock
//! is a parameter (`now`), so tests move time by adding to an `Instant`. Nothing here is ever
//! logged by name: only per-reason totals leave this module (`Limiter::take_counts`).

use std::collections::HashMap;
use std::fmt;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Length of every counting window.
pub const WINDOW: Duration = Duration::from_secs(60);

/// The limits. Per label unless the name says otherwise.
#[derive(Clone, Debug)]
pub struct Limits {
    pub new_conns_per_label_per_min: u32,
    pub open_conns_per_label: u32,
    /// One source address may hold this many of a label's open slots, so it cannot lock out
    /// the real client. Cloud clients share a few addresses, so this stays well above 1.
    pub open_conns_per_label_per_ip: u32,
    pub bytes_per_label_per_min: u64,
    pub new_conns_per_ip_per_min: u32,
    /// Renewals one tunnel may send in a minute. The app sends one at a time and waits for the
    /// answer, on a new ticket or a wake, so a burst past this is abuse and closes the tunnel.
    pub renewals_per_tunnel_per_min: u32,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            new_conns_per_label_per_min: 120,
            open_conns_per_label: 32,
            open_conns_per_label_per_ip: 16,
            bytes_per_label_per_min: 64 * 1024 * 1024,
            new_conns_per_ip_per_min: 300,
            renewals_per_tunnel_per_min: 12,
        }
    }
}

/// Why a connection was refused. Only ever counted, never logged with a name or address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    LabelRate,
    LabelOpen,
    LabelBytes,
    IpRate,
    PublicCap,
    ControlCap,
    FarTicket,
    IpOpen,
}

const REASONS: [Reason; 8] = [
    Reason::LabelRate,
    Reason::LabelOpen,
    Reason::LabelBytes,
    Reason::IpRate,
    Reason::PublicCap,
    Reason::ControlCap,
    Reason::FarTicket,
    Reason::IpOpen,
];

/// Totals refused by reason since the last `take_counts`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub label_rate: u64,
    pub label_open: u64,
    pub label_bytes: u64,
    pub ip_rate: u64,
    pub public_cap: u64,
    pub control_cap: u64,
    pub far_ticket: u64,
    pub ip_open: u64,
}

impl Counts {
    pub fn is_empty(&self) -> bool {
        *self == Counts::default()
    }
}

impl fmt::Display for Counts {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "refused in the last minute: label_rate={} label_open={} label_bytes={} ip_rate={} public_cap={} control_cap={} far_ticket={} ip_open={}",
            self.label_rate, self.label_open, self.label_bytes, self.ip_rate, self.public_cap, self.control_cap, self.far_ticket, self.ip_open
        )
    }
}

pub enum Admit {
    Yes(Guard),
    No,
}

impl Admit {
    pub fn is_yes(&self) -> bool {
        matches!(self, Admit::Yes(_))
    }
}

struct LabelState {
    start: Instant,
    new: u32,
    bytes: u64,
    open: u32,
    open_by_ip: HashMap<IpAddr, u32>,
}

struct IpState {
    start: Instant,
    count: u32,
}

#[derive(Default)]
struct State {
    labels: HashMap<String, LabelState>,
    ips: HashMap<IpAddr, IpState>,
    last_prune: Option<Instant>,
}

struct Shared {
    limits: Limits,
    state: Mutex<State>,
    refused: [AtomicU64; REASONS.len()],
}

impl Shared {
    fn note(&self, r: Reason) {
        self.refused[r as usize].fetch_add(1, Ordering::Relaxed);
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// The limits and their counters. Clones share state.
#[derive(Clone)]
pub struct Limiter {
    shared: Arc<Shared>,
}

impl Limiter {
    pub fn new(limits: Limits) -> Limiter {
        Limiter {
            shared: Arc::new(Shared {
                limits,
                state: Mutex::new(State::default()),
                refused: std::array::from_fn(|_| AtomicU64::new(0)),
            }),
        }
    }

    pub fn limits(&self) -> &Limits {
        &self.shared.limits
    }

    /// Counts one refusal that was decided elsewhere (a global cap, a ticket check).
    pub fn note(&self, r: Reason) {
        self.shared.note(r);
    }

    /// Decides whether a new public connection for `label` from `ip` may open a stream. A refusal
    /// changes no window; an admission counts against the label and the address.
    pub fn admit(&self, label: &str, ip: IpAddr, now: Instant) -> Admit {
        let s = &self.shared;
        let l = &s.limits;
        let mut guard = s.lock();
        let st = &mut *guard;
        prune(st, now);
        let ip_count = match st.ips.get(&ip) {
            Some(i) if now < i.start + WINDOW => i.count,
            _ => 0,
        };
        let label_state = st.labels.entry(label.to_string()).or_insert(LabelState { start: now, new: 0, bytes: 0, open: 0, open_by_ip: HashMap::new() });
        roll(label_state, now);
        let refuse = if label_state.open >= l.open_conns_per_label {
            Some(Reason::LabelOpen)
        } else if label_state.open_by_ip.get(&ip).copied().unwrap_or(0) >= l.open_conns_per_label_per_ip {
            Some(Reason::IpOpen)
        } else if label_state.new >= l.new_conns_per_label_per_min {
            Some(Reason::LabelRate)
        } else if label_state.bytes >= l.bytes_per_label_per_min {
            Some(Reason::LabelBytes)
        } else if ip_count >= l.new_conns_per_ip_per_min {
            Some(Reason::IpRate)
        } else {
            None
        };
        if let Some(r) = refuse {
            s.note(r);
            return Admit::No;
        }
        label_state.new += 1;
        label_state.open += 1;
        *label_state.open_by_ip.entry(ip).or_insert(0) += 1;
        let entry = st.ips.entry(ip).or_insert(IpState { start: now, count: 0 });
        if now >= entry.start + WINDOW {
            *entry = IpState { start: now, count: 0 };
        }
        entry.count += 1;
        Admit::Yes(Guard { shared: s.clone(), label: label.to_string(), ip })
    }

    /// The refusals since the last call, and resets them.
    pub fn take_counts(&self) -> Counts {
        let t = |r: Reason| self.shared.refused[r as usize].swap(0, Ordering::Relaxed);
        Counts {
            label_rate: t(Reason::LabelRate),
            label_open: t(Reason::LabelOpen),
            label_bytes: t(Reason::LabelBytes),
            ip_rate: t(Reason::IpRate),
            public_cap: t(Reason::PublicCap),
            control_cap: t(Reason::ControlCap),
            far_ticket: t(Reason::FarTicket),
            ip_open: t(Reason::IpOpen),
        }
    }
}

fn roll(l: &mut LabelState, now: Instant) {
    if now >= l.start + WINDOW {
        l.start = now;
        l.new = 0;
        l.bytes = 0;
    }
}

/// Drops windows that have ended, at most once a window. Labels with open connections stay.
fn prune(st: &mut State, now: Instant) {
    if matches!(st.last_prune, Some(p) if now < p + WINDOW) {
        return;
    }
    st.last_prune = Some(now);
    st.labels.retain(|_, l| l.open > 0 || now < l.start + WINDOW);
    st.ips.retain(|_, i| now < i.start + WINDOW);
}

/// Concurrent connections per source address. Taken when the address is known and held, as a
/// `SlotGuard`, for as long as the connection should count.
#[derive(Clone)]
pub struct IpSlots {
    max: usize,
    held: Arc<Mutex<HashMap<IpAddr, usize>>>,
}

impl IpSlots {
    pub fn new(max: usize) -> IpSlots {
        IpSlots { max, held: Arc::new(Mutex::new(HashMap::new())) }
    }

    pub fn try_take(&self, ip: IpAddr) -> Option<SlotGuard> {
        let mut held = self.held.lock().unwrap_or_else(|e| e.into_inner());
        let n = held.entry(ip).or_insert(0);
        if *n >= self.max {
            return None;
        }
        *n += 1;
        Some(SlotGuard { slots: self.clone(), ip })
    }
}

pub struct SlotGuard {
    slots: IpSlots,
    ip: IpAddr,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        let mut held = self.slots.held.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = held.get_mut(&self.ip) {
            *n -= 1;
            if *n == 0 {
                held.remove(&self.ip);
            }
        }
    }
}

/// One admitted connection. Dropping it frees the label's open slot.
pub struct Guard {
    shared: Arc<Shared>,
    label: String,
    ip: IpAddr,
}

impl Guard {
    /// Counts bytes carried for this label in the current window.
    pub fn add_bytes(&self, n: u64) {
        self.add_bytes_at(n, Instant::now());
    }

    pub fn add_bytes_at(&self, n: u64, now: Instant) {
        let mut st = self.shared.lock();
        if let Some(l) = st.labels.get_mut(&self.label) {
            roll(l, now);
            l.bytes = l.bytes.saturating_add(n);
        }
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let mut st = self.shared.lock();
        if let Some(l) = st.labels.get_mut(&self.label) {
            l.open = l.open.saturating_sub(1);
            if let Some(n) = l.open_by_ip.get_mut(&self.ip) {
                *n -= 1;
                if *n == 0 {
                    l.open_by_ip.remove(&self.ip);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ip(n: u8) -> IpAddr {
        IpAddr::from([10, 0, 0, n])
    }

    fn yes(a: Admit) -> Guard {
        match a {
            Admit::Yes(g) => g,
            Admit::No => panic!("refused"),
        }
    }

    /// Limits where only the one under test can bind.
    fn loose() -> Limits {
        Limits {
            new_conns_per_label_per_min: 1_000_000,
            open_conns_per_label: 1_000_000,
            open_conns_per_label_per_ip: 1_000_000,
            bytes_per_label_per_min: u64::MAX,
            new_conns_per_ip_per_min: 1_000_000,
            renewals_per_tunnel_per_min: 1_000_000,
        }
    }

    #[test]
    fn the_defaults_are_the_published_values() {
        let d = Limits::default();
        assert_eq!(
            (d.new_conns_per_label_per_min, d.open_conns_per_label, d.bytes_per_label_per_min, d.new_conns_per_ip_per_min),
            (120, 32, 64 * 1024 * 1024, 300)
        );
        assert_eq!(d.renewals_per_tunnel_per_min, 12);
    }

    #[test]
    fn one_source_cannot_take_all_of_a_labels_slots() {
        let lim = Limiter::new(Limits { new_conns_per_label_per_min: 1000, new_conns_per_ip_per_min: 1000, ..Limits::default() });
        let t = Instant::now();
        let held: Vec<Guard> = (0..16).map(|_| yes(lim.admit("abc", ip(1), t))).collect();
        assert!(!lim.admit("abc", ip(1), t).is_yes(), "the 17th from one source");
        assert!(lim.admit("abc", ip(2), t).is_yes(), "another source is still admitted");
        assert!(lim.admit("other", ip(1), t).is_yes(), "the same source on another label");
        drop(held);
        assert!(lim.admit("abc", ip(1), t).is_yes());
        assert_eq!(lim.take_counts().ip_open, 1);
    }

    #[test]
    fn per_ip_slots_are_freed_on_drop() {
        let slots = IpSlots::new(2);
        let a = slots.try_take(ip(1)).unwrap();
        let _b = slots.try_take(ip(1)).unwrap();
        assert!(slots.try_take(ip(1)).is_none());
        assert!(slots.try_take(ip(2)).is_some());
        drop(a);
        assert!(slots.try_take(ip(1)).is_some());
    }

    #[test]
    fn the_121st_connection_in_a_minute_is_refused() {
        let lim = Limiter::new(Limits { open_conns_per_label: 1000, new_conns_per_ip_per_min: 1000, ..Limits::default() });
        let t = Instant::now();
        for i in 0..120 {
            // Guards drop at once, so only the rate can refuse.
            assert!(lim.admit("abc", ip(1), t + Duration::from_millis(i)).is_yes(), "{i}");
        }
        assert!(!lim.admit("abc", ip(1), t + Duration::from_secs(30)).is_yes());
        // Another label is not affected.
        assert!(lim.admit("other", ip(1), t + Duration::from_secs(30)).is_yes());
    }

    #[test]
    fn a_closed_connection_frees_its_slot() {
        let lim = Limiter::new(Limits { new_conns_per_label_per_min: 1000, new_conns_per_ip_per_min: 1000, ..Limits::default() });
        let t = Instant::now();
        let guards: Vec<Guard> = (0..32).map(|i| yes(lim.admit("abc", ip(1 + i / 16), t))).collect();
        assert!(!lim.admit("abc", ip(9), t).is_yes(), "the 33rd open connection");
        drop(guards);
        assert!(lim.admit("abc", ip(9), t).is_yes());
    }

    #[test]
    fn one_ip_cannot_open_more_than_300_a_minute_across_labels() {
        let lim = Limiter::new(Limits::default());
        let t = Instant::now();
        for i in 0..300 {
            // A new label each time, so no per-label limit can bind.
            assert!(lim.admit(&format!("label{i}"), ip(7), t).is_yes(), "{i}");
        }
        assert!(!lim.admit("label300", ip(7), t).is_yes());
        assert!(lim.admit("label300", ip(8), t).is_yes(), "another address is fine");
    }

    #[test]
    fn limits_reset_after_a_minute() {
        let lim = Limiter::new(Limits {
            new_conns_per_label_per_min: 2,
            new_conns_per_ip_per_min: 2,
            ..loose()
        });
        let t = Instant::now();
        assert!(lim.admit("abc", ip(1), t).is_yes());
        assert!(lim.admit("abc", ip(1), t).is_yes());
        assert!(!lim.admit("abc", ip(1), t + Duration::from_secs(59)).is_yes());
        assert!(lim.admit("abc", ip(1), t + Duration::from_secs(61)).is_yes());
    }

    #[test]
    fn the_byte_limit_refuses_new_connections_until_the_window_ends() {
        let lim = Limiter::new(Limits { bytes_per_label_per_min: 1000, ..loose() });
        let t = Instant::now();
        let g = yes(lim.admit("abc", ip(1), t));
        g.add_bytes_at(999, t);
        assert!(lim.admit("abc", ip(1), t).is_yes());
        g.add_bytes_at(1, t);
        assert!(!lim.admit("abc", ip(1), t).is_yes());
        assert!(lim.admit("abc", ip(1), t + Duration::from_secs(61)).is_yes());
    }

    #[test]
    fn refusals_are_counted_by_reason_and_reset() {
        let lim = Limiter::new(Limits { open_conns_per_label: 1, new_conns_per_ip_per_min: 1000, ..Limits::default() });
        let t = Instant::now();
        let _g = yes(lim.admit("abc", ip(1), t));
        assert!(!lim.admit("abc", ip(1), t).is_yes());
        lim.note(Reason::PublicCap);
        let c = lim.take_counts();
        assert_eq!((c.label_open, c.public_cap, c.label_rate), (1, 1, 0));
        assert!(lim.take_counts().is_empty());
        let text = c.to_string();
        assert!(!text.contains("abc") && !text.contains("10.0.0"));
    }

    #[test]
    fn old_windows_are_pruned_but_open_labels_stay() {
        let lim = Limiter::new(Limits::default());
        let t = Instant::now();
        let g = yes(lim.admit("kept", ip(1), t));
        drop(yes(lim.admit("gone", ip(2), t)));
        // The next admit, a window later, prunes.
        assert!(lim.admit("fresh", ip(3), t + Duration::from_secs(120)).is_yes());
        let st = lim.shared.lock();
        assert!(st.labels.contains_key("kept") && !st.labels.contains_key("gone"));
        assert!(!st.ips.contains_key(&ip(2)));
        drop(st);
        drop(g);
    }
}
