//! End-to-end routing tests: a relay on ephemeral ports, fake computers that hold tunnels and
//! terminate TLS for their label, and public clients that connect by name.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use ed25519_dalek::SigningKey;
use relay_proto::{encode_hello, encode_renew, encode_ticket, Ticket};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName};
use rustls::{ClientConfig, RootCertStore, ServerConfig};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::time::timeout;
use tokio_rustls::{TlsAcceptor, TlsConnector};
use whimbrel_relay::mux::{self, MuxHandle, MuxStream};
use whimbrel_relay::tap::Tap;
use whimbrel_relay::{control_tls_from_pem, Config, ConfigError, Listeners, Relay};

const DOMAIN: &str = "mcp.whimbrelapp.com";
const CONTROL_NAME: &str = "relay.whimbrelapp.com";
const WAIT: Duration = Duration::from_secs(5);

fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()
}

/// A test certificate authority that issues leaf certificates.
struct Ca {
    cert: rcgen::Certificate,
    key: rcgen::KeyPair,
}

struct Leaf {
    cert_pem: String,
    key_pem: String,
    der: CertificateDer<'static>,
    key_der: PrivateKeyDer<'static>,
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
        let params =
            rcgen::CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).unwrap();
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.signed_by(&key, &self.cert, &self.key).unwrap();
        Leaf {
            cert_pem: cert.pem(),
            key_pem: key.serialize_pem(),
            der: cert.der().clone(),
            key_der: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        }
    }

    fn client_config(&self) -> Arc<ClientConfig> {
        let mut roots = RootCertStore::empty();
        roots.add(self.cert.der().clone()).unwrap();
        Arc::new(
            ClientConfig::builder_with_provider(provider())
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_root_certificates(roots)
                .with_no_client_auth(),
        )
    }
}

fn server_config(leaf: &Leaf) -> Arc<ServerConfig> {
    Arc::new(
        ServerConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![leaf.der.clone()], leaf.key_der.clone_key())
            .unwrap(),
    )
}

struct TestRelay {
    relay: Arc<Relay>,
    public: SocketAddr,
    control: SocketAddr,
    ca: Arc<Ca>,
    signer: SigningKey,
    tap: Tap,
    /// Whether the relay expects a PROXY header on the control port too.
    proxy: bool,
}

async fn start_relay() -> TestRelay {
    start_relay_with(|_| {}).await
}

/// Like `start_relay`, with `tweak` applied to the settings first.
async fn start_relay_with(tweak: impl FnOnce(&mut Config)) -> TestRelay {
    let ca = Arc::new(Ca::new());
    let control_leaf = ca.leaf(&[CONTROL_NAME]);
    let signer = SigningKey::from_bytes(&rand::random::<[u8; 32]>());
    let tap = Tap::new();
    let cfg = Config {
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
        tap: Some(tap.clone()),
    };
    let mut cfg = cfg;
    tweak(&mut cfg);
    let proxy = cfg.proxy_protocol;
    let public = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let control = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (public_addr, control_addr) = (public.local_addr().unwrap(), control.local_addr().unwrap());
    let relay = Relay::new(cfg);
    tokio::spawn(relay.clone().serve(Listeners { public, control }));
    TestRelay { relay, public: public_addr, control: control_addr, ca, signer, tap, proxy }
}

fn random_label() -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    (0..12).map(|_| ALPHABET[rand::random::<usize>() % 32] as char).collect()
}

impl TestRelay {
    fn ticket(&self, label: &str, exp_unix: u64) -> String {
        self.ticket_gen(label, exp_unix, 0)
    }

    fn ticket_gen(&self, label: &str, exp_unix: u64, gen: u64) -> String {
        let t = Ticket {
            label: label.to_string(),
            account_id: "acct_test".into(),
            device_id: "dev_test".into(),
            exp_unix,
            gen,
        };
        encode_ticket(&t, &self.signer)
    }

    async fn control_tls(&self) -> tokio_rustls::client::TlsStream<TcpStream> {
        // With the PROXY setting on, every control connection needs a header; this one names a
        // fixed address. Tests that care about the address use `control_tls_from`.
        self.control_tls_from("198.51.100.1").await
    }

    async fn control_tls_from(&self, ip: &str) -> tokio_rustls::client::TlsStream<TcpStream> {
        let mut tcp = TcpStream::connect(self.control).await.unwrap();
        if self.proxy {
            tcp.write_all(&proxy_header(ip)).await.unwrap();
        }
        TlsConnector::from(self.ca.client_config())
            .connect(ServerName::try_from(CONTROL_NAME).unwrap(), tcp)
            .await
            .unwrap()
    }

    /// Connects a fake computer that answers public connections for `label` with `tag` followed
    /// by an echo of what it reads. Returns the relay's reply line and, on `OK`, the tunnel.
    async fn connect_mac(&self, label: &str, ticket: &str, tag: &'static [u8]) -> (String, Option<FakeMac>) {
        let mut tls = self.control_tls().await;
        tls.write_all(encode_hello(ticket).as_bytes()).await.unwrap();
        let reply = read_line(&mut tls).await;
        if reply != "OK\n" {
            return (reply, None);
        }
        let leaf = self.ca.leaf(&[&format!("{label}.{DOMAIN}")]);
        let acceptor = TlsAcceptor::from(server_config(&leaf));
        let (handle, mut inbound) = mux::spawn(tls, yamux::Mode::Client);
        tokio::spawn(async move {
            while let Some(stream) = inbound.recv().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(tls) = acceptor.accept(stream).await else { return };
                    let (mut r, mut w) = tokio::io::split(tls);
                    if w.write_all(tag).await.is_err() {
                        return;
                    }
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                    let _ = w.shutdown().await;
                });
            }
        });
        (reply, Some(FakeMac { handle }))
    }

    /// A public client: TLS to `<label>.<DOMAIN>` through the relay, writes `msg`, reads the
    /// computer's tag and the echo.
    async fn public_roundtrip(&self, label: &str, msg: &[u8], expect_len: usize) -> std::io::Result<Vec<u8>> {
        let tcp = TcpStream::connect(self.public).await?;
        let name = ServerName::try_from(format!("{label}.{DOMAIN}")).unwrap();
        let mut tls = timeout(WAIT, TlsConnector::from(self.ca.client_config()).connect(name, tcp))
            .await
            .map_err(|_| std::io::Error::other("handshake timed out"))??;
        tls.write_all(msg).await?;
        let mut buf = vec![0u8; expect_len];
        timeout(WAIT, tls.read_exact(&mut buf))
            .await
            .map_err(|_| std::io::Error::other("read timed out"))??;
        Ok(buf)
    }

    /// Like `public_roundtrip`, with `prefix` written first (a PROXY header) and the TLS
    /// session handed back so the caller can keep the connection open.
    async fn public_tls(
        &self,
        label: &str,
        prefix: &[u8],
        msg: &[u8],
        expect_len: usize,
    ) -> std::io::Result<tokio_rustls::client::TlsStream<TcpStream>> {
        let mut tcp = TcpStream::connect(self.public).await?;
        tcp.write_all(prefix).await?;
        let name = ServerName::try_from(format!("{label}.{DOMAIN}")).unwrap();
        let mut tls = timeout(WAIT, TlsConnector::from(self.ca.client_config()).connect(name, tcp))
            .await
            .map_err(|_| std::io::Error::other("handshake timed out"))??;
        tls.write_all(msg).await?;
        let mut buf = vec![0u8; expect_len];
        timeout(WAIT, tls.read_exact(&mut buf))
            .await
            .map_err(|_| std::io::Error::other("read timed out"))??;
        Ok(tls)
    }

    /// Sends a real ClientHello for `<label>.<DOMAIN>` and returns how many bytes came back
    /// before the relay closed the connection (a reset counts as closed).
    async fn public_bytes_back(&self, label: &str) -> usize {
        let name = ServerName::try_from(format!("{label}.{DOMAIN}")).unwrap();
        let hello = client_hello_bytes(self.ca.client_config(), name);
        let mut tcp = TcpStream::connect(self.public).await.unwrap();
        tcp.write_all(&hello).await.unwrap();
        let mut got = Vec::new();
        match timeout(WAIT, tcp.read_to_end(&mut got)).await {
            Ok(_) => got.len(),
            Err(_) => panic!("the relay kept the connection open"),
        }
    }
}

struct FakeMac {
    handle: MuxHandle,
}

impl FakeMac {
    async fn open_control(&self) -> MuxStream {
        self.handle.open().await.unwrap()
    }

    async fn wait_closed(&self, within: Duration) -> bool {
        timeout(within, self.handle.closed()).await.is_ok()
    }
}

fn client_hello_bytes(cfg: Arc<ClientConfig>, name: ServerName<'static>) -> Vec<u8> {
    let mut conn = rustls::ClientConnection::new(cfg, name).unwrap();
    let mut out = Vec::new();
    while conn.wants_write() {
        conn.write_tls(&mut out).unwrap();
    }
    out
}

async fn read_line<R: AsyncRead + Unpin>(r: &mut R) -> String {
    let mut line = Vec::new();
    let mut b = [0u8; 1];
    loop {
        match timeout(WAIT, r.read(&mut b)).await.expect("line timed out") {
            Ok(0) | Err(_) => break,
            Ok(_) => {
                line.push(b[0]);
                if b[0] == b'\n' {
                    break;
                }
            }
        }
    }
    String::from_utf8(line).unwrap()
}

async fn is_closed_by_peer<S: AsyncRead + Unpin>(s: &mut S) -> bool {
    let mut b = [0u8; 1];
    matches!(timeout(WAIT, s.read(&mut b)).await, Ok(Ok(0)) | Ok(Err(_)))
}

#[tokio::test]
async fn a_public_connection_reaches_the_tunnel_for_its_label() {
    let r = start_relay().await;
    let label = random_label();
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    assert_eq!(reply, "OK\n");
    let _mac = mac.unwrap();
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Aping");
    // A second connection to the same label works too.
    assert_eq!(r.public_roundtrip(&label, b"pong", 5).await.unwrap(), b"Apong");
}

#[tokio::test]
async fn an_unknown_label_is_closed() {
    let r = start_relay().await;
    let label = random_label();
    let (_, _mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    assert_eq!(r.public_bytes_back(&random_label()).await, 0);
}

#[tokio::test]
async fn a_name_outside_the_relay_domain_or_with_a_bad_label_is_closed() {
    let r = start_relay().await;
    let label = random_label();
    let (_, _mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    for name in [
        format!("{label}.example.com"),
        format!("{label}.evil{DOMAIN}"),
        format!("x.{label}.{DOMAIN}"),
        format!("{}.{DOMAIN}", &label[..11]),
        format!("{}1.{DOMAIN}", &label[..11]),
        DOMAIN.to_string(),
    ] {
        let sni = ServerName::try_from(name.clone()).unwrap();
        let hello = client_hello_bytes(r.ca.client_config(), sni);
        let mut tcp = TcpStream::connect(r.public).await.unwrap();
        tcp.write_all(&hello).await.unwrap();
        let mut got = Vec::new();
        let n = match timeout(WAIT, tcp.read_to_end(&mut got)).await {
            Ok(_) => got.len(),
            Err(_) => panic!("{name}: kept open"),
        };
        assert_eq!(n, 0, "{name}");
    }
    // Garbage instead of a ClientHello is closed too.
    let mut tcp = TcpStream::connect(r.public).await.unwrap();
    tcp.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n").await.unwrap();
    assert!(is_closed_by_peer(&mut tcp).await);
}

#[tokio::test]
async fn a_new_tunnel_replaces_the_old_one() {
    let r = start_relay().await;
    let label = random_label();
    let (_, a) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    let a = a.unwrap();
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Aping");
    let (reply, b) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"B").await;
    assert_eq!(reply, "OK\n");
    let b = b.unwrap();
    assert!(a.wait_closed(WAIT).await, "A's control connection stays open");
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Bping");
    // A closing must not evict B.
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(r.public_roundtrip(&label, b"pong", 5).await.unwrap(), b"Bpong");
    assert!(!b.handle.is_closed());
}

#[tokio::test]
async fn a_bad_ticket_gets_err() {
    let r = start_relay().await;
    let label = random_label();
    let other = SigningKey::from_bytes(&[9u8; 32]);
    let forged = encode_ticket(
        &Ticket { label: label.clone(), account_id: "a".into(), device_id: "d".into(), exp_unix: now_unix() + 300, gen: 0 },
        &other,
    );
    let expired = r.ticket(&label, now_unix() - 1);
    for ticket in [forged, expired, "not-a-ticket".to_string()] {
        let mut tls = r.control_tls().await;
        tls.write_all(encode_hello(&ticket).as_bytes()).await.unwrap();
        assert_eq!(read_line(&mut tls).await, "ERR ticket\n");
        assert!(is_closed_by_peer(&mut tls).await);
    }
    // A line that is not a hello at all.
    let mut tls = r.control_tls().await;
    tls.write_all(b"HELLO there\n").await.unwrap();
    assert_eq!(read_line(&mut tls).await, "ERR protocol\n");
    assert!(is_closed_by_peer(&mut tls).await);
    // Nothing was registered.
    assert!(r.relay.registry().get(&label).is_none());
}

#[tokio::test]
async fn renewing_over_the_control_connection_extends_the_tunnel() {
    let r = start_relay().await;
    let label = random_label();
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 2), b"A").await;
    assert_eq!(reply, "OK\n");
    let mac = mac.unwrap();
    let mut control = mac.open_control().await;
    control.write_all(encode_renew(&r.ticket(&label, now_unix() + 60)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut control).await, "OK\n");
    // Past the first ticket's expiry, the tunnel still routes.
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!mac.handle.is_closed());
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Aping");
    // A ticket for another label is refused and the tunnel closes.
    let other = random_label();
    control.write_all(encode_renew(&r.ticket(&other, now_unix() + 60)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut control).await, "ERR label\n");
    assert!(mac.wait_closed(WAIT).await);
    assert!(r.relay.registry().get(&label).is_none());
    assert_eq!(r.public_bytes_back(&label).await, 0);
}

#[tokio::test]
async fn a_bad_renewal_ticket_closes_the_tunnel() {
    let r = start_relay().await;
    let label = random_label();
    let (_, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    let mac = mac.unwrap();
    let mut control = mac.open_control().await;
    control.write_all(b"RENEW not.valid\n").await.unwrap();
    assert_eq!(read_line(&mut control).await, "ERR ticket\n");
    assert!(mac.wait_closed(WAIT).await);
    assert!(r.relay.registry().get(&label).is_none());
}

#[tokio::test]
async fn the_tunnel_closes_when_its_ticket_expires() {
    let r = start_relay().await;
    let label = random_label();
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 2), b"A").await;
    assert_eq!(reply, "OK\n");
    let mac = mac.unwrap();
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Aping");
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(mac.wait_closed(Duration::from_secs(1)).await, "the control connection is still open");
    assert!(r.relay.registry().get(&label).is_none());
    assert_eq!(r.public_bytes_back(&label).await, 0);
}

fn proxy_header(ip: &str) -> Vec<u8> {
    whimbrel_relay::proxy::encode_proxy_v2(format!("{ip}:40000").parse().unwrap())
}

async fn online(r: &TestRelay) -> String {
    let label = random_label();
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
    assert_eq!(reply, "OK\n");
    std::mem::forget(mac); // keep the fake computer's tunnel up for the test's life
    label
}

#[tokio::test]
async fn the_source_ip_comes_from_the_proxy_header() {
    let r = start_relay_with(|c| {
        c.proxy_protocol = true;
        c.limits.new_conns_per_ip_per_min = 2;
    })
    .await;
    let label = online(&r).await;
    let a = proxy_header("203.0.113.5");
    // Every connection comes from 127.0.0.1; only the header tells them apart.
    for _ in 0..2 {
        r.public_tls(&label, &a, b"ping", 5).await.unwrap();
    }
    assert!(r.public_tls(&label, &a, b"ping", 5).await.is_err(), "third from the same header address");
    r.public_tls(&label, &proxy_header("203.0.113.6"), b"ping", 5).await.unwrap();
}

#[tokio::test]
async fn a_missing_proxy_header_is_closed_when_required() {
    let r = start_relay_with(|c| c.proxy_protocol = true).await;
    let label = online(&r).await;
    assert_eq!(r.public_bytes_back(&label).await, 0);
    // With the header it works.
    r.public_tls(&label, &proxy_header("203.0.113.5"), b"ping", 5).await.unwrap();
}

#[tokio::test]
async fn without_the_setting_the_peer_address_is_used_and_no_header_is_read() {
    let r = start_relay_with(|c| c.limits.new_conns_per_ip_per_min = 2).await;
    let label = online(&r).await;
    for _ in 0..2 {
        r.public_tls(&label, b"", b"ping", 5).await.unwrap();
    }
    assert!(r.public_tls(&label, b"", b"ping", 5).await.is_err());
}

#[tokio::test]
async fn a_far_future_ticket_is_refused() {
    let r = start_relay().await;
    let label = random_label();
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 3600 + 300 + 60), b"A").await;
    assert_eq!(reply, "ERR ticket\n");
    assert!(mac.is_none() && r.relay.registry().get(&label).is_none());
    // The longest allowed ticket is fine, and a far-future renewal closes the tunnel.
    let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 3600 + 290), b"A").await;
    assert_eq!(reply, "OK\n");
    let mac = mac.unwrap();
    let mut control = mac.open_control().await;
    control.write_all(encode_renew(&r.ticket(&label, now_unix() + 86_400)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut control).await, "ERR ticket\n");
    assert!(mac.wait_closed(WAIT).await);
}

#[tokio::test]
async fn an_idle_spliced_connection_is_closed() {
    let r = start_relay_with(|c| c.idle_timeout = Duration::from_millis(400)).await;
    let label = online(&r).await;
    let mut tls = r.public_tls(&label, b"", b"ping", 5).await.unwrap();
    let started = std::time::Instant::now();
    assert!(is_closed_by_peer(&mut tls).await, "the idle connection stayed open");
    assert!(started.elapsed() >= Duration::from_millis(300), "closed too early: {:?}", started.elapsed());
    // Traffic keeps a connection alive past the idle time.
    let mut tls = r.public_tls(&label, b"", b"x", 2).await.unwrap();
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(150)).await;
        tls.write_all(b"y").await.unwrap();
        let mut b = [0u8; 1];
        timeout(WAIT, tls.read_exact(&mut b)).await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn a_closed_public_connection_frees_the_labels_open_slot() {
    let r = start_relay_with(|c| c.limits.open_conns_per_label = 1).await;
    let label = online(&r).await;
    let first = r.public_tls(&label, b"", b"ping", 5).await.unwrap();
    assert!(r.public_tls(&label, b"", b"ping", 5).await.is_err(), "a second open connection");
    drop(first);
    timeout(WAIT, async {
        loop {
            if r.public_tls(&label, b"", b"ping", 5).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the slot was never freed");
}

#[tokio::test]
async fn over_the_byte_limit_new_connections_close() {
    let r = start_relay_with(|c| c.limits.bytes_per_label_per_min = 2000).await;
    let label = online(&r).await;
    let msg = vec![b'z'; 3000];
    let _first = r.public_tls(&label, b"", &msg, 3001).await.unwrap();
    assert_eq!(r.public_bytes_back(&label).await, 0, "a new connection past the byte limit");
    // Another label is not affected.
    let other = online(&r).await;
    r.public_tls(&other, b"", b"ping", 5).await.unwrap();
}

#[tokio::test]
async fn the_global_caps_close_extra_connections_at_once() {
    let r = start_relay_with(|c| {
        c.max_public_conns = 1;
        c.max_control_conns = 1;
    })
    .await;
    let label = online(&r).await; // takes the one control slot
    // A second control connection is closed before TLS starts.
    let mut extra = TcpStream::connect(r.control).await.unwrap();
    assert!(is_closed_by_peer(&mut extra).await);
    // One public connection holds the one public slot; the next is closed with no bytes.
    let first = r.public_tls(&label, b"", b"ping", 5).await.unwrap();
    assert_eq!(r.public_bytes_back(&label).await, 0);
    drop(first);
    timeout(WAIT, async {
        loop {
            if r.public_tls(&label, b"", b"ping", 5).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the public slot was never freed");
}

#[tokio::test]
async fn one_ip_cannot_hold_more_than_64_public_connections() {
    // The per-address cap is configurable; the default is 64.
    assert_eq!(whimbrel_relay::config::DEFAULT_MAX_PUBLIC_CONNS_PER_IP, 64);
    let r = start_relay_with(|c| c.max_public_conns_per_ip = 2).await;
    let label = online(&r).await;
    // Two connections that stall before their hello hold the address's slots.
    let _a = TcpStream::connect(r.public).await.unwrap();
    let _b = TcpStream::connect(r.public).await.unwrap();
    timeout(WAIT, async {
        loop {
            // The third from 127.0.0.1 is closed with no bytes.
            let mut c = TcpStream::connect(r.public).await.unwrap();
            let mut b = [0u8; 1];
            if let Ok(Ok(0) | Err(_)) = timeout(Duration::from_millis(200), c.read(&mut b)).await {
                return;
            }
        }
    })
    .await
    .expect("a third connection from one address was kept");
    // Another source address (by header) is not affected.
    let r2 = start_relay_with(|c| {
        c.proxy_protocol = true;
        c.max_public_conns_per_ip = 1;
    })
    .await;
    let label2 = online(&r2).await;
    let _held = r2.public_tls(&label2, &proxy_header("203.0.113.5"), b"ping", 5).await.unwrap();
    assert!(r2.public_tls(&label2, &proxy_header("203.0.113.5"), b"ping", 5).await.is_err());
    r2.public_tls(&label2, &proxy_header("203.0.113.6"), b"ping", 5).await.unwrap();
    let _ = label;
}

#[tokio::test]
async fn one_ip_cannot_hold_more_than_16_unauthenticated_control_connections() {
    assert_eq!(whimbrel_relay::config::DEFAULT_MAX_UNAUTH_CONTROL_CONNS_PER_IP, 16);
    let r = start_relay_with(|c| c.max_unauth_control_conns_per_ip = 2).await;
    let _a = TcpStream::connect(r.control).await.unwrap();
    let _b = TcpStream::connect(r.control).await.unwrap();
    timeout(WAIT, async {
        loop {
            let mut c = TcpStream::connect(r.control).await.unwrap();
            let mut b = [0u8; 1];
            if let Ok(Ok(0) | Err(_)) = timeout(Duration::from_millis(200), c.read(&mut b)).await {
                return;
            }
        }
    })
    .await
    .expect("a third unauthenticated control connection was kept");
    // Authenticated tunnels do not count: with both stalled ones gone, several can connect.
    drop((_a, _b));
    tokio::time::sleep(Duration::from_millis(300)).await;
    for _ in 0..4 {
        let label = random_label();
        let (reply, mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"A").await;
        assert_eq!(reply, "OK\n");
        std::mem::forget(mac);
    }
}

#[tokio::test]
async fn control_connections_are_counted_per_header_address_when_the_proxy_setting_is_on() {
    let r = start_relay_with(|c| {
        c.proxy_protocol = true;
        c.max_unauth_control_conns_per_ip = 2;
    })
    .await;
    // Every connection comes from 127.0.0.1; only the header tells them apart.
    let mut held = Vec::new();
    for _ in 0..2 {
        let mut c = TcpStream::connect(r.control).await.unwrap();
        c.write_all(&proxy_header("203.0.113.5")).await.unwrap();
        held.push(c);
    }
    // A third from the same header address is refused (closed without a byte).
    let mut third = TcpStream::connect(r.control).await.unwrap();
    third.write_all(&proxy_header("203.0.113.5")).await.unwrap();
    let mut b = [0u8; 1];
    assert!(matches!(timeout(WAIT, third.read(&mut b)).await, Ok(Ok(0) | Err(_))), "third was kept");
    // Another header address has its own bucket and gets through to authenticate.
    let label = random_label();
    let mut tls = r.control_tls_from("203.0.113.6").await;
    tls.write_all(encode_hello(&r.ticket(&label, now_unix() + 300)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut tls).await, "OK\n");
    drop(held);
}

#[tokio::test]
async fn a_control_connection_without_a_proxy_header_is_refused_when_required() {
    let r = start_relay_with(|c| c.proxy_protocol = true).await;
    let tcp = TcpStream::connect(r.control).await.unwrap();
    let tls = timeout(
        WAIT,
        TlsConnector::from(r.ca.client_config()).connect(ServerName::try_from(CONTROL_NAME).unwrap(), tcp),
    )
    .await;
    assert!(!matches!(tls, Ok(Ok(_))), "the TLS handshake went through without a header");
    // With the header it works.
    let label = random_label();
    let mut tls = r.control_tls_from("203.0.113.5").await;
    tls.write_all(encode_hello(&r.ticket(&label, now_unix() + 300)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut tls).await, "OK\n");
}

#[tokio::test]
async fn the_relay_never_sees_plaintext() {
    let r = start_relay().await;
    let label = random_label();
    let (_, _mac) = r.connect_mac(&label, &r.ticket(&label, now_unix() + 300), b"TAG-FROM-THE-COMPUTER").await;
    let secret = b"Bearer secret-access-token-0123456789 tools/call";
    let back = r.public_roundtrip(&label, secret, 21 + secret.len()).await.unwrap();
    assert_eq!(&back[21..], secret);
    let seen = r.tap.bytes();
    // The tap really saw this connection: the ClientHello's server name is plaintext.
    assert!(contains(&seen, format!("{label}.{DOMAIN}").as_bytes()), "the tap saw nothing");
    assert!(seen.len() > secret.len());
    assert!(!contains(&seen, secret), "the relay forwarded plaintext");
    assert!(!contains(&seen, b"secret-access-token"));
    assert!(!contains(&seen, b"TAG-FROM-THE-COMPUTER"));
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

// ---- Config ----

struct TempDir(std::path::PathBuf);

impl TempDir {
    fn new() -> TempDir {
        let p = std::env::temp_dir().join(format!("whimbrel-relay-test-{}-{}", std::process::id(), rand::random::<u64>()));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn config_for(dir: &TempDir, leaf: &Leaf, key: &SigningKey) -> Result<Config, ConfigError> {
    let cert = dir.0.join("cert.pem");
    let keyf = dir.0.join("key.pem");
    std::fs::write(&cert, &leaf.cert_pem).unwrap();
    std::fs::write(&keyf, &leaf.key_pem).unwrap();
    let vars: std::collections::HashMap<&str, String> = [
        ("RELAY_TICKET_PUBLIC_KEY", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, key.verifying_key().as_bytes())),
        ("RELAY_CONTROL_CERT", cert.to_string_lossy().into_owned()),
        ("RELAY_CONTROL_KEY", keyf.to_string_lossy().into_owned()),
    ]
    .into_iter()
    .collect();
    Config::from_lookup(|k| vars.get(k).cloned())
}

#[test]
fn the_relay_holds_no_certificate_for_label_names() {
    let ca = Ca::new();
    let dir = TempDir::new();
    let key = SigningKey::from_bytes(&[3u8; 32]);
    for names in [
        vec!["*.mcp.whimbrelapp.com"],
        vec!["abcdefghij23.mcp.whimbrelapp.com"],
        vec!["mcp.whimbrelapp.com"],
        vec!["relay.whimbrelapp.com", "*.MCP.whimbrelapp.com"],
        vec!["relay.whimbrelapp.com", "deep.abcdefghij23.mcp.whimbrelapp.com"],
        vec!["*.whimbrelapp.com"],
    ] {
        let leaf = ca.leaf(&names);
        match config_for(&dir, &leaf, &key) {
            Err(ConfigError::LabelCertificate(_)) => {}
            Err(e) => panic!("{names:?}: wrong error {e}"),
            Ok(_) => panic!("{names:?}: a certificate that covers label names was accepted"),
        }
    }
    let ok = config_for(&dir, &ca.leaf(&["relay.whimbrelapp.com"]), &key).unwrap();
    assert_eq!(ok.domain, DOMAIN);
    assert_eq!(ok.public_addr, "0.0.0.0:443".parse().unwrap());
    assert_eq!(ok.control_addr, "0.0.0.0:8443".parse().unwrap());
    assert_eq!(ok.ticket_key, key.verifying_key());
}

#[test]
fn the_config_needs_its_settings() {
    let ca = Ca::new();
    let dir = TempDir::new();
    let key = SigningKey::from_bytes(&[3u8; 32]);
    let leaf = ca.leaf(&["relay.whimbrelapp.com"]);
    assert!(config_for(&dir, &leaf, &key).is_ok());
    assert!(matches!(Config::from_lookup(|_| None), Err(ConfigError::Missing(_))));
    let bad_key = |k: &str| match k {
        "RELAY_TICKET_PUBLIC_KEY" => Some("AAAA".to_string()),
        _ => None,
    };
    assert!(Config::from_lookup(bad_key).is_err());
}

#[tokio::test]
async fn a_lower_generation_ticket_cannot_take_over_the_label() {
    let r = start_relay().await;
    let label = random_label();
    // The new computer holds the label with generation 2.
    let (reply, new) = r.connect_mac(&label, &r.ticket_gen(&label, now_unix() + 300, 2), b"N").await;
    assert_eq!(reply, "OK\n");
    let new = new.unwrap();
    // The old computer's ticket (generation 1, still unexpired) is refused and does not replace it.
    let (reply, old) = r.connect_mac(&label, &r.ticket_gen(&label, now_unix() + 300, 1), b"O").await;
    assert_eq!(reply, "ERR stale\n");
    assert!(old.is_none());
    assert!(!new.handle.is_closed());
    assert_eq!(r.public_roundtrip(&label, b"ping", 5).await.unwrap(), b"Nping");
    // A renewal with a lower generation is refused and closes the tunnel.
    let mut control = new.open_control().await;
    control.write_all(encode_renew(&r.ticket_gen(&label, now_unix() + 60, 1)).as_bytes()).await.unwrap();
    assert_eq!(read_line(&mut control).await, "ERR stale\n");
    assert!(new.wait_closed(WAIT).await);
    // A higher generation replaces the live tunnel, as before.
    let (_, a) = r.connect_mac(&label, &r.ticket_gen(&label, now_unix() + 300, 3), b"A").await;
    let a = a.unwrap();
    let (reply, b) = r.connect_mac(&label, &r.ticket_gen(&label, now_unix() + 300, 4), b"B").await;
    assert_eq!(reply, "OK\n");
    assert!(b.is_some());
    assert!(a.wait_closed(WAIT).await);
}

/// H1: a computer that pipelines renewals and never reads the replies fills the control
/// stream's send window (about 87,000 `OK` replies). The relay must still close the tunnel by the
/// time the ticket expires. The ticket lives long enough for the window to fill in a debug build
/// (about 25 s here). The renewal limit is lifted so this test reaches the full window; the limit
/// has its own test below.
#[tokio::test]
async fn a_renewal_flood_that_is_never_read_cannot_outlast_the_ticket() {
    let r = start_relay_with(|c| c.limits.renewals_per_tunnel_per_min = u32::MAX).await;
    let label = random_label();
    let life = 45;
    let ticket = r.ticket(&label, now_unix() + life);
    let (reply, mac) = r.connect_mac(&label, &ticket, b"A").await;
    assert_eq!(reply, "OK\n");
    let mac = mac.unwrap();
    let control = mac.open_control().await;
    // The read half is kept alive and never read, so the relay's replies pile up unread.
    let (_unread, mut w) = tokio::io::split(control);
    let line = encode_renew(&ticket);
    let flood = tokio::spawn(async move { while w.write_all(line.as_bytes()).await.is_ok() {} });
    // Expiry plus a margin for the one-second clock and the close.
    let closed = mac.wait_closed(Duration::from_secs(life + 5)).await;
    flood.abort();
    assert!(closed, "the tunnel outlived its ticket");
    assert!(r.relay.registry().get(&label).is_none());
}

#[tokio::test]
async fn a_burst_of_renewals_past_the_limit_closes_the_tunnel() {
    let r = start_relay().await;
    let label = random_label();
    let ticket = r.ticket(&label, now_unix() + 300);
    let (reply, mac) = r.connect_mac(&label, &ticket, b"A").await;
    assert_eq!(reply, "OK\n");
    let mac = mac.unwrap();
    let mut control = mac.open_control().await;
    // Up to the limit, each renewal is answered.
    let limit = whimbrel_relay::limits::Limits::default().renewals_per_tunnel_per_min;
    for _ in 0..limit {
        control.write_all(encode_renew(&ticket).as_bytes()).await.unwrap();
        assert_eq!(read_line(&mut control).await, "OK\n");
    }
    // One more in the same minute closes the tunnel without a reply.
    control.write_all(encode_renew(&ticket).as_bytes()).await.unwrap();
    assert!(mac.wait_closed(WAIT).await);
    assert!(r.relay.registry().get(&label).is_none());
}
