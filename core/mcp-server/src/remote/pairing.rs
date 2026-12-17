//! The pairing window and the sign-in requests waiting for an answer in the app.
//!
//! The user opens a window in the app; it lasts [`PAIRING_WINDOW`] or until one request is
//! allowed. Only inside it can a client register or ask to sign in, and at most
//! [`MAX_PENDING_PER_WINDOW`] requests are taken per window. A request waits
//! [`AUTH_REQUEST_LIFETIME`] for Allow or Deny. When the window closes (time out, Cancel, or an
//! Allow), every request still waiting expires and every client never approved is deleted.
//!
//! The browser page that started a sign-in shows a 6-digit code; the app never sees it. To allow,
//! the user types it into the Allow prompt and [`Pairing::decide`] checks it. A stranger who
//! starts a sign-in during the window sees their code on their own screen only, so the user
//! cannot type it; [`MAX_CODE_ATTEMPTS`] wrong codes deny the request.
//!
//! Time comes from the injected [`Clock`]. The window closes lazily: the next call that looks at
//! it (any endpoint, [`Pairing::is_open`], [`Pairing::pending`] or [`Pairing::sweep`]) closes it.
//!
//! Lock order: this module's lock, then the store's. Callers never hold the store's lock while
//! calling in here.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Instant;

use memory::mcp_oauth::{hash_oauth_secret, NewOauthCode};
use memory::Store;
use subtle::ConstantTimeEq;

use super::tokens::{match_code, random_id, random_secret};
use super::{
    Clock, SystemClock, AUTH_CODE_LIFETIME, AUTH_REQUEST_LIFETIME, GRANTED_SCOPE, MAX_CODE_ATTEMPTS,
    MAX_PENDING_PER_WINDOW, MAX_REGISTRATIONS_PER_WINDOW, PAIRING_WINDOW,
};

/// A sign-in request, as the app's prompt shows it. It never carries the match code: the code
/// shows only on the browser page that started the sign-in, and the user types it into the app.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingAuth {
    /// Random and unguessable: the browser page polls with it.
    pub id: u64,
    pub client_name: String,
    pub redirect_host: String,
    /// False when the redirect host is not in [`super::KNOWN_REDIRECT_HOSTS`]: the prompt warns.
    pub known_host: bool,
    /// The scopes the client asked for (only `read` is ever granted in phase 1).
    pub scopes: Vec<String>,
    pub expires_at: Instant,
    /// True when more than one request is waiting in this window: the prompt asks the user to
    /// type the code from their own browser, since someone else may have started one of them.
    pub others_pending: bool,
}

/// The user's answer in the Allow prompt.
#[derive(Clone, PartialEq)]
pub enum Answer {
    /// Allow, with the code the user typed from the browser page. Spaces are ignored.
    Allow { code: String },
    /// Deny needs no code.
    Deny,
}

impl std::fmt::Debug for Answer {
    // The typed code is not printed.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Allow { .. } => write!(f, "Allow"),
            Self::Deny => write!(f, "Deny"),
        }
    }
}

/// What `/authorize` gets back: the request, and the code its browser page shows.
pub(crate) struct Begun {
    pub auth: PendingAuth,
    /// 6 digits, shown only on the browser page that started the sign-in.
    pub match_code: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PairingError {
    /// No request has this id (never made, or long gone).
    UnknownRequest,
    /// The request was already answered.
    NotWaiting,
    /// The request expired (its time ran out, or the window closed) before an answer.
    Expired,
    /// Allow with a code that is not this request's. Nothing was allowed; the attempt is counted.
    WrongCode { attempts_left: u32 },
    /// The last allowed wrong code: the request is now denied, as if the user clicked Deny.
    TooManyTries,
    /// The client was deleted or revoked.
    ClientGone,
    /// The database failed; the detail is logged, never shown.
    Store,
}

impl std::fmt::Display for PairingError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::UnknownRequest => write!(f, "no such sign-in request"),
            Self::NotWaiting => write!(f, "the sign-in request was already answered"),
            Self::Expired => write!(f, "the sign-in request has expired"),
            Self::WrongCode { .. } => write!(f, "that code doesn't match this sign-in request"),
            Self::TooManyTries => write!(f, "too many wrong codes, so the sign-in request was denied"),
            Self::ClientGone => write!(f, "the app asking to sign in is no longer registered"),
            Self::Store => write!(f, "Whimbrel couldn't save this answer. Try again."),
        }
    }
}

impl std::error::Error for PairingError {}

/// Why the window refused something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum WindowRefusal {
    Closed,
    Full,
}

/// Where a request stands, as the status poll reports it. It never carries the code.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Status {
    Waiting,
    Allowed,
    Denied,
    Expired,
}

/// Where a request stands inside. The plaintext code is held only until
/// `/authorize/complete` hands it over, once.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Waiting,
    Allowed { code: Option<String> },
    Denied { delivered: bool },
    Expired,
}

/// Why `/authorize/complete` refused.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum CompleteRefusal {
    /// No such request, a missing or wrong cookie, or an answer already delivered.
    NotYours,
    /// Still waiting, or expired.
    NotReady,
}

/// What `/authorize` has checked and hands over to become a request.
pub(crate) struct NewRequest {
    pub client_id: i64,
    pub client_name: String,
    pub redirect_uri: String,
    pub redirect_host: String,
    pub known_host: bool,
    pub scopes: Vec<String>,
    pub state: Option<String>,
    pub code_challenge: String,
    /// SHA-256 of the cookie `/authorize` set in the browser that started the flow.
    pub cookie_hash: String,
}

struct Entry {
    auth: PendingAuth,
    client_id: i64,
    redirect_uri: String,
    state: Option<String>,
    code_challenge: String,
    cookie_hash: String,
    /// 6 digits, as the browser page shows them. Never leaves this module except to that page.
    match_code: String,
    /// Wrong codes typed for this request so far.
    wrong_codes: u32,
    outcome: Outcome,
}

/// Whether `typed` (spaces ignored) is `expected`, compared in constant time.
fn code_matches(typed: &str, expected: &str) -> bool {
    let typed: Vec<u8> = typed.bytes().filter(|b| *b != b' ').collect();
    // `ct_eq` on slices of different lengths is false; the length of a 6-digit code is no secret.
    bool::from(typed.as_slice().ct_eq(expected.as_bytes()))
}

#[cfg(test)]
pub(crate) fn code_matches_for_test(typed: &str, expected: &str) -> bool {
    code_matches(typed, expected)
}

#[derive(Default)]
struct Inner {
    open_until: Option<Instant>,
    requests_this_window: usize,
    registrations_this_window: usize,
    entries: HashMap<u64, Entry>,
}

pub struct Pairing {
    store: Arc<Mutex<Store>>,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
}

fn store_failure(what: &str, e: &dyn std::fmt::Display) -> PairingError {
    eprintln!("[mcp-server] pairing: {what} failed: {e}");
    PairingError::Store
}

pub(crate) fn lock_store(store: &Mutex<Store>) -> MutexGuard<'_, Store> {
    store.lock().unwrap_or_else(|e| e.into_inner())
}

/// `uri` with `pairs` appended to its query.
pub(crate) fn with_query(uri: &str, pairs: &[(&str, Option<&str>)]) -> String {
    match url::Url::parse(uri) {
        Ok(mut u) => {
            {
                let mut q = u.query_pairs_mut();
                for (k, v) in pairs {
                    if let Some(v) = v {
                        q.append_pair(k, v);
                    }
                }
            }
            u.to_string()
        }
        Err(_) => uri.to_string(),
    }
}

impl Pairing {
    pub fn new(store: Arc<Mutex<Store>>, clock: Arc<dyn Clock>) -> Self {
        Self { store, clock, inner: Mutex::new(Inner::default()) }
    }

    pub fn with_system_clock(store: Arc<Mutex<Store>>) -> Self {
        Self::new(store, Arc::new(SystemClock))
    }

    pub(crate) fn clock(&self) -> &dyn Clock {
        self.clock.as_ref()
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Opens (or restarts) the window for [`PAIRING_WINDOW`] from `now`.
    pub fn open(&self, now: Instant) {
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        // A window already open closes first, so its requests and clients never carry over.
        if i.open_until.is_some() {
            self.close_locked(&mut i);
        }
        i.open_until = Some(now + PAIRING_WINDOW);
        i.requests_this_window = 0;
        i.registrations_this_window = 0;
    }

    /// Closes the window now (the Cancel button).
    pub fn cancel(&self) {
        let mut i = self.lock();
        self.close_locked(&mut i);
    }

    /// When the open window closes, or `None` when no window is open (a timed-out one closes
    /// first).
    pub fn open_until(&self) -> Option<Instant> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        i.open_until
    }

    pub fn is_open(&self, now: Instant) -> bool {
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        i.open_until.is_some()
    }

    /// Closes a window whose time is up and expires old requests. Every other call does this
    /// too; the app can call it on a timer so unapproved clients go promptly.
    pub fn sweep(&self) {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
    }

    /// The requests waiting for Allow or Deny, oldest first.
    pub fn pending(&self) -> Vec<PendingAuth> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        let mut v: Vec<PendingAuth> = i
            .entries
            .values()
            .filter(|e| e.outcome == Outcome::Waiting)
            .map(|e| e.auth.clone())
            .collect();
        let others = v.len() > 1;
        for a in &mut v {
            a.others_pending = others;
        }
        v.sort_by_key(|a| a.expires_at);
        v
    }

    /// The user's answer. Allow must carry the code the browser page shows; it is checked here, in
    /// constant time. A wrong code allows nothing and is counted; the [`MAX_CODE_ATTEMPTS`]th
    /// denies the request, as Deny would. A right code approves the client with scope `read` only
    /// (phase 1: `scopes` is ignored beyond that), issues the auth code, and closes the window.
    /// Deny needs no code and answers this request.
    pub fn decide(&self, id: u64, answer: Answer, scopes: Vec<String>) -> Result<(), PairingError> {
        // Phase 1 grants `read` and nothing else, whatever the app passes.
        let _ = scopes;
        let granted = vec![GRANTED_SCOPE.to_string()];
        let now = self.clock.now();
        let now_ms = self.clock.unix_ms();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        let entry = i.entries.get_mut(&id).ok_or(PairingError::UnknownRequest)?;
        match entry.outcome {
            Outcome::Waiting => {}
            Outcome::Expired => return Err(PairingError::Expired),
            Outcome::Allowed { .. } | Outcome::Denied { .. } => return Err(PairingError::NotWaiting),
        }
        let typed = match answer {
            Answer::Deny => {
                entry.outcome = Outcome::Denied { delivered: false };
                return Ok(());
            }
            Answer::Allow { code } => code,
        };
        if !code_matches(&typed, &entry.match_code) {
            entry.wrong_codes += 1;
            if entry.wrong_codes >= MAX_CODE_ATTEMPTS {
                // As Deny: the browser that started it gets access_denied.
                entry.outcome = Outcome::Denied { delivered: false };
                return Err(PairingError::TooManyTries);
            }
            return Err(PairingError::WrongCode { attempts_left: MAX_CODE_ATTEMPTS - entry.wrong_codes });
        }
        let code = random_secret();
        {
            let store = lock_store(&self.store);
            let live = store
                .list_remote_clients(false)
                .map_err(|e| store_failure("list clients", &e))?
                .into_iter()
                .any(|c| c.id == entry.client_id && c.revoked_at_unix_ms.is_none());
            if !live {
                entry.outcome = Outcome::Expired;
                return Err(PairingError::ClientGone);
            }
            // The approval and the code are one transaction: both are stored or neither.
            store
                .approve_remote_client_with_code(
                    entry.client_id,
                    &granted,
                    now_ms,
                    &NewOauthCode {
                        code_hash: hash_oauth_secret(&code),
                        client_id: entry.client_id,
                        code_challenge: entry.code_challenge.clone(),
                        redirect_uri: entry.redirect_uri.clone(),
                        scopes: granted.clone(),
                        expires_at_unix_ms: now_ms + AUTH_CODE_LIFETIME.as_millis() as i64,
                    },
                )
                .map_err(|e| store_failure("approve client", &e))?;
        }
        entry.outcome = Outcome::Allowed { code: Some(code) };
        // One approval per window.
        self.close_locked(&mut i);
        Ok(())
    }

    /// Runs `f` (a registration) only while the window is open, and counts it.
    pub(crate) fn register<R>(&self, f: impl FnOnce() -> R) -> Result<R, WindowRefusal> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        if i.open_until.is_none() {
            return Err(WindowRefusal::Closed);
        }
        if i.registrations_this_window >= MAX_REGISTRATIONS_PER_WINDOW {
            return Err(WindowRefusal::Full);
        }
        i.registrations_this_window += 1;
        Ok(f())
    }

    /// Adds a request to the prompt queue, only while the window is open and not full.
    pub(crate) fn begin(&self, r: NewRequest) -> Result<Begun, WindowRefusal> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        if i.open_until.is_none() {
            return Err(WindowRefusal::Closed);
        }
        if i.requests_this_window >= MAX_PENDING_PER_WINDOW {
            return Err(WindowRefusal::Full);
        }
        let id = loop {
            let id = random_id();
            if !i.entries.contains_key(&id) {
                break id;
            }
        };
        let auth = PendingAuth {
            id,
            client_name: r.client_name,
            redirect_host: r.redirect_host,
            known_host: r.known_host,
            scopes: r.scopes,
            expires_at: now + AUTH_REQUEST_LIFETIME,
            others_pending: false,
        };
        let code = match_code();
        i.requests_this_window += 1;
        i.entries.insert(
            id,
            Entry {
                auth: auth.clone(),
                client_id: r.client_id,
                redirect_uri: r.redirect_uri,
                state: r.state,
                code_challenge: r.code_challenge,
                cookie_hash: r.cookie_hash,
                match_code: code.clone(),
                wrong_codes: 0,
                outcome: Outcome::Waiting,
            },
        );
        Ok(Begun { auth, match_code: code })
    }

    /// The code request `id`'s browser page shows (tests only: it stands in for the user reading
    /// the page). Empty for an unknown id.
    #[cfg(test)]
    pub(crate) fn code_of(&self, id: u64) -> String {
        self.lock().entries.get(&id).map(|e| e.match_code.clone()).unwrap_or_default()
    }

    /// Allow with request `id`'s right code (tests only).
    #[cfg(test)]
    pub(crate) fn right_code(&self, id: u64) -> Answer {
        Answer::Allow { code: self.code_of(id) }
    }

    /// Where request `id` stands; `None` for an id never issued or long gone.
    pub(crate) fn status(&self, id: u64) -> Option<Status> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        i.entries.get(&id).map(|e| match e.outcome {
            Outcome::Waiting => Status::Waiting,
            Outcome::Allowed { .. } => Status::Allowed,
            Outcome::Denied { .. } => Status::Denied,
            Outcome::Expired => Status::Expired,
        })
    }

    /// The redirect for request `id`, handed over once, and only to the browser holding the
    /// cookie `/authorize` set: `code` and `state` on Allow, `error=access_denied` on Deny.
    pub(crate) fn complete(&self, id: u64, cookie: Option<&str>) -> Result<String, CompleteRefusal> {
        let now = self.clock.now();
        let mut i = self.lock();
        self.sweep_locked(&mut i, now);
        let e = i.entries.get_mut(&id).ok_or(CompleteRefusal::NotYours)?;
        let Some(cookie) = cookie else { return Err(CompleteRefusal::NotYours) };
        if hash_oauth_secret(cookie) != e.cookie_hash {
            return Err(CompleteRefusal::NotYours);
        }
        match &mut e.outcome {
            Outcome::Allowed { code } => {
                let code = code.take().ok_or(CompleteRefusal::NotYours)?;
                Ok(with_query(&e.redirect_uri, &[("code", Some(&code)), ("state", e.state.as_deref())]))
            }
            Outcome::Denied { delivered } => {
                if *delivered {
                    return Err(CompleteRefusal::NotYours);
                }
                *delivered = true;
                Ok(with_query(&e.redirect_uri, &[("error", Some("access_denied")), ("state", e.state.as_deref())]))
            }
            Outcome::Waiting | Outcome::Expired => Err(CompleteRefusal::NotReady),
        }
    }

    fn sweep_locked(&self, i: &mut Inner, now: Instant) {
        if i.open_until.is_some_and(|until| now >= until) {
            self.close_locked(i);
        }
        for e in i.entries.values_mut() {
            if e.outcome == Outcome::Waiting && now >= e.auth.expires_at {
                e.outcome = Outcome::Expired;
            }
        }
        // Answered or expired requests stay a while so the page can still read the answer.
        i.entries.retain(|_, e| now < e.auth.expires_at + AUTH_REQUEST_LIFETIME);
    }

    fn close_locked(&self, i: &mut Inner) {
        i.open_until = None;
        for e in i.entries.values_mut() {
            if e.outcome == Outcome::Waiting {
                e.outcome = Outcome::Expired;
            }
        }
        if let Err(e) = lock_store(&self.store).delete_unapproved_remote_clients() {
            eprintln!("[mcp-server] could not delete unapproved cloud apps: {e}");
        }
    }
}
