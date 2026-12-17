//! Live tunnels by label. One tunnel per label: a new one replaces the old.

use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::mux::{MuxHandle, MuxStream};

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// A computer's live tunnel. Clones refer to the same tunnel.
#[derive(Clone)]
pub struct TunnelHandle {
    id: u64,
    mux: MuxHandle,
}

impl TunnelHandle {
    pub fn new(mux: MuxHandle) -> TunnelHandle {
        TunnelHandle { id: NEXT_ID.fetch_add(1, Ordering::Relaxed), mux }
    }

    /// Unique for the life of the process; tells a replaced tunnel from its successor.
    pub fn id(&self) -> u64 {
        self.id
    }

    /// Opens a stream to the computer for one public connection.
    pub async fn open_stream(&self) -> io::Result<MuxStream> {
        self.mux.open().await
    }

    /// Closes the tunnel and its control connection.
    pub fn close(&self) {
        self.mux.close()
    }

    pub async fn closed(&self) {
        self.mux.closed().await
    }

    pub fn is_closed(&self) -> bool {
        self.mux.is_closed()
    }
}

/// How long a label's generation is remembered after its last tunnel ends. Tickets live at most
/// 65 minutes, so after 2 hours no ticket older than the record can still be valid.
pub const GEN_KEEP: Duration = Duration::from_secs(2 * 60 * 60);

/// `register` refused: a newer generation holds the label.
#[derive(Debug, PartialEq, Eq)]
pub struct Stale;

/// The highest generation seen for a label, and when its last tunnel ended (None while live).
struct GenRecord {
    gen: u64,
    ended: Option<Instant>,
}

#[derive(Default)]
pub struct Registry {
    tunnels: Mutex<HashMap<String, TunnelHandle>>,
    gens: Mutex<HashMap<String, GenRecord>>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    /// Makes `conn`, admitted with generation `gen`, the tunnel for `label`. The generation is
    /// checked again here, under both locks, because a newer ticket may have been admitted and
    /// registered since `admit_gen`: then `Err(Stale)` and nothing changes. On success, returns the
    /// tunnel it replaced, which the caller closes.
    pub fn register(&self, label: &str, gen: u64, conn: TunnelHandle) -> Result<Option<TunnelHandle>, Stale> {
        // Same lock order as `admit_gen_at` and `remove_if`: tunnels, then gens.
        let mut tunnels = self.lock();
        let mut gens = self.lock_gens();
        let r = gens.entry(label.to_string()).or_insert(GenRecord { gen, ended: None });
        if gen < r.gen {
            return Err(Stale);
        }
        r.gen = gen;
        r.ended = None;
        Ok(tunnels.insert(label.to_string(), conn))
    }

    /// Records `gen` for `label` and returns true, or returns false when a higher generation has
    /// been seen (a stale ticket: the label changed hands or its device was revoked since).
    pub fn admit_gen(&self, label: &str, gen: u64) -> bool {
        self.admit_gen_at(label, gen, Instant::now())
    }

    fn admit_gen_at(&self, label: &str, gen: u64, now: Instant) -> bool {
        let live = self.lock().contains_key(label); // taken before the gens lock: remove_if locks in that order
        let mut gens = self.lock_gens();
        gens.retain(|_, r| r.ended.is_none_or(|e| now.saturating_duration_since(e) < GEN_KEEP));
        let r = gens.entry(label.to_string()).or_insert(GenRecord { gen, ended: None });
        if gen < r.gen {
            return false;
        }
        r.gen = gen;
        // With no live tunnel it counts as ended until one registers, so a ticket that never gets
        // one is still dropped.
        r.ended = if live { None } else { Some(now) };
        true
    }

    /// Number of labels whose generation is remembered.
    pub fn gen_records(&self) -> usize {
        self.lock_gens().len()
    }

    pub fn get(&self, label: &str) -> Option<TunnelHandle> {
        self.lock().get(label).cloned()
    }

    /// Removes the tunnel for `label` only if it is still the one with `id`, so a replaced tunnel
    /// that is shutting down cannot remove its successor. Returns whether it removed one.
    pub fn remove_if(&self, label: &str, id: u64) -> bool {
        let mut map = self.lock();
        if map.get(label).is_some_and(|t| t.id == id) {
            map.remove(label);
            if let Some(r) = self.lock_gens().get_mut(label) {
                r.ended = Some(Instant::now());
            }
            true
        } else {
            false
        }
    }

    pub fn len(&self) -> usize {
        self.lock().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock_gens(&self) -> std::sync::MutexGuard<'_, HashMap<String, GenRecord>> {
        self.gens.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, TunnelHandle>> {
        // A panic while holding the lock cannot leave the map half-updated, so keep serving.
        self.tunnels.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tunnel() -> TunnelHandle {
        let (io, _peer) = tokio::io::duplex(1024);
        let (mux, _inbound) = crate::mux::spawn(io, yamux::Mode::Server);
        TunnelHandle::new(mux)
    }

    #[tokio::test]
    async fn register_get_and_replace() {
        let r = Registry::new();
        assert!(r.get("abcdefghij23").is_none());
        let a = tunnel();
        assert!(r.register("abcdefghij23", 0, a.clone()).unwrap().is_none());
        assert_eq!(r.get("abcdefghij23").unwrap().id(), a.id());
        let b = tunnel();
        let replaced = r.register("abcdefghij23", 0, b.clone()).unwrap().unwrap();
        assert_eq!(replaced.id(), a.id());
        assert_eq!(r.get("abcdefghij23").unwrap().id(), b.id());
        assert_eq!(r.len(), 1);
    }

    #[tokio::test]
    async fn a_replaced_tunnel_cannot_remove_its_successor() {
        let r = Registry::new();
        let a = tunnel();
        let b = tunnel();
        r.register("abcdefghij23", 0, a.clone()).unwrap();
        r.register("abcdefghij23", 0, b.clone()).unwrap();
        assert!(!r.remove_if("abcdefghij23", a.id()));
        assert_eq!(r.get("abcdefghij23").unwrap().id(), b.id());
        assert!(r.remove_if("abcdefghij23", b.id()));
        assert!(r.get("abcdefghij23").is_none());
        assert!(r.is_empty());
    }

    #[test]
    fn a_lower_generation_is_refused_and_the_highest_is_kept() {
        let r = Registry::new();
        assert!(r.admit_gen("abcdefghij23", 3));
        assert!(r.admit_gen("abcdefghij23", 3));
        assert!(!r.admit_gen("abcdefghij23", 2));
        assert!(r.admit_gen("abcdefghij23", 5));
        assert!(!r.admit_gen("abcdefghij23", 3));
        assert!(r.admit_gen("zzzzzzzzzzzz", 0));
    }

    #[test]
    fn a_generation_is_dropped_two_hours_after_the_last_tunnel_ends() {
        let r = Registry::new();
        let t0 = Instant::now();
        assert!(r.admit_gen_at("abcdefghij23", 4, t0));
        assert!(!r.admit_gen_at("abcdefghij23", 1, t0 + GEN_KEEP - Duration::from_secs(1)));
        // The refused call did not extend the record; an admitted one at the same moment would.
        assert!(r.admit_gen_at("zzzzzzzzzzzz", 0, t0 + GEN_KEEP + Duration::from_secs(1)));
        assert_eq!(r.gen_records(), 1, "the idle label was dropped");
        assert!(r.admit_gen_at("abcdefghij23", 1, t0 + GEN_KEEP + Duration::from_secs(2)));
    }

    #[tokio::test]
    async fn a_live_tunnel_keeps_its_generation() {
        let r = Registry::new();
        let t0 = Instant::now();
        assert!(r.admit_gen_at("abcdefghij23", 4, t0));
        let a = tunnel();
        r.register("abcdefghij23", 4, a.clone()).unwrap();
        assert!(r.admit_gen_at("zzzzzzzzzzzz", 0, t0 + GEN_KEEP * 3));
        assert_eq!(r.gen_records(), 2);
        assert!(!r.admit_gen_at("abcdefghij23", 1, t0 + GEN_KEEP * 3));
        // A renewal while live does not start the clock either.
        assert!(r.admit_gen_at("abcdefghij23", 4, t0 + GEN_KEEP * 3));
        assert!(!r.admit_gen_at("abcdefghij23", 1, t0 + GEN_KEEP * 6));
        assert!(r.remove_if("abcdefghij23", a.id()));
    }

    #[tokio::test]
    async fn a_stale_hello_admitted_first_cannot_register_over_a_newer_one() {
        // Both hellos pass the generation check before either registers, as when the stale
        // one's OK reply is still being written.
        let r = Registry::new();
        assert!(r.admit_gen("abcdefghij23", 3));
        assert!(r.admit_gen("abcdefghij23", 4));
        let new = tunnel();
        assert!(r.register("abcdefghij23", 4, new.clone()).unwrap().is_none());
        let stale = tunnel();
        assert!(r.register("abcdefghij23", 3, stale).is_err());
        assert_eq!(r.get("abcdefghij23").unwrap().id(), new.id());
        // The same generation still replaces, as a reconnect does.
        let again = tunnel();
        assert_eq!(r.register("abcdefghij23", 4, again.clone()).unwrap().unwrap().id(), new.id());
        assert_eq!(r.get("abcdefghij23").unwrap().id(), again.id());
    }
}
