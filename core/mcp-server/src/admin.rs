//! The admin channel: a loopback socket only the app that started this process can use.
//!
//! The app (not this process) talks to the Worker and runs ACME. It hands the certificate, the
//! key and the relay ticket over here, opens and answers the pairing window ("Add a cloud app"
//! and the Allow prompt), and reads the recent cloud calls for the settings card.
//!
//! It is on only with `--admin-secret-on-stdin`: the app writes 32 random bytes to stdin after
//! the database key, and every request must carry them as `Authorization: Admin <64 hex>`
//! (compared in constant time). It listens on its own ephemeral port on `127.0.0.1`, separate
//! from the local MCP listener, and the binary prints that port as one stdout line,
//! `WHIMBREL_ADMIN_PORT=<n>`.
//!
//! In order, before any handler runs:
//! 1. **Host.** Exactly one `Host` header (two get 400), and it must be `127.0.0.1:<port>` or
//!    `localhost:<port>` (421 otherwise), so a page on a rebound DNS name cannot reach it.
//! 2. **Origin.** Any `Origin` gets 403: the app never sends one, a browser always does.
//! 3. **Secret.** A missing or wrong secret gets 401.
//!
//! Endpoints (JSON, snake_case):
//! - `PUT /admin/relay` with a `RelayConfig` starts the tunnel, or updates it. A new label stops
//!   the old tunnel and starts one with a router built for the new name, since the router's Host
//!   check is fixed to its name. `DELETE /admin/relay` stops it. `GET /admin/relay` gives
//!   `{ status, address, expires_at_unix_ms }`.
//! - `POST /admin/pairing/open`, `POST /admin/pairing/cancel`, `GET /admin/pairing` give
//!   `{ open_until_unix, pending }`. A pending request never carries the match code: only the
//!   browser that started the sign-in shows it. `POST /admin/pairing/decide` takes
//!   `{ id, allow, code, scopes }`; `code` is the code the user typed, needed to allow, not to
//!   deny. Every answer carries `result`: `allowed` or `denied` (200, with the pairing state);
//!   `wrong_code` with `attempts_left` (403); `too_many_tries` (403, the request is now denied);
//!   `expired` or `answered` (409); `unknown` (404); `client_gone` (410); `failed` (500).
//!   Ids are strings, since a u64 does not fit in a JavaScript number.
//! - `GET /admin/remote-calls?limit=N` (default 50, at most 200), newest first, never arguments.
//!
//! The secret, the private key and the ticket are never logged or echoed in an error.
//!
//! Revoking a client in the app makes every new request from it get 401 at once. An SSE stream
//! it already has open carries on until it closes; phase 1 accepts that.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::{Query, Request, State};
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{get, post};
use http::{header, HeaderMap, HeaderValue, StatusCode};
use mcp_relay_client::{RelayConfig, RelayHandle, RelayStatus, LABEL_DOMAIN};
use memory::Store;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::remote::{build_remote_router, Answer, Clock, Pairing, PairingError, RemoteCallLog, RECENT_CALLS};

/// How often the pairing window is swept, so a timed-out window closes and its unapproved
/// clients go without waiting for the next request.
pub const SWEEP_EVERY: Duration = Duration::from_secs(1);
/// Recent calls returned when no `limit` is given.
pub const DEFAULT_REMOTE_CALLS: usize = 50;
/// The most recent calls one request returns (the whole ring).
pub const MAX_REMOTE_CALLS: usize = RECENT_CALLS;

/// Starts a tunnel. Production uses `mcp_relay_client::start`; the tests bring their own roots.
pub(crate) type RelayStarter = Box<dyn Fn(RelayConfig, axum::Router) -> RelayHandle + Send + Sync>;

/// What the remote router serves: the same store, filter store and model as the local server.
pub struct RemoteParts {
    pub store: Arc<Mutex<Store>>,
    pub filter_store: Arc<Mutex<Store>>,
    pub llm_client: Arc<dyn llm::LlmClient + Send + Sync>,
}

/// The tunnel that is running, and what it was started for.
struct Running {
    /// Lower case, as it is served.
    label: String,
    /// The name the router was built for.
    host: String,
    handle: RelayHandle,
    expires_at_unix_ms: i64,
}

/// The admin channel's state, shared by its handlers.
pub struct Admin {
    secret: Zeroizing<[u8; 32]>,
    parts: RemoteParts,
    pairing: Arc<Pairing>,
    call_log: RemoteCallLog,
    start: RelayStarter,
    relay: Mutex<Option<Running>>,
}

impl Admin {
    /// `pairing` and `call_log` are the ones the remote router uses: one of each per process.
    pub fn new(secret: Zeroizing<[u8; 32]>, parts: RemoteParts, pairing: Arc<Pairing>, call_log: RemoteCallLog) -> Self {
        Admin {
            secret,
            parts,
            pairing,
            call_log,
            start: Box::new(mcp_relay_client::start),
            relay: Mutex::new(None),
        }
    }

    #[cfg(test)]
    pub(crate) fn with_relay_starter(mut self, start: RelayStarter) -> Self {
        self.start = start;
        self
    }

    /// Stops the tunnel, if one runs. The binary calls this as the process ends.
    pub fn stop_relay(&self) {
        if let Some(running) = self.slot().take() {
            running.handle.stop();
        }
    }

    #[cfg(test)]
    pub(crate) fn served_host(&self) -> Option<String> {
        self.slot().as_ref().map(|r| r.host.clone())
    }

    fn slot(&self) -> MutexGuard<'_, Option<Running>> {
        self.relay.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Whether `headers` carry `Authorization: Admin <the secret as 64 hex digits>`.
    fn authorized(&self, headers: &HeaderMap) -> bool {
        let Some(hex) = headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Admin "))
        else {
            return false;
        };
        let mut got = Zeroizing::new([0u8; 32]);
        if hex.len() != 64 || hex::decode_to_slice(hex, &mut got[..]).is_err() {
            return false;
        }
        bool::from(got[..].ct_eq(&self.secret[..]))
    }

    fn relay_view(&self) -> RelayView {
        match self.slot().as_ref() {
            Some(r) => RelayView {
                status: StatusJson::from(&r.handle.status()),
                address: Some(format!("https://{}/mcp", r.host)),
                expires_at_unix_ms: Some(r.expires_at_unix_ms),
            },
            None => RelayView { status: StatusJson::Off, address: None, expires_at_unix_ms: None },
        }
    }

    fn pairing_view(&self) -> PairingView {
        let clock = self.pairing.clock();
        PairingView {
            open_until_unix: self.pairing.open_until().map(|at| unix_secs(clock, at)),
            pending: self
                .pairing
                .pending()
                .into_iter()
                .map(|p| PendingView {
                    id: p.id.to_string(),
                    client_name: p.client_name,
                    redirect_host: p.redirect_host,
                    known_host: p.known_host,
                    others_pending: p.others_pending,
                    expires_at_unix: unix_secs(clock, p.expires_at),
                })
                .collect(),
        }
    }
}

/// `at` as Unix seconds, through `clock`.
fn unix_secs(clock: &dyn Clock, at: Instant) -> i64 {
    let now = clock.now();
    let now_ms = clock.unix_ms();
    let at_ms = if at >= now {
        now_ms.saturating_add((at - now).as_millis() as i64)
    } else {
        now_ms.saturating_sub((now - at).as_millis() as i64)
    };
    at_ms.div_euclid(1000)
}

/// Calls `pairing.sweep()` every `every` until the runtime ends.
pub fn spawn_sweeper(pairing: Arc<Pairing>, every: Duration) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(every);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            pairing.sweep();
        }
    })
}

/// The admin router for a listener on `127.0.0.1:<port>`. Nothing here binds a socket.
pub fn admin_router(admin: Arc<Admin>, port: u16) -> axum::Router {
    let door = Arc::new(Door { admin: Arc::clone(&admin), hosts: [format!("127.0.0.1:{port}"), format!("localhost:{port}")] });
    axum::Router::new()
        .route("/admin/relay", get(get_relay).put(put_relay).delete(delete_relay))
        .route("/admin/pairing", get(get_pairing))
        .route("/admin/pairing/open", post(open_pairing))
        .route("/admin/pairing/cancel", post(cancel_pairing))
        .route("/admin/pairing/decide", post(decide))
        .route("/admin/remote-calls", get(remote_calls))
        .fallback(not_found)
        .with_state(admin)
        .layer(middleware::from_fn_with_state(door, guard))
}

// ---- the door: Host, Origin, secret ----

struct Door {
    admin: Arc<Admin>,
    /// `127.0.0.1:<port>` and `localhost:<port>`.
    hosts: [String; 2],
}

impl Door {
    fn names_us(&self, value: &str) -> bool {
        self.hosts.iter().any(|h| h.eq_ignore_ascii_case(value))
    }
}

async fn guard(State(door): State<Arc<Door>>, req: Request, next: Next) -> Response {
    let mut hosts = req.headers().get_all(header::HOST).iter();
    let host = hosts.next();
    if hosts.next().is_some() {
        return refusal(StatusCode::BAD_REQUEST, "more than one Host header");
    }
    let host_ok = host.and_then(|h| h.to_str().ok()).is_some_and(|h| door.names_us(h));
    let authority_ok = req.uri().authority().is_none_or(|a| door.names_us(a.as_str()));
    if !host_ok || !authority_ok {
        return refusal(StatusCode::MISDIRECTED_REQUEST, "this address is not served here");
    }
    if req.headers().contains_key(header::ORIGIN) {
        return refusal(StatusCode::FORBIDDEN, "requests from a web page are not accepted");
    }
    if !door.admin.authorized(req.headers()) {
        return refusal(StatusCode::UNAUTHORIZED, "the admin secret is required");
    }
    next.run(req).await
}

/// `{ "error": message }` with `status`. `message` is fixed text, never request content.
fn refusal(status: StatusCode, message: &str) -> Response {
    json_response(status, &serde_json::json!({ "error": message }))
}

fn json_response(status: StatusCode, value: &impl Serialize) -> Response {
    let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{}".to_vec());
    let mut response = Response::new(Body::from(body));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn ok(value: &impl Serialize) -> Response {
    json_response(StatusCode::OK, value)
}

async fn not_found() -> Response {
    refusal(StatusCode::NOT_FOUND, "not found")
}

// ---- the relay ----

/// [`RelayStatus`] as JSON: `{ "state": "offline", "reason": "..." }`.
#[derive(Debug, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum StatusJson {
    Off,
    Connecting,
    Connected,
    Offline { reason: String },
    TicketExpired,
    CertificateProblem { reason: String },
}

impl From<&RelayStatus> for StatusJson {
    fn from(s: &RelayStatus) -> Self {
        match s {
            RelayStatus::Off => StatusJson::Off,
            RelayStatus::Connecting => StatusJson::Connecting,
            RelayStatus::Connected => StatusJson::Connected,
            RelayStatus::Offline { reason } => StatusJson::Offline { reason: reason.clone() },
            RelayStatus::TicketExpired => StatusJson::TicketExpired,
            RelayStatus::CertificateProblem { reason } => StatusJson::CertificateProblem { reason: reason.clone() },
        }
    }
}

#[derive(Serialize)]
struct RelayView {
    status: StatusJson,
    /// `https://<label>.mcp.whimbrelapp.com/mcp`, the address a cloud app is given.
    address: Option<String>,
    /// When the ticket expires.
    expires_at_unix_ms: Option<i64>,
}

/// The PUT body: [`RelayConfig`] as JSON. No `Debug`: it holds the private key and the ticket.
#[derive(Deserialize)]
struct RelayConfigBody {
    control_addr: String,
    label: String,
    cert_chain_pem: String,
    key_pem: Zeroizing<String>,
    ticket: String,
    ticket_exp_unix: u64,
}

async fn get_relay(State(admin): State<Arc<Admin>>) -> Response {
    ok(&admin.relay_view())
}

async fn put_relay(State(admin): State<Arc<Admin>>, body: Bytes) -> Response {
    // A fixed message: serde's own error text can quote the body, and the body holds the key.
    let Ok(body) = serde_json::from_slice::<RelayConfigBody>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, "the body is not a relay configuration");
    };
    // Taken as it is: a label that is not already lowercase is refused, not changed, so the label
    // served is always the one the ticket and the certificate name.
    let label = body.label.clone();
    if !relay_proto::is_valid_label(&label) {
        return refusal(StatusCode::BAD_REQUEST, "the label is not a valid name");
    }
    let expires_at_unix_ms = i64::try_from(body.ticket_exp_unix).unwrap_or(i64::MAX / 1000).saturating_mul(1000);
    let cfg = RelayConfig {
        control_addr: body.control_addr,
        label: label.clone(),
        cert_chain_pem: body.cert_chain_pem,
        key_pem: body.key_pem,
        ticket: body.ticket,
        ticket_exp_unix: body.ticket_exp_unix,
    };
    {
        let mut slot = admin.slot();
        match slot.as_mut() {
            Some(running) if running.label == label => {
                running.handle.update(cfg);
                running.expires_at_unix_ms = expires_at_unix_ms;
            }
            _ => {
                if let Some(old) = slot.take() {
                    old.handle.stop();
                }
                let host = format!("{label}.{LABEL_DOMAIN}");
                let parts = &admin.parts;
                let router = build_remote_router(
                    Arc::clone(&parts.store),
                    Arc::clone(&parts.filter_store),
                    Arc::clone(&parts.llm_client),
                    Arc::clone(&admin.pairing),
                    host.clone(),
                    admin.call_log.clone(),
                );
                let handle = (admin.start)(cfg, router);
                *slot = Some(Running { label, host, handle, expires_at_unix_ms });
            }
        }
    }
    ok(&admin.relay_view())
}

async fn delete_relay(State(admin): State<Arc<Admin>>) -> Response {
    admin.stop_relay();
    ok(&admin.relay_view())
}

// ---- pairing ----

#[derive(Serialize)]
struct PairingView {
    /// When the open window closes (Unix seconds), or `null` when none is open.
    open_until_unix: Option<i64>,
    pending: Vec<PendingView>,
}

/// What the Allow prompt shows, and no more. There is no match code: the user types it from the
/// browser, so the app cannot show it by mistake.
#[derive(Serialize)]
struct PendingView {
    /// A string: a u64 does not fit in a JavaScript number.
    id: String,
    client_name: String,
    redirect_host: String,
    known_host: bool,
    others_pending: bool,
    expires_at_unix: i64,
}

/// No `Debug`: it holds the typed code.
#[derive(Deserialize)]
struct DecideBody {
    id: String,
    allow: bool,
    /// The code the user typed. Needed to allow; ignored on deny.
    #[serde(default)]
    code: Option<Zeroizing<String>>,
    #[serde(default)]
    scopes: Vec<String>,
}

/// A successful answer: what it was, and the pairing state after it.
#[derive(Serialize)]
struct DecidedView {
    result: &'static str,
    #[serde(flatten)]
    pairing: PairingView,
}

async fn get_pairing(State(admin): State<Arc<Admin>>) -> Response {
    ok(&admin.pairing_view())
}

async fn open_pairing(State(admin): State<Arc<Admin>>) -> Response {
    admin.pairing.open(admin.pairing.clock().now());
    ok(&admin.pairing_view())
}

async fn cancel_pairing(State(admin): State<Arc<Admin>>) -> Response {
    admin.pairing.cancel();
    ok(&admin.pairing_view())
}

async fn decide(State(admin): State<Arc<Admin>>, body: Bytes) -> Response {
    // A fixed message: serde's own error text can quote the body, and the body holds the code.
    let Ok(body) = serde_json::from_slice::<DecideBody>(&body) else {
        return refusal(StatusCode::BAD_REQUEST, "the body needs id, allow, code and scopes");
    };
    let Ok(id) = body.id.parse::<u64>() else {
        return refusal(StatusCode::BAD_REQUEST, "the id is not a sign-in request id");
    };
    let answer = if body.allow {
        // No code is a wrong code: it is counted like any other.
        Answer::Allow { code: body.code.as_deref().map(|c| c.to_string()).unwrap_or_default() }
    } else {
        Answer::Deny
    };
    // `Pairing::decide` checks the code and grants `read` only, whatever the scopes say.
    match admin.pairing.decide(id, answer, body.scopes) {
        Ok(()) => ok(&DecidedView { result: if body.allow { "allowed" } else { "denied" }, pairing: admin.pairing_view() }),
        Err(e) => {
            let (status, result) = match e {
                PairingError::UnknownRequest => (StatusCode::NOT_FOUND, "unknown"),
                PairingError::NotWaiting => (StatusCode::CONFLICT, "answered"),
                PairingError::Expired => (StatusCode::CONFLICT, "expired"),
                PairingError::WrongCode { .. } => (StatusCode::FORBIDDEN, "wrong_code"),
                PairingError::TooManyTries => (StatusCode::FORBIDDEN, "too_many_tries"),
                PairingError::ClientGone => (StatusCode::GONE, "client_gone"),
                PairingError::Store => (StatusCode::INTERNAL_SERVER_ERROR, "failed"),
            };
            let mut v = serde_json::json!({ "error": e.to_string(), "result": result });
            if let PairingError::WrongCode { attempts_left } = e {
                v["attempts_left"] = attempts_left.into();
            }
            json_response(status, &v)
        }
    }
}

// ---- recent calls ----

#[derive(Deserialize)]
struct CallsQuery {
    limit: Option<usize>,
}

/// One call: when, who and which tool. There is no field for arguments.
#[derive(Serialize)]
struct CallView {
    at_unix_ms: i64,
    client_name: String,
    tool: String,
}

async fn remote_calls(State(admin): State<Arc<Admin>>, query: Result<Query<CallsQuery>, axum::extract::rejection::QueryRejection>) -> Response {
    let Ok(Query(query)) = query else {
        return refusal(StatusCode::BAD_REQUEST, "limit must be a whole number");
    };
    let limit = query.limit.unwrap_or(DEFAULT_REMOTE_CALLS).min(MAX_REMOTE_CALLS);
    let calls: Vec<CallView> = admin
        .call_log
        .recent()
        .into_iter()
        .take(limit)
        .map(|c| CallView { at_unix_ms: c.at_unix_ms, client_name: c.client_name, tool: c.tool })
        .collect();
    ok(&calls)
}

#[cfg(test)]
#[path = "admin_tests.rs"]
mod tests;
