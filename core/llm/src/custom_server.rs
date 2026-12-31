//! The user's own OpenAI-compatible server: its address, where that address is, and the
//! connection to it.
//!
//! Where a server is decides what it may receive (`crate::limited_use`) and whether it counts
//! as leaving this computer (`crate::is_hosted`), so the answer has to be about the machine the
//! request really reaches:
//!
//! - "This computer" is read from the address text alone (`localhost` or a loopback address),
//!   and `localhost` always connects to loopback, whatever a lookup would say.
//! - A name is looked up, and it counts as private only when every address it has is private.
//!   How a name ends (`.local`, `.ts.net`) proves nothing.
//! - The connection goes to the addresses that were checked: no second lookup, no redirect, no
//!   proxy. A name that was private and then looks up as public is refused, so a prompt built
//!   for a private server never leaves for a public one.
//!
//! What this can't see: a private address that itself forwards elsewhere (a reverse proxy, a
//! router rule). 100.64.0.0/10 is Tailscale's range and also some internet providers' own.

use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use crate::{LlmError, Provider};

/// Where a server is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HostScope {
    ThisComputer,
    /// A private LAN address or a Tailscale address.
    PrivateNetwork,
    Public,
}

/// Why an address can't be used. `code` is stable, for a shell to word.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressProblem {
    /// Not an http or https address of a server.
    Invalid,
    /// A user name or password in the address.
    HasCredentials,
    /// A public address without https.
    NeedsHttps,
    /// The name has no address right now.
    NotFound,
    /// The name was on the private network and now has a public address.
    BecamePublic,
}

impl AddressProblem {
    pub fn code(self) -> &'static str {
        match self {
            AddressProblem::Invalid => "invalid",
            AddressProblem::HasCredentials => "has_credentials",
            AddressProblem::NeedsHttps => "needs_https",
            AddressProblem::NotFound => "not_found",
            AddressProblem::BecamePublic => "became_public",
        }
    }
}

impl From<AddressProblem> for LlmError {
    fn from(p: AddressProblem) -> Self {
        let text = match p {
            AddressProblem::Invalid => "the custom server's address is not valid",
            AddressProblem::HasCredentials => "the custom server's address holds a user name or password",
            AddressProblem::NeedsHttps => "a custom server on the internet needs an https address",
            AddressProblem::NotFound => "the custom server's name could not be found",
            AddressProblem::BecamePublic => "the custom server's name moved from a private address to a public one",
        };
        LlmError::Network(text.into())
    }
}

static LAN_SERVER_IS_LOCAL: AtomicBool = AtomicBool::new(true);

/// The user's switch, on until they turn it off: whether a server on their private network or
/// Tailscale counts as local, which Local-only mode and excluded clients allow.
pub fn set_lan_server_is_local(on: bool) {
    LAN_SERVER_IS_LOCAL.store(on, Ordering::Relaxed);
}

fn system_lookup(host: &str) -> Vec<IpAddr> {
    (host, 0).to_socket_addrs().map(|addrs| addrs.map(|a| a.ip()).collect()).unwrap_or_default()
}

/// `None` for an address no server can have (unspecified, multicast, broadcast).
fn ip_scope(ip: IpAddr) -> Option<HostScope> {
    let ip = ip.to_canonical();
    if ip.is_unspecified() || ip.is_multicast() || ip == IpAddr::V4(Ipv4Addr::BROADCAST) {
        return None;
    }
    if ip.is_loopback() {
        return Some(HostScope::ThisComputer);
    }
    let private = match ip {
        IpAddr::V4(v4) => {
            let [a, b, ..] = v4.octets();
            // Tailscale: 100.64.0.0/10.
            v4.is_private() || v4.is_link_local() || (a == 100 && b & 0xc0 == 0x40)
        }
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // fc00::/7 (Tailscale's fd7a:115c:a1e0::/48 is inside it), and link-local fe80::/10.
            first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    };
    Some(if private { HostScope::PrivateNetwork } else { HostScope::Public })
}

/// A server address that parsed. It holds no key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CustomServer {
    /// Without the trailing `/v1`, which every request adds.
    base_url: String,
    /// As it is in the URL, but an IPv6 address has no brackets.
    host: String,
    port: u16,
    https: bool,
}

impl CustomServer {
    /// Reads what the user typed: `http://localhost:8080`, `192.168.1.5:8000/v1`,
    /// `https://models.example.com/api/v1`. Makes no lookup, so a public name without https is
    /// found out later, by [`CustomServer::locate`].
    pub fn parse(address: &str) -> Result<Self, AddressProblem> {
        let address = address.trim();
        let with_scheme = if address.contains("://") { address.to_string() } else { format!("http://{address}") };
        let url = reqwest::Url::parse(&with_scheme).map_err(|_| AddressProblem::Invalid)?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(AddressProblem::Invalid);
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err(AddressProblem::HasCredentials);
        }
        if url.query().is_some() || url.fragment().is_some() {
            return Err(AddressProblem::Invalid);
        }
        let host = url.host_str().ok_or(AddressProblem::Invalid)?.trim_start_matches('[').trim_end_matches(']').to_string();
        let port = url.port_or_known_default().ok_or(AddressProblem::Invalid)?;
        let mut path = url.path().trim_end_matches('/');
        for suffix in ["/chat/completions", "/v1"] {
            path = path.strip_suffix(suffix).unwrap_or(path).trim_end_matches('/');
        }
        let server = CustomServer {
            base_url: format!("{}{path}", url.origin().ascii_serialization()),
            host,
            port,
            https: url.scheme() == "https",
        };
        if let Some(ip) = server.ip() {
            let scope = ip_scope(ip).ok_or(AddressProblem::Invalid)?;
            server.check_https(scope)?;
        }
        Ok(server)
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    fn ip(&self) -> Option<IpAddr> {
        self.host.parse().ok()
    }

    fn is_localhost(&self) -> bool {
        let host = self.host.trim_end_matches('.').to_ascii_lowercase();
        host == "localhost" || host.ends_with(".localhost")
    }

    /// Whether the address itself says "this computer". No lookup.
    pub fn is_this_computer(&self) -> bool {
        self.is_localhost() || self.ip().and_then(ip_scope) == Some(HostScope::ThisComputer)
    }

    /// Which provider a request for `model` on this server counts as. Local
    /// ([`Provider::CustomLocal`]) is this computer, or, unless the user turned it off
    /// ([`set_lan_server_is_local`]), a server on their private network or Tailscale; never a model
    /// Ollama runs in its cloud. Looks a name up (blocking) when the network counts.
    pub fn provider_for(&self, model: &str) -> Provider {
        self.provider_with(model, LAN_SERVER_IS_LOCAL.load(Ordering::Relaxed), system_lookup)
    }

    /// Whether [`CustomServer::provider_for`] would look a name up, which blocks: a screen that
    /// may not wait checks this first.
    pub fn needs_lookup(&self, model: &str) -> bool {
        LAN_SERVER_IS_LOCAL.load(Ordering::Relaxed)
            && !crate::is_ollama_cloud_model(model)
            && !self.is_this_computer()
            && self.ip().is_none()
    }

    fn provider_with(&self, model: &str, lan_is_local: bool, lookup: impl FnOnce(&str) -> Vec<IpAddr>) -> Provider {
        let local = !crate::is_ollama_cloud_model(model)
            && (self.is_this_computer()
                || (lan_is_local && self.locate_with(lookup).is_ok_and(|l| l.scope != HostScope::Public)));
        if local {
            Provider::CustomLocal
        } else {
            Provider::Custom
        }
    }

    fn check_https(&self, scope: HostScope) -> Result<(), AddressProblem> {
        if scope == HostScope::Public && !self.https {
            return Err(AddressProblem::NeedsHttps);
        }
        Ok(())
    }

    /// Where the server is, and the addresses a connection may use. Looks a name up (blocking).
    pub fn locate(&self) -> Result<Located, AddressProblem> {
        self.locate_with(system_lookup)
    }

    fn locate_with(&self, lookup: impl FnOnce(&str) -> Vec<IpAddr>) -> Result<Located, AddressProblem> {
        let (scope, ips) = if self.is_localhost() {
            (HostScope::ThisComputer, vec![IpAddr::V4(Ipv4Addr::LOCALHOST), IpAddr::V6(Ipv6Addr::LOCALHOST)])
        } else if let Some(ip) = self.ip() {
            (ip_scope(ip).ok_or(AddressProblem::Invalid)?, vec![ip])
        } else {
            look_up(&self.host, Instant::now(), lookup)?
        };
        self.check_https(scope)?;
        Ok(Located { scope, addrs: ips.into_iter().map(|ip| SocketAddr::new(ip, self.port)).collect() })
    }

    /// Whether the server is this computer or on a private network. False when that can't be
    /// told. Looks a name up (blocking).
    pub fn is_private(&self) -> bool {
        self.locate().is_ok_and(|l| l.scope != HostScope::Public)
    }

    /// A blocking client that connects only to the checked addresses.
    pub fn agent(&self, connect: Duration, read: Duration) -> Result<ureq::Agent, LlmError> {
        let addrs = self.locate()?.addrs;
        Ok(ureq::AgentBuilder::new()
            .timeout_connect(connect)
            .timeout_read(read)
            .redirects(0)
            .try_proxy_from_env(false)
            .resolver(move |_: &str| Ok(addrs.clone()))
            .build())
    }

    /// The streaming counterpart of [`CustomServer::agent`].
    pub(crate) async fn http(&self) -> Result<reqwest::Client, LlmError> {
        let server = self.clone();
        let located = tokio::task::spawn_blocking(move || server.locate())
            .await
            .map_err(|e| LlmError::Network(e.to_string()))??;
        reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .connect_timeout(Duration::from_secs(10))
            .resolve_to_addrs(&self.host, &located.addrs)
            .build()
            .map_err(|e| LlmError::Network(e.to_string()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub scope: HostScope,
    pub addrs: Vec<SocketAddr>,
}

/// How long one lookup of a name stands in for the next.
const LOOKUP_FRESH: Duration = Duration::from_secs(60);
/// How long after a name was private a public answer for it is refused: far longer than the gap
/// between building a prompt and sending it.
const PRIVATE_MEMORY: Duration = Duration::from_secs(60 * 60);

struct Lookup {
    at: Instant,
    ips: Vec<IpAddr>,
    last_private: Option<Instant>,
}

static LOOKUPS: LazyLock<Mutex<HashMap<String, Lookup>>> = LazyLock::new(Default::default);

/// The scope of a name with `ips`. A name is never "this computer" (that is read from the
/// address text), so a name for a loopback address counts as the private network.
fn name_scope(ips: &[IpAddr]) -> Option<HostScope> {
    let scopes: Option<Vec<HostScope>> = ips.iter().map(|ip| ip_scope(*ip)).collect();
    let scopes = scopes.filter(|s| !s.is_empty())?;
    Some(if scopes.contains(&HostScope::Public) { HostScope::Public } else { HostScope::PrivateNetwork })
}

fn look_up(host: &str, now: Instant, lookup: impl FnOnce(&str) -> Vec<IpAddr>) -> Result<(HostScope, Vec<IpAddr>), AddressProblem> {
    let key = host.trim_end_matches('.').to_ascii_lowercase();
    let lookups = || LOOKUPS.lock().unwrap_or_else(|e| e.into_inner());
    let cached = lookups()
        .get(&key)
        .filter(|l| now.saturating_duration_since(l.at) < LOOKUP_FRESH)
        .map(|l| l.ips.clone());
    let fresh = cached.is_none();
    // Not under the lock: a lookup can take seconds.
    let ips = cached.unwrap_or_else(|| lookup(host));
    let scope = name_scope(&ips);

    let mut table = lookups();
    let entry = table.entry(key).or_insert_with(|| Lookup { at: now, ips: Vec::new(), last_private: None });
    if fresh {
        entry.at = now;
        entry.ips = ips.clone();
    }
    match scope {
        None => Err(AddressProblem::NotFound),
        Some(HostScope::Public) if entry.last_private.is_some_and(|t| now.saturating_duration_since(t) < PRIVATE_MEMORY) => {
            Err(AddressProblem::BecamePublic)
        }
        Some(HostScope::Public) => Ok((HostScope::Public, ips)),
        Some(private) => {
            entry.last_private = Some(now);
            Ok((private, ips))
        }
    }
}

/// Whether an Ollama address is loopback, private or Tailscale. Ollama's client looks a name up
/// again when it connects, so only an address counts here, never a name.
pub(crate) fn ollama_host_is_private(url: &str) -> bool {
    CustomServer::parse(url).is_ok_and(|s| {
        s.is_this_computer() || s.ip().and_then(ip_scope).is_some_and(|scope| scope != HostScope::Public)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ips(list: &[&str]) -> Vec<IpAddr> {
        list.iter().map(|s| s.parse().unwrap()).collect()
    }

    fn located(address: &str, addrs: &[&str]) -> Result<HostScope, AddressProblem> {
        CustomServer::parse(address)?.locate_with(|_| ips(addrs)).map(|l| l.scope)
    }

    #[test]
    fn the_address_is_tidied_to_what_requests_append_to() {
        for (typed, base) in [
            ("http://localhost:8080", "http://localhost:8080"),
            (" http://localhost:8080/ ", "http://localhost:8080"),
            ("http://localhost:8080/v1", "http://localhost:8080"),
            ("http://localhost:8080/v1/", "http://localhost:8080"),
            ("http://localhost:8080/v1/chat/completions", "http://localhost:8080"),
            ("192.168.1.5:8000/v1", "http://192.168.1.5:8000"),
            ("https://models.example.com/api/v1", "https://models.example.com/api"),
            ("http://[fd7a:115c:a1e0::1]:8000", "http://[fd7a:115c:a1e0::1]:8000"),
        ] {
            assert_eq!(CustomServer::parse(typed).unwrap().base_url(), base, "{typed}");
        }
    }

    #[test]
    fn an_address_that_cannot_be_a_server_is_refused() {
        for (typed, problem) in [
            ("", AddressProblem::Invalid),
            ("ftp://localhost", AddressProblem::Invalid),
            ("http://", AddressProblem::Invalid),
            ("http://0.0.0.0:8080", AddressProblem::Invalid),
            ("http://localhost/?x=1", AddressProblem::Invalid),
            ("http://127.0.0.1#@evil.com", AddressProblem::Invalid),
            ("http://127.0.0.1@evil.com", AddressProblem::HasCredentials),
            ("http://user:pass@localhost:8080", AddressProblem::HasCredentials),
            ("http://8.8.8.8", AddressProblem::NeedsHttps),
            ("http://[::ffff:8.8.8.8]", AddressProblem::NeedsHttps),
        ] {
            assert_eq!(CustomServer::parse(typed), Err(problem), "{typed}");
        }
    }

    #[test]
    fn only_loopback_written_in_the_address_is_this_computer() {
        for yes in ["http://localhost:1", "http://LOCALHOST", "http://a.localhost", "http://127.0.0.2", "http://[::1]:1", "http://2130706433", "http://[::ffff:127.0.0.1]"] {
            assert!(CustomServer::parse(yes).unwrap().is_this_computer(), "{yes}");
        }
        for no in ["http://192.168.1.10", "http://localhost.evil.com", "http://100.64.0.1", "https://example.com"] {
            assert!(!CustomServer::parse(no).unwrap().is_this_computer(), "{no}");
        }
        // Even a name that looks up as loopback.
        assert_eq!(located("http://loop.custom-test.example", &["127.0.0.1"]), Ok(HostScope::PrivateNetwork));
        // And localhost never asks for a lookup.
        let localhost = CustomServer::parse("http://localhost:8080").unwrap().locate_with(|_| panic!("looked up")).unwrap();
        assert!(localhost.scope == HostScope::ThisComputer && localhost.addrs.iter().all(|a| a.ip().is_loopback() && a.port() == 8080));
    }

    #[test]
    fn a_cloud_model_on_this_computer_is_not_on_device() {
        let here = CustomServer::parse("http://localhost:11434").unwrap();
        assert_eq!(here.provider_for("some-model"), Provider::CustomLocal);
        assert_eq!(here.provider_for("gpt-oss:120b-cloud"), Provider::Custom);
    }

    #[test]
    fn only_a_name_on_the_network_rule_needs_a_lookup() {
        let needs = |address: &str, model: &str| CustomServer::parse(address).unwrap().needs_lookup(model);
        assert!(needs("https://box.lan.example", "m"));
        for no in ["http://localhost:1", "http://192.168.1.10", "https://8.8.8.8"] {
            assert!(!needs(no, "m"), "{no}");
        }
        assert!(!needs("https://box.lan.example", "gpt-oss:120b-cloud"));
    }

    #[test]
    fn a_server_on_the_users_network_counts_as_local_unless_that_is_turned_off() {
        let at = |address: &str, addrs: &[&str], model: &str, lan_is_local: bool| {
            CustomServer::parse(address).unwrap().provider_with(model, lan_is_local, |_| ips(addrs))
        };
        assert_eq!(at("http://192.168.1.10", &[], "some-model", true), Provider::CustomLocal);
        assert_eq!(at("https://box.lan-on.example/v1", &["100.64.0.9"], "some-model", true), Provider::CustomLocal);
        // Turned off: only this computer is local.
        assert_eq!(at("http://192.168.1.10", &[], "some-model", false), Provider::Custom);
        assert_eq!(at("https://box.lan-off.example", &["100.64.0.9"], "some-model", false), Provider::Custom);
        assert_eq!(at("http://localhost:1", &[], "some-model", false), Provider::CustomLocal);
        // Never local: an Ollama cloud model, a public address, a name with any public or no address.
        assert_eq!(at("http://192.168.1.10", &[], "gpt-oss:120b-cloud", true), Provider::Custom);
        assert_eq!(at("https://8.8.8.8", &[], "some-model", true), Provider::Custom);
        assert_eq!(at("https://public.lan.example", &["8.8.8.8"], "some-model", true), Provider::Custom);
        assert_eq!(at("https://mixed.lan.example", &["192.168.1.2", "8.8.8.8"], "some-model", true), Provider::Custom);
        assert_eq!(at("https://gone.lan.example", &[], "some-model", true), Provider::Custom);
    }

    /// Answers one request with `reply` and hands back the raw request.
    fn answer_once(reply: String) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut raw = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = conn.read(&mut buf).unwrap_or(0);
                raw.extend_from_slice(&buf[..n]);
                let text = String::from_utf8_lossy(&raw).to_ascii_lowercase();
                let whole = text.find("\r\n\r\n").is_some_and(|end| {
                    let length = text.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
                    raw.len() >= end + 4 + length
                });
                if n == 0 || whole {
                    break;
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&raw).into_owned());
            let _ = conn.write_all(reply.as_bytes());
        });
        (url, rx)
    }

    fn ok(kind: &str, body: &str) -> String {
        format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
    }

    fn blocking(address: &str, key: Option<&str>) -> Result<crate::Completion, LlmError> {
        use crate::LlmClient;
        crate::OpenAIClient::custom(CustomServer::parse(address).unwrap(), key.map(String::from), "my-model").complete("hi")
    }

    async fn streamed(address: &str, key: Option<&str>) -> crate::streaming::InferenceEvent {
        use crate::streaming::*;
        let server = CustomServer::parse(address).unwrap();
        let client = OpenAIStreamingClient::custom(server, key.map(String::from), "my-model");
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        let request = StreamRequest { run_id: new_run_id(), model: "my-model".into(), prompt: "hi".into(), started_at_unix_ms: 0 };
        let chain = vec![StreamingChainLink { provider: Provider::CustomLocal, model: "my-model".into(), client: std::sync::Arc::new(client) }];
        StreamingRunSupervisor::new(std::sync::Arc::new(ChannelEventSink::new(tx))).drive(request, &chain, Default::default(), || 0).await;
        std::iter::from_fn(|| rx.try_recv().ok()).last().unwrap()
    }

    fn text_of(event: &crate::streaming::InferenceEvent) -> Option<&str> {
        use crate::streaming::{InferenceEvent, TerminalOutcome};
        match event {
            InferenceEvent::Terminal { outcome: TerminalOutcome::Completed, final_text, .. } => Some(final_text),
            _ => None,
        }
    }

    #[tokio::test]
    async fn a_custom_server_answers_with_and_without_a_key() {
        for key in [None, Some("secret")] {
            let (url, rx) = answer_once(ok("application/json", r#"{"choices":[{"message":{"content":"pong"}}]}"#));
            let answer = tokio::task::spawn_blocking(move || blocking(&format!("{url}/v1"), key)).await.unwrap().unwrap();
            assert_eq!(answer.text, "pong");
            let blocking_request = rx.recv().unwrap();
            let (url, rx) = answer_once(ok("text/event-stream", "data: {\"choices\":[{\"delta\":{\"content\":\"pong\"}}]}\n\ndata: [DONE]\n\n"));
            assert_eq!(text_of(&streamed(&url, key).await), Some("pong"));
            for request in [blocking_request, rx.recv().unwrap()] {
                assert!(request.starts_with("POST /v1/chat/completions "), "{request}");
                assert!(request.contains("my-model"), "{request}");
                let lower = request.to_ascii_lowercase();
                assert_eq!(lower.contains("authorization: bearer secret\r\n"), key.is_some(), "{request}");
                assert_eq!(lower.contains("authorization"), key.is_some(), "{request}");
            }
        }
    }

    /// A redirect could carry the prompt from a checked address to any other.
    #[tokio::test]
    async fn a_redirect_is_never_followed() {
        for stream in [false, true] {
            let (elsewhere, reached) = answer_once(ok("application/json", "{}"));
            let (url, _rx) = answer_once(format!(
                "HTTP/1.1 307 Temporary Redirect\r\nLocation: {elsewhere}/v1/chat/completions\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ));
            if stream {
                assert_eq!(text_of(&streamed(&url, None).await), None);
            } else {
                let result = tokio::task::spawn_blocking(move || blocking(&url, None)).await.unwrap();
                assert!(matches!(result, Err(LlmError::Http { status: 307, .. })), "{result:?}");
            }
            assert!(reached.recv_timeout(Duration::from_millis(300)).is_err(), "stream {stream}");
        }
    }

    #[test]
    fn private_and_tailscale_ranges_end_where_they_should() {
        for yes in ["10.0.0.1", "172.16.0.1", "172.31.255.255", "192.168.0.1", "169.254.1.1", "100.64.0.0", "100.127.255.255", "fd7a:115c:a1e0::1", "fc00::1", "fe80::1", "::ffff:192.168.1.1"] {
            assert_eq!(ip_scope(yes.parse().unwrap()), Some(HostScope::PrivateNetwork), "{yes}");
        }
        for no in ["172.15.0.1", "172.32.0.1", "192.169.0.1", "100.63.255.255", "100.128.0.0", "8.8.8.8", "2001:db8::1", "::ffff:8.8.8.8", "fe00::1"] {
            assert_eq!(ip_scope(no.parse().unwrap()), Some(HostScope::Public), "{no}");
        }
    }

    #[test]
    fn a_name_is_private_only_when_every_address_is() {
        assert_eq!(located("http://all.custom-test.example", &["192.168.1.2", "fd00::1"]), Ok(HostScope::PrivateNetwork));
        assert_eq!(located("https://mixed.custom-test.example", &["192.168.1.2", "8.8.8.8"]), Ok(HostScope::Public));
        assert_eq!(located("http://mixed-plain.custom-test.example", &["192.168.1.2", "8.8.8.8"]), Err(AddressProblem::NeedsHttps));
        assert_eq!(located("https://pretender.ts.net", &["8.8.8.8"]), Ok(HostScope::Public), "the ending proves nothing");
        assert_eq!(located("https://pretender.local", &["8.8.8.8"]), Ok(HostScope::Public));
        assert_eq!(located("http://nowhere.custom-test.example", &[]), Err(AddressProblem::NotFound));
    }

    #[test]
    fn a_name_that_moves_from_private_to_public_is_refused_for_a_while() {
        let host = "moves.custom-test.example";
        let t = Instant::now();
        assert_eq!(look_up(host, t, |_| ips(&["192.168.1.2"])).unwrap().0, HostScope::PrivateNetwork);
        let soon = t + Duration::from_secs(5);
        assert_eq!(look_up(host, soon, |_| panic!("a fresh answer is reused")).unwrap().1, ips(&["192.168.1.2"]));
        let later = t + Duration::from_secs(120);
        assert_eq!(look_up(host, later, |_| ips(&["8.8.8.8"])), Err(AddressProblem::BecamePublic));
        assert_eq!(look_up(host, later + Duration::from_secs(1), |_| panic!("reused")), Err(AddressProblem::BecamePublic));
        let next_day = t + Duration::from_secs(24 * 60 * 60);
        assert_eq!(look_up(host, next_day, |_| ips(&["8.8.8.8"])).unwrap().0, HostScope::Public);
    }
}
