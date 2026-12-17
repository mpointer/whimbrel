//! Tests for the admin channel (Task 9). The router is driven with `oneshot`; the tunnel tests
//! start the relay in-process on ephemeral ports, as core/mcp-relay-client's tests do.

use super::*;
use crate::remote::{Clock, NewRequest, PAIRING_WINDOW};
use http::{header, HeaderValue, Request, StatusCode};
use memory::Store;
use serde_json::Value;
use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tower::ServiceExt;

const PORT: u16 = 50123;
const SECRET: [u8; 32] = [
    0x10, 0x21, 0x32, 0x43, 0x54, 0x65, 0x76, 0x87, 0x98, 0xa9, 0xba, 0xcb, 0xdc, 0xed, 0xfe, 0x0f,
    0x1e, 0x2d, 0x3c, 0x4b, 0x5a, 0x69, 0x78, 0x87, 0x96, 0xa5, 0xb4, 0xc3, 0xd2, 0xe1, 0xf0, 0x01,
];

fn secret_hex() -> String {
    SECRET.iter().map(|b| format!("{b:02x}")).collect()
}

struct TestClock {
    base: Instant,
    base_ms: i64,
    offset: Mutex<Duration>,
}

impl TestClock {
    fn new() -> Arc<TestClock> {
        let base_ms = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64;
        Arc::new(TestClock { base: Instant::now(), base_ms, offset: Mutex::new(Duration::ZERO) })
    }

    fn advance(&self, by: Duration) {
        *self.offset.lock().unwrap() += by;
    }
}

impl Clock for TestClock {
    fn now(&self) -> Instant {
        self.base + *self.offset.lock().unwrap()
    }
    fn unix_ms(&self) -> i64 {
        self.base_ms + self.offset.lock().unwrap().as_millis() as i64
    }
}

struct NoopLlm;

impl llm::LlmClient for NoopLlm {
    fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
        Err(llm::LlmError::NotImplemented("not called in these tests"))
    }
}

struct H {
    admin: Arc<Admin>,
    router: axum::Router,
    store: Arc<Mutex<Store>>,
    pairing: Arc<Pairing>,
    clock: Arc<TestClock>,
    log: RemoteCallLog,
}

fn harness_with(starter: Option<RelayStarter>) -> H {
    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let clock = TestClock::new();
    let pairing = Arc::new(Pairing::new(Arc::clone(&store), clock.clone()));
    let log = RemoteCallLog::new();
    let parts = RemoteParts { store: Arc::clone(&store), filter_store: Arc::clone(&store), llm_client: Arc::new(NoopLlm) };
    let mut admin = Admin::new(Zeroizing::new(SECRET), parts, Arc::clone(&pairing), log.clone());
    if let Some(s) = starter {
        admin = admin.with_relay_starter(s);
    }
    let admin = Arc::new(admin);
    let router = admin_router(Arc::clone(&admin), PORT);
    H { admin, router, store, pairing, clock, log }
}

fn harness() -> H {
    harness_with(None)
}

fn req(method: &str, path: &str) -> http::request::Builder {
    Request::builder()
        .method(method)
        .uri(path)
        .header(header::HOST, format!("127.0.0.1:{PORT}"))
        .header(header::AUTHORIZATION, format!("Admin {}", secret_hex()))
}

async fn send(router: &axum::Router, r: Request<Body>) -> http::Response<Body> {
    router.clone().oneshot(r).await.unwrap()
}

async fn json_of(res: http::Response<Body>) -> Value {
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&bytes)))
}

async fn get_json(router: &axum::Router, path: &str) -> Value {
    let res = send(router, req("GET", path).body(Body::empty()).unwrap()).await;
    assert_eq!(res.status(), StatusCode::OK, "GET {path}");
    json_of(res).await
}

async fn post_json(router: &axum::Router, path: &str, body: Value) -> http::Response<Body> {
    send(router, req("POST", path).header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap()).await
}

// ---- the door ----

#[tokio::test]
async fn admin_needs_the_secret() {
    let h = harness();
    let bare = || Request::builder().method("GET").uri("/admin/pairing").header(header::HOST, format!("127.0.0.1:{PORT}"));
    let mut wrong = SECRET;
    wrong[31] ^= 1;
    let wrong_hex: String = wrong.iter().map(|b| format!("{b:02x}")).collect();
    for auth in [
        None,
        Some(String::new()),
        Some("Admin".to_string()),
        Some("Admin ".to_string()),
        Some(format!("Admin {wrong_hex}")),
        Some(format!("Bearer {}", secret_hex())),
        Some(format!("Admin {}", &secret_hex()[..62])),
        Some(format!("Admin {}00", secret_hex())),
        Some(format!("Admin {}", "zz".repeat(32))),
    ] {
        let mut b = bare();
        if let Some(a) = &auth {
            b = b.header(header::AUTHORIZATION, a.as_str());
        }
        let res = send(&h.router, b.body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{auth:?}");
        assert!(!format!("{:?}", json_of(res).await).contains(&secret_hex()), "never echoes the secret");
    }
    for ok in [secret_hex(), secret_hex().to_uppercase()] {
        let res = send(&h.router, bare().header(header::AUTHORIZATION, format!("Admin {ok}")).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::OK);
    }
}

#[tokio::test]
async fn admin_refuses_any_origin() {
    let h = harness();
    for origin in ["null", "http://127.0.0.1:50123", "http://localhost:50123", "https://evil.example"] {
        let res = send(&h.router, req("GET", "/admin/pairing").header(header::ORIGIN, origin).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{origin}");
        let res = send(&h.router, req("POST", "/admin/pairing/open").header(header::ORIGIN, origin).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{origin}");
    }
    assert!(h.pairing.open_until().is_none(), "a refused request changed nothing");
}

#[tokio::test]
async fn admin_refuses_a_foreign_host() {
    let h = harness();
    let with_host = |host: Option<&str>| {
        let mut b = Request::builder()
            .method("GET")
            .uri("/admin/pairing")
            .header(header::AUTHORIZATION, format!("Admin {}", secret_hex()));
        if let Some(host) = host {
            b = b.header(header::HOST, host);
        }
        b.body(Body::empty()).unwrap()
    };
    for host in ["evil.example", "evil.example:50123", "127.0.0.1", "127.0.0.1:50124", "localhost", "127.0.0.2:50123", "[::1]:50123", "rebind.attacker.example:50123"] {
        let status = send(&h.router, with_host(Some(host))).await.status();
        assert_eq!(status, StatusCode::MISDIRECTED_REQUEST, "{host}");
    }
    assert_eq!(send(&h.router, with_host(None)).await.status(), StatusCode::MISDIRECTED_REQUEST, "no Host");
    for host in ["127.0.0.1:50123", "localhost:50123", "LOCALHOST:50123"] {
        assert_eq!(send(&h.router, with_host(Some(host))).await.status(), StatusCode::OK, "{host}");
    }
    // Two Host headers, even if both are right.
    let mut r = with_host(Some("127.0.0.1:50123"));
    r.headers_mut().append(header::HOST, HeaderValue::from_static("127.0.0.1:50123"));
    assert_eq!(send(&h.router, r).await.status(), StatusCode::BAD_REQUEST);
}

// ---- pairing ----

fn waiting_request(h: &H, name: &str) -> u64 {
    let client_id = h
        .pairing
        .register(|| h.store.lock().unwrap().insert_remote_client(name, &["https://claude.ai/api/mcp/auth_callback".to_string()], "none").unwrap().0)
        .unwrap();
    h.pairing
        .begin(NewRequest {
            client_id,
            client_name: name.to_string(),
            redirect_uri: "https://claude.ai/api/mcp/auth_callback".into(),
            redirect_host: "claude.ai".into(),
            known_host: true,
            scopes: vec!["read".into(), "write".into()],
            state: None,
            code_challenge: "c".repeat(43),
            cookie_hash: "h".into(),
        })
        .unwrap()
        .auth
        .id
}

#[tokio::test]
async fn pairing_round_trip_through_admin() {
    let h = harness();
    let closed = get_json(&h.router, "/admin/pairing").await;
    assert_eq!(closed, serde_json::json!({ "open_until_unix": null, "pending": [] }));

    let res = post_json(&h.router, "/admin/pairing/open", serde_json::json!({})).await;
    assert_eq!(res.status(), StatusCode::OK);
    let now_unix = h.clock.unix_ms() / 1000;
    let open = get_json(&h.router, "/admin/pairing").await;
    let until = open["open_until_unix"].as_i64().expect("open_until_unix while open");
    assert!((until - (now_unix + PAIRING_WINDOW.as_secs() as i64)).abs() <= 1, "{open}");

    let first = waiting_request(&h, "Claude");
    let second = waiting_request(&h, "Other");
    let open = get_json(&h.router, "/admin/pairing").await;
    let pending = open["pending"].as_array().unwrap();
    assert_eq!(pending.len(), 2, "{open}");
    // Both expire at the same instant under the test clock, so find the first by name.
    let p = pending.iter().find(|p| p["client_name"] == "Claude").unwrap();
    assert_eq!(p["id"], Value::String(first.to_string()), "the id is a string: {p}");
    assert_eq!(p["client_name"], "Claude");
    assert_eq!(p["redirect_host"], "claude.ai");
    assert_eq!(p["known_host"], true);
    assert_eq!(p["others_pending"], true);
    assert!(p["expires_at_unix"].as_i64().unwrap() > now_unix);
    let mut keys: Vec<&str> = p.as_object().unwrap().keys().map(|k| k.as_str()).collect();
    keys.sort_unstable();
    // No match code: only the browser that started the sign-in shows it.
    assert_eq!(keys, ["client_name", "expires_at_unix", "id", "known_host", "others_pending", "redirect_host"]);
    for code in [h.pairing.code_of(first), h.pairing.code_of(second)] {
        assert!(!open.to_string().contains(&code), "the pairing state never carries a code: {open}");
    }

    // Deny one, an unknown id, a malformed id, then Allow the other.
    // Deny one (no code needed), an unknown id, a malformed id, then Allow the other with its code.
    let code = h.pairing.code_of(first);
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": second.to_string(), "allow": false, "scopes": [] })).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(json_of(res).await["result"], "denied");
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": "1", "allow": true, "code": code, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::NOT_FOUND);
    assert_eq!(json_of(res).await["result"], "unknown");
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": "not a number", "allow": true, "code": code, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let spaced = format!("{} {}", &code[..3], &code[3..]);
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": first.to_string(), "allow": true, "code": spaced, "scopes": ["read", "write"] })).await;
    assert_eq!(res.status(), StatusCode::OK);
    let v = json_of(res).await;
    assert_eq!(v["result"], "allowed", "{v}");
    assert!(v["open_until_unix"].is_null() && v["pending"] == serde_json::json!([]), "the pairing state rides along: {v}");
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": first.to_string(), "allow": true, "code": code, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::CONFLICT, "already answered");
    assert_eq!(json_of(res).await["result"], "answered");

    let after = get_json(&h.router, "/admin/pairing").await;
    assert_eq!(after, serde_json::json!({ "open_until_unix": null, "pending": [] }), "an Allow closes the window");
    let approved = h.store.lock().unwrap().list_remote_clients(true).unwrap();
    assert_eq!(approved.len(), 1);
    assert_eq!(approved[0].scopes, vec!["read".to_string()], "only read is granted");

    // Open again, then Cancel.
    post_json(&h.router, "/admin/pairing/open", serde_json::json!({})).await;
    assert!(get_json(&h.router, "/admin/pairing").await["open_until_unix"].is_i64());
    let res = post_json(&h.router, "/admin/pairing/cancel", serde_json::json!({})).await;
    assert_eq!(res.status(), StatusCode::OK);
    assert!(get_json(&h.router, "/admin/pairing").await["open_until_unix"].is_null());
}

#[tokio::test]
async fn allow_needs_the_typed_code_and_three_wrong_ones_deny() {
    let h = harness();
    h.pairing.open(h.clock.now());
    let id = waiting_request(&h, "Claude");
    let code = h.pairing.code_of(id);
    let wrong = if code == "000000" { "000001".to_string() } else { "000000".to_string() };
    let decide = |body: Value| post_json(&h.router, "/admin/pairing/decide", body);

    // Allow without a code is a wrong code, counted.
    let res = decide(serde_json::json!({ "id": id.to_string(), "allow": true, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let v = json_of(res).await;
    assert_eq!(v["result"], "wrong_code", "{v}");
    assert_eq!(v["attempts_left"], 2, "{v}");
    assert!(!v.to_string().contains(&code), "a refusal never shows the right code: {v}");

    let res = decide(serde_json::json!({ "id": id.to_string(), "allow": true, "code": wrong, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let v = json_of(res).await;
    assert_eq!((v["result"].as_str(), v["attempts_left"].as_i64()), (Some("wrong_code"), Some(1)), "{v}");
    assert!(!v.to_string().contains(&code), "{v}");
    // Still waiting, nothing approved.
    assert_eq!(get_json(&h.router, "/admin/pairing").await["pending"].as_array().unwrap().len(), 1);
    assert!(h.store.lock().unwrap().list_remote_clients(true).unwrap().is_empty());

    let res = decide(serde_json::json!({ "id": id.to_string(), "allow": true, "code": wrong, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let v = json_of(res).await;
    assert_eq!(v["result"], "too_many_tries", "{v}");
    assert!(v.get("attempts_left").is_none(), "{v}");
    assert!(!v.to_string().contains(&code), "{v}");
    // Denied: gone from the prompt, and the right code no longer helps.
    assert_eq!(get_json(&h.router, "/admin/pairing").await["pending"], serde_json::json!([]));
    let res = decide(serde_json::json!({ "id": id.to_string(), "allow": true, "code": code, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(res).await["result"], "answered");
    assert!(h.store.lock().unwrap().list_remote_clients(true).unwrap().is_empty());
    // The window stays open for the user's own request.
    assert!(get_json(&h.router, "/admin/pairing").await["open_until_unix"].is_i64());
}

#[tokio::test]
async fn deciding_an_expired_request_says_expired() {
    let h = harness();
    h.pairing.open(h.clock.now());
    let id = waiting_request(&h, "Claude");
    let code = h.pairing.code_of(id);
    h.pairing.cancel();
    let res = post_json(&h.router, "/admin/pairing/decide", serde_json::json!({ "id": id.to_string(), "allow": true, "code": code, "scopes": ["read"] })).await;
    assert_eq!(res.status(), StatusCode::CONFLICT);
    assert_eq!(json_of(res).await["result"], "expired");
}

#[tokio::test]
async fn the_sweep_closes_a_timed_out_window() {
    let h = harness();
    h.pairing.open(h.clock.now());
    waiting_request(&h, "Claude");
    let unapproved = |h: &H| h.store.lock().unwrap().list_remote_clients(false).unwrap().len();
    assert_eq!(unapproved(&h), 1);
    let sweeper = spawn_sweeper(Arc::clone(&h.pairing), Duration::from_millis(10));
    h.clock.advance(PAIRING_WINDOW + Duration::from_secs(1));
    // Watched through the store only: no call into the pairing, which would sweep by itself.
    let deadline = Instant::now() + Duration::from_secs(5);
    while unapproved(&h) != 0 {
        assert!(Instant::now() < deadline, "the sweep task never closed the timed-out window");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    sweeper.abort();
}

// ---- recent calls ----

#[tokio::test]
async fn remote_calls_never_include_arguments() {
    let h = harness();
    assert_eq!(get_json(&h.router, "/admin/remote-calls").await, serde_json::json!([]));
    for i in 0..250i64 {
        h.log.record(1_000 + i, "Claude", if i % 2 == 0 { "search_memory" } else { "get_meeting" });
    }
    let all = get_json(&h.router, "/admin/remote-calls").await;
    let all = all.as_array().unwrap();
    assert_eq!(all.len(), 50, "default limit");
    assert_eq!(all[0]["at_unix_ms"], 1_249, "newest first");
    assert_eq!(all[1]["at_unix_ms"], 1_248);
    for c in all {
        let mut keys: Vec<&str> = c.as_object().unwrap().keys().map(|k| k.as_str()).collect();
        keys.sort_unstable();
        assert_eq!(keys, ["at_unix_ms", "client_name", "tool"], "never arguments: {c}");
    }
    assert_eq!(get_json(&h.router, "/admin/remote-calls?limit=3").await.as_array().unwrap().len(), 3);
    assert_eq!(get_json(&h.router, "/admin/remote-calls?limit=1000").await.as_array().unwrap().len(), 200, "max 200");
    let res = send(&h.router, req("GET", "/admin/remote-calls?limit=lots").body(Body::empty()).unwrap()).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
}

// ---- the tunnel, against a relay in-process ----

const DOMAIN: &str = "mcp.whimbrelapp.com";
const CONTROL_NAME: &str = "relay.whimbrelapp.com";

struct Ca {
    cert: rcgen::Certificate,
    key: rcgen::KeyPair,
}

struct Leaf {
    cert_pem: String,
    key_pem: String,
}

impl Ca {
    fn new() -> Ca {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, "Test CA");
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        Ca { cert, key }
    }

    fn leaf(&self, names: &[&str]) -> Leaf {
        let params = rcgen::CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.cert, &self.key).unwrap();
        Leaf { cert_pem: cert.pem(), key_pem: key.serialize_pem() }
    }

    fn roots(&self) -> mcp_relay_client::RootCertStore {
        let mut roots = mcp_relay_client::RootCertStore::empty();
        roots.add(self.cert.der().clone()).unwrap();
        roots
    }
}

struct TestRelay {
    relay: Arc<whimbrel_relay::Relay>,
    control: SocketAddr,
    ca: Arc<Ca>,
    signer: ed25519_dalek::SigningKey,
}

impl TestRelay {
    async fn start() -> TestRelay {
        let ca = Arc::new(Ca::new());
        let control_leaf = ca.leaf(&[CONTROL_NAME, "127.0.0.1"]);
        let signer = ed25519_dalek::SigningKey::from_bytes(&rand::random::<[u8; 32]>());
        let public = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control = control_listener.local_addr().unwrap();
        let relay = whimbrel_relay::Relay::new(whimbrel_relay::Config {
            public_addr: "127.0.0.1:0".parse().unwrap(),
            control_addr: "127.0.0.1:0".parse().unwrap(),
            domain: DOMAIN.to_string(),
            ticket_key: signer.verifying_key(),
            control_tls: whimbrel_relay::control_tls_from_pem(control_leaf.cert_pem.as_bytes(), control_leaf.key_pem.as_bytes(), DOMAIN)
                .unwrap(),
            proxy_protocol: false,
            limits: whimbrel_relay::limits::Limits::default(),
            idle_timeout: whimbrel_relay::config::DEFAULT_IDLE_TIMEOUT,
            max_public_conns: whimbrel_relay::config::DEFAULT_MAX_PUBLIC_CONNS,
            max_control_conns: whimbrel_relay::config::DEFAULT_MAX_CONTROL_CONNS,
            max_public_conns_per_ip: whimbrel_relay::config::DEFAULT_MAX_PUBLIC_CONNS_PER_IP,
            max_unauth_control_conns_per_ip: whimbrel_relay::config::DEFAULT_MAX_UNAUTH_CONTROL_CONNS_PER_IP,
        });
        let serving = relay.clone();
        tokio::spawn(async move {
            let _ = serving.serve(whimbrel_relay::Listeners { public, control: control_listener }).await;
        });
        TestRelay { relay, control, ca, signer }
    }

    fn options(&self) -> mcp_relay_client::Options {
        mcp_relay_client::Options {
            control_roots: Some(Arc::new(self.ca.roots())),
            backoff_first: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            backoff_reset_after: Duration::from_secs(1),
            max_streams: mcp_relay_client::DEFAULT_MAX_STREAMS,
        }
    }

    fn starter(&self) -> RelayStarter {
        let options = self.options();
        Box::new(move |cfg, router| mcp_relay_client::start_with(cfg, router, options.clone()))
    }

    /// The PUT body for `label`, as the app sends it.
    fn put_body(&self, label: &str, exp_unix: u64) -> Value {
        let leaf = self.ca.leaf(&[&format!("{label}.{DOMAIN}")]);
        let ticket = relay_proto::encode_ticket(
            &relay_proto::Ticket {
                label: label.to_string(),
                account_id: "acct_test".into(),
                device_id: "dev_test".into(),
                exp_unix,
                gen: 0,
            },
            &self.signer,
        );
        serde_json::json!({
            "control_addr": self.control.to_string(),
            "label": label,
            "cert_chain_pem": leaf.cert_pem,
            "key_pem": leaf.key_pem,
            "ticket": ticket,
            "ticket_exp_unix": exp_unix,
        })
    }

    fn holds(&self, label: &str) -> bool {
        self.relay.registry().get(label).is_some()
    }
}

fn random_label() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    (0..12).map(|_| ALPHABET[rand::random::<usize>() % 32] as char).collect()
}

/// Half an hour ahead: the relay refuses a ticket more than an hour ahead.
fn exp_soon() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 1_800
}

async fn put_relay(router: &axum::Router, body: &Value) -> http::Response<Body> {
    send(router, req("PUT", "/admin/relay").header(header::CONTENT_TYPE, "application/json").body(Body::from(body.to_string())).unwrap()).await
}

async fn wait_connected(router: &axum::Router) -> Value {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let got = get_json(router, "/admin/relay").await;
        if got["status"]["state"] == "connected" {
            return got;
        }
        assert!(Instant::now() < deadline, "never connected: {got}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn put_relay_starts_the_tunnel_and_get_reports_it() {
    let relay = TestRelay::start().await;
    let h = harness_with(Some(relay.starter()));
    let off = get_json(&h.router, "/admin/relay").await;
    assert_eq!(off, serde_json::json!({ "status": { "state": "off" }, "address": null, "expires_at_unix_ms": null }));

    let label = random_label();
    let exp = exp_soon();
    let res = put_relay(&h.router, &relay.put_body(&label, exp)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let put = json_of(res).await;
    assert!(["connecting", "connected"].contains(&put["status"]["state"].as_str().unwrap()), "{put}");
    let got = wait_connected(&h.router).await;
    assert_eq!(got["address"], format!("https://{label}.{DOMAIN}/mcp"));
    assert_eq!(got["expires_at_unix_ms"], exp * 1000);
    assert!(relay.holds(&label));

    // The same label again is an update: the tunnel stays, the expiry moves.
    let res = put_relay(&h.router, &relay.put_body(&label, exp + 60)).await;
    assert_eq!(res.status(), StatusCode::OK);
    let got = wait_connected(&h.router).await;
    assert_eq!(got["expires_at_unix_ms"], (exp + 60) * 1000);

    // A body that is not a RelayConfig: a fixed 400 that never echoes the key.
    let mut bad = relay.put_body(&label, exp);
    bad["ticket_exp_unix"] = Value::String("soon".into());
    let key = bad["key_pem"].as_str().unwrap().to_string();
    let res = put_relay(&h.router, &bad).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    let body = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    assert!(!String::from_utf8_lossy(&body).contains(&key[30..60]), "never echoes the key");
    let mut bad = relay.put_body(&label, exp);
    for label in ["evil.example/x", "abc", "abcdefghij01"] {
        bad["label"] = Value::String(label.into());
        assert_eq!(put_relay(&h.router, &bad).await.status(), StatusCode::BAD_REQUEST, "{label} is not a label");
    }

    // DELETE stops it; a PUT after that starts it again.
    let res = send(&h.router, req("DELETE", "/admin/relay").body(Body::empty()).unwrap()).await;
    assert!(res.status().is_success());
    assert_eq!(get_json(&h.router, "/admin/relay").await["status"]["state"], "off");
    let res = put_relay(&h.router, &relay.put_body(&label, exp)).await;
    assert_eq!(res.status(), StatusCode::OK);
    wait_connected(&h.router).await;

    h.admin.stop_relay();
    assert_eq!(get_json(&h.router, "/admin/relay").await["status"]["state"], "off");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn put_relay_refuses_an_uppercase_label() {
    let relay = TestRelay::start().await;
    let h = harness_with(Some(relay.starter()));
    let label = random_label();
    // The certificate and ticket name the label as it is; the label in the body is uppercase.
    let mut body = relay.put_body(&label, exp_soon());
    body["label"] = Value::String(label.to_ascii_uppercase());
    let res = put_relay(&h.router, &body).await;
    assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    assert_eq!(get_json(&h.router, "/admin/relay").await["status"]["state"], "off");
    assert!(!relay.holds(&label));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_label_change_starts_a_new_tunnel() {
    let relay = TestRelay::start().await;
    let h = harness_with(Some(relay.starter()));
    let first = random_label();
    let second = random_label();
    assert_eq!(put_relay(&h.router, &relay.put_body(&first, exp_soon())).await.status(), StatusCode::OK);
    wait_connected(&h.router).await;
    assert!(relay.holds(&first));

    // A new label: the old handle stops and a new one starts, with a router for the new name.
    assert_eq!(put_relay(&h.router, &relay.put_body(&second, exp_soon())).await.status(), StatusCode::OK);
    let got = wait_connected(&h.router).await;
    assert_eq!(got["address"], format!("https://{second}.{DOMAIN}/mcp"));
    let deadline = Instant::now() + Duration::from_secs(10);
    while relay.holds(&first) || !relay.holds(&second) {
        assert!(Instant::now() < deadline, "the old tunnel was not closed or the new one not opened");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    let issuer = h.admin.served_host().expect("a router is built");
    assert_eq!(issuer, format!("{second}.{DOMAIN}"));
}

#[test]
fn relay_status_is_tagged_snake_case() {
    use mcp_relay_client::RelayStatus as S;
    let cases = [
        (S::Off, serde_json::json!({ "state": "off" })),
        (S::Connecting, serde_json::json!({ "state": "connecting" })),
        (S::Connected, serde_json::json!({ "state": "connected" })),
        (S::Offline { reason: "no network".into() }, serde_json::json!({ "state": "offline", "reason": "no network" })),
        (S::TicketExpired, serde_json::json!({ "state": "ticket_expired" })),
        (S::CertificateProblem { reason: "bad key".into() }, serde_json::json!({ "state": "certificate_problem", "reason": "bad key" })),
    ];
    for (status, want) in cases {
        assert_eq!(serde_json::to_value(StatusJson::from(&status)).unwrap(), want);
    }
}
