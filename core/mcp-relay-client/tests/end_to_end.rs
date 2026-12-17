//! End to end: a relay in-process on ephemeral ports (as in relay/tests/route.rs), this crate's
//! tunnel client holding the tunnel, and public HTTPS clients that reach the computer by name.
//!
//! The relay runs on its own tokio runtime so a test can stop it completely (its accept loops
//! and tunnels are detached tasks) and start it again on the same ports.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::routing::get;
use ed25519_dalek::SigningKey;
use mcp_relay_client::{start_with, Options, RelayConfig, RelayHandle, RelayStatus};
use memory::mcp_oauth::{hash_oauth_secret, NewOauthToken};
use memory::Store;
use relay_proto::{encode_ticket, Ticket};
use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, RootCertStore};
use serde_json::Value;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use tokio_util::sync::CancellationToken;
use whimbrel_relay::{control_tls_from_pem, Config, Listeners, Relay};
use zeroize::Zeroizing;

const DOMAIN: &str = "mcp.whimbrelapp.com";
const CONTROL_NAME: &str = "relay.whimbrelapp.com";
const WAIT: Duration = Duration::from_secs(10);
/// How long the test router's `/slow` takes to answer.
const SLOW: Duration = Duration::from_secs(4);

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as i64
}

// ---- certificates ----

struct Ca {
    cert: rcgen::Certificate,
    params: rcgen::CertificateParams,
    key: rcgen::KeyPair,
}

struct Leaf {
    cert_pem: String,
    key_pem: String,
    der: CertificateDer<'static>,
}

impl Ca {
    fn new() -> Ca {
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, "Test CA");
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        Ca { cert, params, key }
    }

    fn leaf(&self, names: &[&str]) -> Leaf {
        let params =
            rcgen::CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &rcgen::Issuer::from_params(&self.params, &self.key)).unwrap();
        Leaf { cert_pem: cert.pem(), key_pem: key.serialize_pem(), der: cert.der().clone() }
    }

    fn roots(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots.add(self.cert.der().clone()).unwrap();
        roots
    }

    fn client_config(&self) -> Arc<ClientConfig> {
        Arc::new(
            ClientConfig::builder_with_provider(provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(self.roots())
                .with_no_client_auth(),
        )
    }
}

// ---- the relay ----

struct TestRelay {
    rt: Option<tokio::runtime::Runtime>,
    relay: Arc<Relay>,
    public: SocketAddr,
    control: SocketAddr,
    /// Bound once and kept, so a restarted relay serves the same ports.
    public_listener: std::net::TcpListener,
    control_listener: std::net::TcpListener,
    ca: Arc<Ca>,
    control_leaf: Leaf,
    signer: SigningKey,
}

impl TestRelay {
    fn start() -> TestRelay {
        let ca = Arc::new(Ca::new());
        // The client dials 127.0.0.1, so the control certificate names that address too.
        let control_leaf = ca.leaf(&[CONTROL_NAME, "127.0.0.1"]);
        let signer = SigningKey::from_bytes(&rand::random::<[u8; 32]>());
        let public_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let control_listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let public = public_listener.local_addr().unwrap();
        let control = control_listener.local_addr().unwrap();
        let mut r = TestRelay {
            rt: None,
            relay: Relay::new(Self::config_for(&control_leaf, &signer)),
            public,
            control,
            public_listener,
            control_listener,
            ca,
            control_leaf,
            signer,
        };
        r.launch();
        r
    }

    fn config_for(control_leaf: &Leaf, signer: &SigningKey) -> Config {
        Config {
            public_addr: "127.0.0.1:0".parse().unwrap(),
            control_addr: "127.0.0.1:0".parse().unwrap(),
            domain: DOMAIN.to_string(),
            ticket_key: signer.verifying_key(),
            control_tls: control_tls_from_pem(control_leaf.cert_pem.as_bytes(), control_leaf.key_pem.as_bytes(), DOMAIN)
                .unwrap(),
            proxy_protocol: false,
            limits: whimbrel_relay::limits::Limits::default(),
            idle_timeout: whimbrel_relay::config::DEFAULT_IDLE_TIMEOUT,
            max_public_conns: whimbrel_relay::config::DEFAULT_MAX_PUBLIC_CONNS,
            max_control_conns: whimbrel_relay::config::DEFAULT_MAX_CONTROL_CONNS,
            max_public_conns_per_ip: whimbrel_relay::config::DEFAULT_MAX_PUBLIC_CONNS_PER_IP,
            max_unauth_control_conns_per_ip: whimbrel_relay::config::DEFAULT_MAX_UNAUTH_CONTROL_CONNS_PER_IP,
        }
    }

    /// Starts a fresh relay on its own runtime, serving the kept ports.
    fn launch(&mut self) {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let relay = Relay::new(Self::config_for(&self.control_leaf, &self.signer));
        let public = self.public_listener.try_clone().unwrap();
        let control = self.control_listener.try_clone().unwrap();
        public.set_nonblocking(true).unwrap();
        control.set_nonblocking(true).unwrap();
        let serving = relay.clone();
        rt.spawn(async move {
            let public = tokio::net::TcpListener::from_std(public).unwrap();
            let control = tokio::net::TcpListener::from_std(control).unwrap();
            let _ = serving.serve(Listeners { public, control }).await;
        });
        self.relay = relay;
        self.rt = Some(rt);
    }

    /// Stops the relay and everything it runs: listeners, tunnels, spliced connections.
    async fn halt(&mut self) {
        if let Some(rt) = self.rt.take() {
            tokio::task::spawn_blocking(move || drop(rt)).await.unwrap();
        }
    }

    fn ticket(&self, label: &str, exp_unix: u64) -> String {
        let t = Ticket {
            label: label.to_string(),
            account_id: "acct_test".into(),
            device_id: "dev_test".into(),
            exp_unix,
            gen: 0,
        };
        encode_ticket(&t, &self.signer)
    }

    fn options(&self) -> Options {
        Options {
            control_roots: Some(Arc::new(self.ca.roots())),
            backoff_first: Duration::from_millis(50),
            backoff_max: Duration::from_millis(200),
            backoff_reset_after: Duration::from_secs(1),
            max_streams: mcp_relay_client::DEFAULT_MAX_STREAMS,
        }
    }

    /// A client configuration for `label` with `leaf` as the label's certificate.
    fn client_cfg(&self, label: &str, leaf: &Leaf, exp_unix: u64) -> RelayConfig {
        RelayConfig {
            control_addr: self.control.to_string(),
            label: label.to_string(),
            cert_chain_pem: leaf.cert_pem.clone(),
            key_pem: Zeroizing::new(leaf.key_pem.clone()),
            ticket: self.ticket(label, exp_unix),
            ticket_exp_unix: exp_unix,
        }
    }

    fn tunnel_id(&self, label: &str) -> Option<u64> {
        self.relay.registry().get(label).map(|t| t.id())
    }

    /// An HTTPS client that reaches `https://<label>.<DOMAIN>/` through the relay's public port.
    fn https(&self, label: &str) -> reqwest::Client {
        self.https_builder(label).build().unwrap()
    }

    fn https_builder(&self, label: &str) -> reqwest::ClientBuilder {
        reqwest::Client::builder()
            .use_rustls_tls()
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_der(self.ca.cert.der()).unwrap())
            .resolve(&host(label), self.public)
            .timeout(Duration::from_secs(20))
    }

    /// The certificate the computer presents for `<sni_label>.<DOMAIN>`, or `None` when the
    /// handshake fails.
    async fn served_cert(&self, sni_label: &str) -> Option<Vec<u8>> {
        let tcp = TcpStream::connect(self.public).await.ok()?;
        let name = ServerName::try_from(host(sni_label)).unwrap();
        let tls = timeout(WAIT, TlsConnector::from(self.ca.client_config()).connect(name, tcp)).await.ok()?.ok()?;
        tls.get_ref().1.peer_certificates()?.first().map(|c| c.to_vec())
    }
}

impl Drop for TestRelay {
    // A runtime cannot be dropped inside the test's own async context.
    fn drop(&mut self) {
        if let Some(rt) = self.rt.take() {
            rt.shutdown_background();
        }
    }
}

fn host(label: &str) -> String {
    format!("{label}.{DOMAIN}")
}

fn random_label() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    (0..12).map(|_| ALPHABET[rand::random::<usize>() % 32] as char).collect()
}

/// A small router for the tests that do not need MCP.
fn test_router() -> axum::Router {
    axum::Router::new().route("/hello", get(|| async { "hello" })).route(
        "/slow",
        get(|| async {
            tokio::time::sleep(SLOW).await;
            "slow done"
        }),
    )
}

/// Polls the status until `want` holds, or panics with the last status seen.
async fn wait_status(h: &RelayHandle, what: &str, want: impl Fn(&RelayStatus) -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let s = h.status();
        if want(&s) {
            return;
        }
        if tokio::time::Instant::now() > deadline {
            panic!("status never became {what}; last {s:?}");
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_connected(h: &RelayHandle) {
    wait_status(h, "Connected", |s| *s == RelayStatus::Connected).await
}

async fn hello(r: &TestRelay, label: &str) -> Result<String, reqwest::Error> {
    r.https(label).get(format!("https://{}/hello", host(label))).send().await?.error_for_status()?.text().await
}

// ---- tests ----

struct NoopLlm;

impl llm::LlmClient for NoopLlm {
    fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
        Err(llm::LlmError::NotImplemented("not called in these tests"))
    }
}

/// An approved remote client with a live access token; returns `Bearer <token>`.
fn seed_remote_client(store: &Mutex<Store>) -> String {
    let store = store.lock().unwrap();
    let (id, _) = store
        .insert_remote_client("Claude", &["https://claude.ai/api/mcp/auth_callback".to_string()], "none")
        .unwrap();
    store.approve_remote_client(id, &["read".to_string()], now_ms() - 1_000).unwrap();
    let token = format!("access-{id}-{:032x}", rand::random::<u128>());
    store
        .put_oauth_token(&NewOauthToken {
            token_hash: hash_oauth_secret(&token),
            client_id: id,
            kind: "access".into(),
            family: format!("family-{id}"),
            expires_at_unix_ms: now_ms() + 3_600_000,
        })
        .unwrap();
    format!("Bearer {token}")
}

/// The first JSON-RPC response (a message with an `id`) in an SSE or JSON body.
async fn rpc_response(mut res: reqwest::Response) -> Value {
    let mut buf = String::new();
    while let Some(chunk) = timeout(WAIT, res.chunk()).await.expect("the response stalled").unwrap() {
        buf.push_str(&String::from_utf8_lossy(&chunk));
        if let Ok(v) = serde_json::from_str::<Value>(buf.trim()) {
            return v;
        }
        for line in buf.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                    if v.get("id").is_some() {
                        return v;
                    }
                }
            }
        }
    }
    panic!("no JSON-RPC response in the body: {buf}");
}

#[tokio::test]
async fn claude_like_client_lists_tools_through_the_relay() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);

    let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
    let bearer = seed_remote_client(&store);
    let pairing = Arc::new(mcp_server::remote::Pairing::with_system_clock(Arc::clone(&store)));
    let router = mcp_server::build_remote_router(
        Arc::clone(&store),
        Arc::clone(&store),
        Arc::new(NoopLlm),
        pairing,
        host(&label),
        mcp_server::remote::RemoteCallLog::new(),
    );
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 300), router, r.options());
    wait_connected(&h).await;

    let client = r.https(&label);
    let url = format!("https://{}/mcp", host(&label));
    let post = |body: &str, sid: Option<&str>| {
        let mut req = client
            .post(&url)
            .header("authorization", &bearer)
            .header("content-type", "application/json")
            .header("accept", "application/json, text/event-stream")
            .body(body.to_string());
        if let Some(sid) = sid {
            req = req.header("mcp-session-id", sid).header("mcp-protocol-version", "2025-06-18");
        }
        req.send()
    };

    let init = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"claude-like","version":"1"}}}"#;
    let res = post(init, None).await.unwrap();
    assert_eq!(res.status(), 200);
    // ALPN chose HTTP/2, as claude.ai's client would.
    assert_eq!(res.version(), reqwest::Version::HTTP_2);
    let sid = res.headers().get("mcp-session-id").expect("a session id").to_str().unwrap().to_string();
    let v = rpc_response(res).await;
    assert!(v.get("result").is_some(), "{v}");

    let res = post(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#, Some(&sid)).await.unwrap();
    assert_eq!(res.status(), 202);

    let res = post(r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#, Some(&sid)).await.unwrap();
    assert_eq!(res.status(), 200);
    let v = rpc_response(res).await;
    let tools = v["result"]["tools"].as_array().unwrap_or_else(|| panic!("no tools: {v}"));
    assert!(!tools.is_empty(), "{v}");
    assert!(tools.iter().all(|t| t["name"].is_string()), "{v}");

    // HTTP/1.1 works too, and the front door still wants a token.
    let http1 = r.https_builder(&label).http1_only().build().unwrap();
    let res = http1.post(&url).header("content-type", "application/json").body(init).send().await.unwrap();
    assert_eq!(res.version(), reqwest::Version::HTTP_11);
    assert_eq!(res.status(), 401);
    h.stop();
}

#[tokio::test]
async fn reconnects_after_the_relay_restarts() {
    let mut r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 300), test_router(), r.options());
    wait_connected(&h).await;
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");

    r.halt().await;
    wait_status(&h, "Offline", |s| matches!(s, RelayStatus::Offline { .. })).await;
    if let RelayStatus::Offline { reason } = h.status() {
        assert!(!reason.is_empty() && !reason.contains('.'), "plain words, no ticket: {reason:?}");
    }

    r.launch();
    wait_connected(&h).await;
    assert!(r.tunnel_id(&label).is_some());
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

#[tokio::test]
async fn a_new_certificate_is_used_without_dropping_the_tunnel() {
    let r = TestRelay::start();
    let label = random_label();
    let first = r.ca.leaf(&[&host(&label)]);
    let second = r.ca.leaf(&[&host(&label)]);
    let exp = now_unix() + 300;
    let h = start_with(r.client_cfg(&label, &first, exp), test_router(), r.options());
    wait_connected(&h).await;
    let tunnel = r.tunnel_id(&label).expect("a tunnel");
    assert_eq!(r.served_cert(&label).await.as_deref(), Some(first.der.as_ref()));

    // Same ticket, new certificate.
    let mut cfg = r.client_cfg(&label, &second, exp);
    cfg.ticket = r.client_cfg(&label, &first, exp).ticket;
    h.update(cfg);
    timeout(WAIT, async {
        while r.served_cert(&label).await.as_deref() != Some(second.der.as_ref()) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the new certificate was never served");

    assert_eq!(r.tunnel_id(&label), Some(tunnel), "the tunnel was replaced");
    assert_eq!(h.status(), RelayStatus::Connected);
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

#[tokio::test]
async fn an_expired_ticket_shows_ticket_expired() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 2), test_router(), r.options());
    wait_connected(&h).await;
    wait_status(&h, "TicketExpired", |s| *s == RelayStatus::TicketExpired).await;
    // It stays there (no reconnect loop with a dead ticket) and the tunnel is gone.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(h.status(), RelayStatus::TicketExpired);
    assert_eq!(r.tunnel_id(&label), None);

    // A fresh ticket brings it back.
    h.update(r.client_cfg(&label, &leaf, now_unix() + 300));
    wait_connected(&h).await;
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();

    // A ticket that is already past its expiry never connects.
    let other = random_label();
    let leaf = r.ca.leaf(&[&host(&other)]);
    let h = start_with(r.client_cfg(&other, &leaf, now_unix() - 1), test_router(), r.options());
    wait_status(&h, "TicketExpired", |s| *s == RelayStatus::TicketExpired).await;
    assert_eq!(r.tunnel_id(&other), None);
}

#[tokio::test]
async fn a_wrong_sni_gets_no_certificate() {
    let r = TestRelay::start();
    // The relay routes `<label>` to this computer, but the computer is set up for another label
    // (as if the relay misrouted): it must hold no certificate for the name that arrives.
    let label = random_label();
    let configured = random_label();
    let leaf = r.ca.leaf(&[&host(&label), &host(&configured)]);
    let mut cfg = r.client_cfg(&label, &leaf, now_unix() + 300);
    cfg.label = configured.clone();
    let h = start_with(cfg, test_router(), r.options());
    wait_connected(&h).await;
    assert!(r.tunnel_id(&label).is_some());

    assert_eq!(r.served_cert(&label).await, None, "a certificate was served for a name that is not ours");
    assert!(hello(&r, &label).await.is_err());
    // The tunnel survives a refused handshake.
    assert_eq!(h.status(), RelayStatus::Connected);
    h.stop();
}

#[tokio::test]
async fn renew_keeps_live_requests() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    // The first ticket runs out while the slow request is still going.
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 3), test_router(), r.options());
    wait_connected(&h).await;
    let tunnel = r.tunnel_id(&label).expect("a tunnel");

    let client = r.https(&label);
    let url = format!("https://{}/slow", host(&label));
    let slow = tokio::spawn(async move { client.get(url).send().await?.error_for_status()?.text().await });
    tokio::time::sleep(Duration::from_millis(300)).await;

    h.update(r.client_cfg(&label, &leaf, now_unix() + 300));
    let body = timeout(SLOW + WAIT, slow).await.expect("the slow request hung").unwrap();
    assert_eq!(body.expect("the slow request failed"), "slow done");

    // Past the first ticket's expiry: the same tunnel, still connected, still serving.
    assert_eq!(r.tunnel_id(&label), Some(tunnel), "the tunnel was replaced");
    assert_eq!(h.status(), RelayStatus::Connected);
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

#[tokio::test]
async fn stop_sets_off_and_closes_the_tunnel() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 300), test_router(), r.options());
    wait_connected(&h).await;
    assert!(r.tunnel_id(&label).is_some());

    h.stop();
    assert_eq!(h.status(), RelayStatus::Off);
    timeout(WAIT, async {
        while r.tunnel_id(&label).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the relay still holds the tunnel");
    assert!(hello(&r, &label).await.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.status(), RelayStatus::Off, "it came back after stop");
    assert_eq!(r.tunnel_id(&label), None);

    // Dropping the handle does the same.
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 300), test_router(), r.options());
    wait_connected(&h).await;
    drop(h);
    timeout(WAIT, async {
        while r.tunnel_id(&label).is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the relay still holds the tunnel after the handle was dropped");
}

#[tokio::test]
async fn a_bad_certificate_shows_certificate_problem() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let other = r.ca.leaf(&[&host(&label)]);

    let mut cfg = r.client_cfg(&label, &leaf, now_unix() + 300);
    cfg.cert_chain_pem = "not a certificate".into();
    let h = start_with(cfg, test_router(), r.options());
    wait_status(&h, "CertificateProblem", |s| matches!(s, RelayStatus::CertificateProblem { .. })).await;
    assert_eq!(r.tunnel_id(&label), None);

    // A key that does not match the certificate.
    let mut cfg = r.client_cfg(&label, &leaf, now_unix() + 300);
    cfg.key_pem = Zeroizing::new(other.key_pem.clone());
    h.update(cfg);
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(matches!(h.status(), RelayStatus::CertificateProblem { .. }), "{:?}", h.status());
    assert_eq!(r.tunnel_id(&label), None);

    // A good pair connects.
    h.update(r.client_cfg(&label, &leaf, now_unix() + 300));
    wait_connected(&h).await;
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

/// A TCP proxy in front of the relay's control port that can freeze the connections it holds:
/// both sockets stay open and no byte moves, as a link left half-open by sleep or a dead network.
struct FreezingProxy {
    addr: SocketAddr,
    conns: Arc<Mutex<Vec<CancellationToken>>>,
}

impl FreezingProxy {
    async fn start(upstream: SocketAddr) -> FreezingProxy {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let conns: Arc<Mutex<Vec<CancellationToken>>> = Arc::new(Mutex::new(Vec::new()));
        let registered = Arc::clone(&conns);
        tokio::spawn(async move {
            while let Ok((mut down, _)) = listener.accept().await {
                let freeze = CancellationToken::new();
                registered.lock().unwrap().push(freeze.clone());
                tokio::spawn(async move {
                    let Ok(mut up) = TcpStream::connect(upstream).await else { return };
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut down, &mut up) => return,
                        _ = freeze.cancelled() => {}
                    }
                    let _held = (down, up);
                    std::future::pending::<()>().await;
                });
            }
        });
        FreezingProxy { addr, conns }
    }

    /// Freezes every connection open now; new ones still pass.
    fn freeze_existing(&self) {
        for t in self.conns.lock().unwrap().drain(..) {
            t.cancel();
        }
    }
}

#[tokio::test]
async fn an_update_while_connected_redials_a_dead_tunnel() {
    let r = TestRelay::start();
    let proxy = FreezingProxy::start(r.control).await;
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let mut cfg = r.client_cfg(&label, &leaf, now_unix() + 300);
    cfg.control_addr = proxy.addr.to_string();
    let h = start_with(cfg.clone(), test_router(), r.options());
    wait_connected(&h).await;
    let first = r.tunnel_id(&label).expect("a tunnel");

    // The link goes dead without a close: the client cannot tell by itself (no bytes, no FIN).
    proxy.freeze_existing();
    // The app wakes and hands over the same configuration.
    h.update(cfg);
    timeout(WAIT, async {
        while matches!(r.tunnel_id(&label), Some(id) if id == first) {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the dead tunnel was never replaced");
    wait_connected(&h).await;
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

#[tokio::test]
async fn an_update_while_connected_and_alive_keeps_the_tunnel() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let cfg = r.client_cfg(&label, &leaf, now_unix() + 300);
    let h = start_with(cfg.clone(), test_router(), r.options());
    wait_connected(&h).await;
    let first = r.tunnel_id(&label).expect("a tunnel");
    h.update(cfg);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(r.tunnel_id(&label), Some(first), "a live tunnel was replaced by a probe");
    assert_eq!(h.status(), RelayStatus::Connected);
    assert_eq!(hello(&r, &label).await.unwrap(), "hello");
    h.stop();
}

#[tokio::test]
async fn excess_streams_are_dropped_not_the_tunnel() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let mut options = r.options();
    options.max_streams = 2;
    let h = start_with(r.client_cfg(&label, &leaf, now_unix() + 300), test_router(), options);
    wait_connected(&h).await;
    let tunnel = r.tunnel_id(&label).expect("a tunnel");

    // Two finished handshakes hold both slots.
    let mut held = Vec::new();
    for _ in 0..2 {
        let tcp = TcpStream::connect(r.public).await.unwrap();
        let name = ServerName::try_from(host(&label)).unwrap();
        let tls = timeout(WAIT, TlsConnector::from(r.ca.client_config()).connect(name, tcp)).await.unwrap().unwrap();
        held.push(tls);
    }
    // A third is dropped.
    assert_eq!(r.served_cert(&label).await, None, "a connection past the limit was served");
    assert_eq!(h.status(), RelayStatus::Connected);
    assert_eq!(r.tunnel_id(&label), Some(tunnel), "the tunnel was dropped with the stream");

    // Once they close, connections are served again on the same tunnel.
    drop(held);
    timeout(WAIT, async {
        while hello(&r, &label).await.is_err() {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("the slots were never freed");
    assert_eq!(r.tunnel_id(&label), Some(tunnel));
    h.stop();
}

#[tokio::test]
async fn a_refused_ticket_becomes_ticket_expired_at_expiry() {
    let r = TestRelay::start();
    let label = random_label();
    let leaf = r.ca.leaf(&[&host(&label)]);
    let exp = now_unix() + 2;
    let mut cfg = r.client_cfg(&label, &leaf, exp);
    // Signed by a key the relay does not trust: `ERR ticket` before it expires.
    let stranger = SigningKey::from_bytes(&rand::random::<[u8; 32]>());
    cfg.ticket = encode_ticket(
        &Ticket { label: label.clone(), account_id: "a".into(), device_id: "d".into(), exp_unix: exp, gen: 0 },
        &stranger,
    );
    let h = start_with(cfg, test_router(), r.options());
    wait_status(&h, "Offline", |s| matches!(s, RelayStatus::Offline { .. })).await;
    wait_status(&h, "TicketExpired", |s| *s == RelayStatus::TicketExpired).await;
    h.stop();
}
