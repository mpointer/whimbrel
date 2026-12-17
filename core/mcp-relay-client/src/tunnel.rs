//! The tunnel to the relay: dial, hello, yamux, the control stream, and one supervisor task that
//! owns the connection and decides what happens next.
//!
//! Life of a connection:
//! 1. TCP to `control_addr`, TLS checked against the control roots, then the hello line
//!    `WHIMBREL-RELAY/1 <ticket>\n`, answered `OK\n` or `ERR <reason>\n` (relay-proto).
//! 2. yamux in client mode. The first stream this side opens is the control stream; it is held
//!    for the tunnel's life, because the relay ends the tunnel when it closes.
//! 3. Each stream the relay opens is one public connection: TLS ends here and the decrypted
//!    HTTP (HTTP/2 or HTTP/1.1, by ALPN) is served by the router.
//! 4. A new ticket for the same label goes over the control stream as `RENEW <ticket>\n`, so live
//!    requests carry on. A refused renewal means a reconnect with the new ticket.
//!
//! Nothing here logs a ticket, a key or request content: only status changes and counts.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use relay_proto::{encode_hello, encode_renew, parse_reply, Reply, ERR_STALE, ERR_TICKET, MAX_LINE};
use rustls::pki_types::ServerName;
use rustls::ClientConfig;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use hyper_util::rt::TokioTimer;
use tokio::sync::{mpsc, watch, OwnedSemaphorePermit, Semaphore};
use tokio_rustls::{TlsAcceptor, TlsConnector};
use tokio_util::sync::CancellationToken;

use crate::mux::{self, MuxStream};
use crate::tls::{certified_key, LabelCert};
use crate::{RelayConfig, RelayStatus};

/// How long dialling the relay (TCP, TLS and the hello reply) may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a public connection has to finish its TLS handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the relay has to answer a RENEW.
const RENEW_TIMEOUT: Duration = Duration::from_secs(10);
/// TCP keepalive on the control connection, so a network that silently went away is noticed.
const KEEPALIVE: Duration = Duration::from_secs(30);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
#[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios", target_os = "windows"))]
const KEEPALIVE_RETRIES: u32 = 3;
/// How long the relay has to answer a liveness probe (a RENEW of the current ticket).
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
/// HTTP limits per public connection.
const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(30);
const H2_MAX_STREAMS: u32 = 32;
const H2_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(30);
const H2_KEEPALIVE_TIMEOUT: Duration = Duration::from_secs(20);

// Offline reasons: shown to the user as they are. Plain words; never an error's own text.
const UNREACHABLE: &str = "could not reach the relay";
const NO_ANSWER: &str = "the relay did not answer in time";
const CLOSED: &str = "the connection to the relay closed";
const BAD_RELAY_CERT: &str = "the relay's certificate was not accepted";
const REFUSED: &str = "the relay refused the connection";
const TICKET_REFUSED: &str = "the relay did not accept the ticket";
const STALE: &str = "another computer now holds this address";
const BAD_ADDRESS: &str = "the relay address is not valid";

/// State shared by the handle and the supervisor.
pub(crate) struct Shared {
    status: watch::Sender<RelayStatus>,
    stopped: AtomicBool,
    stop: CancellationToken,
}

impl Shared {
    pub(crate) fn new() -> Arc<Shared> {
        let (status, _) = watch::channel(RelayStatus::Connecting);
        Arc::new(Shared { status, stopped: AtomicBool::new(false), stop: CancellationToken::new() })
    }

    pub(crate) fn status(&self) -> RelayStatus {
        self.status.borrow().clone()
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    /// Sets the status unless the client has been stopped. The check runs under the status
    /// lock, so a status set while `stop` runs can never replace `Off`.
    fn set(&self, s: RelayStatus) {
        self.status.send_if_modified(|cur| {
            if self.stopped.load(Ordering::SeqCst) || *cur == s {
                return false;
            }
            eprintln!("[mcp-relay-client] {}", describe(&s));
            *cur = s;
            true
        });
    }

    /// Sets `Off` and tells the supervisor to close the tunnel and end.
    pub(crate) fn stop(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        self.status.send_replace(RelayStatus::Off);
        eprintln!("[mcp-relay-client] {}", describe(&RelayStatus::Off));
        self.stop.cancel();
    }
}

fn describe(s: &RelayStatus) -> String {
    match s {
        RelayStatus::Off => "off".into(),
        RelayStatus::Connecting => "connecting".into(),
        RelayStatus::Connected => "connected".into(),
        RelayStatus::Offline { reason } => format!("offline: {reason}"),
        RelayStatus::TicketExpired => "ticket expired".into(),
        RelayStatus::CertificateProblem { reason } => format!("certificate problem: {reason}"),
    }
}

/// Reconnect delays: `first`, doubling up to `max`, each with ±20% jitter.
pub(crate) struct Backoff {
    first: Duration,
    max: Duration,
    next: Duration,
}

impl Backoff {
    pub(crate) fn new(first: Duration, max: Duration) -> Backoff {
        Backoff { first, max, next: first }
    }

    fn reset(&mut self) {
        self.next = self.first;
    }

    /// The base delay to use now, before jitter, and moves the schedule on.
    fn next_base(&mut self) -> Duration {
        let base = self.next;
        self.next = base.saturating_mul(2).min(self.max);
        base
    }

    fn next_delay(&mut self) -> Duration {
        let base = self.next_base();
        base.mul_f64(rand::Rng::gen_range(&mut rand::thread_rng(), 0.8..=1.2))
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn expired(exp_unix: u64) -> bool {
    now_unix() >= exp_unix
}

/// The tokio instant at which the Unix time `exp_unix` arrives, by the system clock.
fn instant_for(exp_unix: u64) -> tokio::time::Instant {
    let left = (UNIX_EPOCH + Duration::from_secs(exp_unix)).duration_since(SystemTime::now()).unwrap_or(Duration::ZERO);
    tokio::time::Instant::now() + left
}

/// What the supervisor does after a connection attempt or session ends.
enum Next {
    Stop,
    /// Dial again at once: a new address or label, or a new ticket after a refused renewal.
    Now,
    /// Offline for `reason`: wait out the backoff, or until an update.
    Retry(&'static str),
    /// The status is already set; nothing to do until an update.
    Wait,
}

type Renewal = Pin<Box<dyn Future<Output = (MuxStream, bool)> + Send>>;

pub(crate) struct Supervisor {
    pub(crate) shared: Arc<Shared>,
    pub(crate) cmds: mpsc::UnboundedReceiver<RelayConfig>,
    pub(crate) cfg: RelayConfig,
    pub(crate) cert: Arc<LabelCert>,
    pub(crate) acceptor: TlsAcceptor,
    pub(crate) control_tls: Arc<ClientConfig>,
    pub(crate) router: axum::Router,
    pub(crate) backoff: Backoff,
    /// How long a tunnel must stay up before the backoff starts over.
    pub(crate) backoff_reset_after: Duration,
    /// Public connections served at once; past this a new one is dropped, not the tunnel.
    pub(crate) stream_slots: Arc<Semaphore>,
}

impl Supervisor {
    pub(crate) async fn run(mut self) {
        let mut cert_ok = self.install_cert();
        loop {
            let next = if !cert_ok {
                Next::Wait
            } else if expired(self.cfg.ticket_exp_unix) {
                self.shared.set(RelayStatus::TicketExpired);
                Next::Wait
            } else {
                self.connect_and_serve(&mut cert_ok).await
            };
            let delay = match next {
                Next::Stop => break,
                Next::Now => {
                    self.backoff.reset();
                    continue;
                }
                Next::Retry(_) if expired(self.cfg.ticket_exp_unix) => {
                    self.shared.set(RelayStatus::TicketExpired);
                    None
                }
                Next::Retry(reason) => {
                    self.shared.set(RelayStatus::Offline { reason: reason.into() });
                    Some(self.backoff.next_delay())
                }
                Next::Wait => None,
            };
            let backoff = async {
                match delay {
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending().await,
                }
            };
            // While waiting (offline for a refused ticket, a stale label or a bad address), the
            // ticket still runs out: wake then, so the status becomes TicketExpired. Not while
            // the certificate is the problem: that is the thing to fix first.
            let exp = self.cfg.ticket_exp_unix;
            let watch_expiry = cert_ok && !expired(exp);
            tokio::select! {
                _ = self.shared.stop.cancelled() => break,
                _ = backoff => {}
                _ = tokio::time::sleep_until(instant_for(exp)), if watch_expiry => {}
                cmd = self.cmds.recv() => match cmd {
                    None => break,
                    // A wake or a network change: try again now.
                    Some(cfg) => {
                        self.cfg = cfg;
                        cert_ok = self.install_cert();
                        self.backoff.reset();
                    }
                },
            }
        }
        self.cert.clear();
    }

    /// Parses the configured certificate and serves it for the configured label. On failure
    /// serves nothing and shows `CertificateProblem`.
    fn install_cert(&mut self) -> bool {
        match certified_key(&self.cfg.cert_chain_pem, &self.cfg.key_pem) {
            Ok(key) => {
                self.cert.set(&self.cfg.label, key);
                true
            }
            Err(e) => {
                self.cert.clear();
                self.shared.set(RelayStatus::CertificateProblem { reason: e.0.into() });
                false
            }
        }
    }

    async fn connect_and_serve(&mut self, cert_ok: &mut bool) -> Next {
        // While offline, retries keep the offline reason until one succeeds.
        if !matches!(self.shared.status(), RelayStatus::Offline { .. }) {
            self.shared.set(RelayStatus::Connecting);
        }
        let exp = self.cfg.ticket_exp_unix;
        let dial = tokio::time::timeout(
            CONNECT_TIMEOUT,
            dial(&self.cfg.control_addr, Arc::clone(&self.control_tls), &self.cfg.ticket),
        );
        let tls = tokio::select! {
            _ = self.shared.stop.cancelled() => return Next::Stop,
            cmd = self.cmds.recv() => return match cmd {
                None => Next::Stop,
                Some(cfg) => {
                    self.cfg = cfg;
                    *cert_ok = self.install_cert();
                    Next::Now
                }
            },
            r = dial => match r {
                Err(_) => return Next::Retry(NO_ANSWER),
                Ok(Err(e)) => return self.refused(e, exp),
                Ok(Ok(tls)) => tls,
            },
        };
        self.serve(tls, cert_ok).await
    }

    fn refused(&self, e: DialError, exp: u64) -> Next {
        let wait_with = |s: RelayStatus| {
            self.shared.set(s);
            Next::Wait
        };
        let offline = |reason: &str| RelayStatus::Offline { reason: reason.into() };
        match e {
            DialError::Address => wait_with(offline(BAD_ADDRESS)),
            DialError::Unreachable => Next::Retry(UNREACHABLE),
            DialError::Certificate => Next::Retry(BAD_RELAY_CERT),
            DialError::Closed => Next::Retry(CLOSED),
            // The relay answers `ERR ticket` for an expired ticket; `expired` is accepted too.
            DialError::Refused(r) if r == "expired" || (r == ERR_TICKET && expired(exp)) => {
                wait_with(RelayStatus::TicketExpired)
            }
            // A refused ticket stays refused: wait for the app to bring a new one.
            DialError::Refused(r) if r == ERR_TICKET => wait_with(offline(TICKET_REFUSED)),
            DialError::Refused(r) if r == ERR_STALE => wait_with(offline(STALE)),
            DialError::Refused(_) => Next::Retry(REFUSED),
        }
    }

    /// Runs one tunnel until it ends, `stop`, or an update that needs a new one.
    async fn serve(&mut self, tls: tokio_rustls::client::TlsStream<TcpStream>, cert_ok: &mut bool) -> Next {
        let (mux, mut inbound) = mux::spawn(tls);
        // The control stream: opened first, held for the tunnel's life.
        let opened = tokio::select! {
            _ = self.shared.stop.cancelled() => None,
            r = tokio::time::timeout(CONNECT_TIMEOUT, mux.open()) => Some(r),
        };
        let mut control = match opened {
            None => {
                mux.close();
                return Next::Stop;
            }
            Some(Ok(Ok(s))) => Some(s),
            Some(_) => {
                mux.close();
                return Next::Retry(CLOSED);
            }
        };
        // Cancelled when this function returns, which ends every stream it started.
        let session = self.shared.stop.child_token();
        let _end_streams = session.clone().drop_guard();

        // The ticket the relay holds for this tunnel, and a renewal in flight.
        let mut live_ticket = self.cfg.ticket.clone();
        let mut live_exp = self.cfg.ticket_exp_unix;
        let mut renewing: Option<(Renewal, String, u64)> = None;
        let expiry = tokio::time::sleep_until(instant_for(live_exp));
        tokio::pin!(expiry);

        // The backoff starts over only once a tunnel has stayed up a while, so a relay that
        // accepts and then closes at once is not dialled in a tight loop.
        let up_since = tokio::time::Instant::now();
        self.shared.set(RelayStatus::Connected);
        let mut streams: u64 = 0;
        let mut refused_streams: u64 = 0;

        let next = loop {
            if renewing.is_none() && self.cfg.ticket != live_ticket {
                if let Some(c) = control.take() {
                    let ticket = self.cfg.ticket.clone();
                    let renewal = renew(c, ticket.clone(), RENEW_TIMEOUT);
                    renewing = Some((Box::pin(renewal), ticket, self.cfg.ticket_exp_unix));
                }
            }
            tokio::select! {
                _ = self.shared.stop.cancelled() => break Next::Stop,
                _ = mux.closed() => break Next::Retry(CLOSED),
                _ = &mut expiry => {
                    // The relay ends the tunnel now. A newer ticket not yet renewed means dial again.
                    if self.cfg.ticket != live_ticket && !expired(self.cfg.ticket_exp_unix) {
                        break Next::Now;
                    }
                    self.shared.set(RelayStatus::TicketExpired);
                    break Next::Wait;
                }
                s = inbound.recv() => match s {
                    // Past the cap the new stream is dropped (yamux resets it); the tunnel stays.
                    Some(s) => match Arc::clone(&self.stream_slots).try_acquire_owned() {
                        Ok(slot) => {
                            streams += 1;
                            spawn_stream(s, slot, self.acceptor.clone(), self.router.clone(), session.clone());
                        }
                        Err(_) => {
                            refused_streams += 1;
                            drop(s);
                        }
                    },
                    None => break Next::Retry(CLOSED),
                },
                (c, ok) = renewal(&mut renewing) => {
                    let (_, ticket, exp) = renewing.take().expect("a renewal was in flight");
                    if !ok {
                        // A refused renewal (the relay then closes the tunnel) or a probe with no
                        // answer (a half-open link after sleep): dial again at once.
                        eprintln!("[mcp-relay-client] no answer to a renewal; reconnecting");
                        break Next::Now;
                    }
                    control = Some(c);
                    live_ticket = ticket;
                    live_exp = live_exp.max(exp);
                    expiry.as_mut().reset(instant_for(live_exp));
                }
                cmd = self.cmds.recv() => match cmd {
                    None => break Next::Stop,
                    Some(new) => {
                        let change = Change::between(&self.cfg, &new);
                        self.cfg = new;
                        if change.cert {
                            *cert_ok = self.install_cert();
                            if !*cert_ok {
                                break Next::Wait;
                            }
                        }
                        if change.redial {
                            break Next::Now;
                        }
                        // A new ticket is renewed at the top of the loop. Nothing new at all is
                        // the app's sign of a wake or a network change: probe the tunnel by
                        // renewing the ticket the relay already holds (it accepts the same one).
                        if change.is_none() && renewing.is_none() {
                            if let Some(c) = control.take() {
                                let probe = renew(c, live_ticket.clone(), PROBE_TIMEOUT);
                                renewing = Some((Box::pin(probe), live_ticket.clone(), live_exp));
                            }
                        }
                    }
                },
            }
        };
        mux.close();
        drop(control);
        if up_since.elapsed() >= self.backoff_reset_after {
            self.backoff.reset();
        }
        eprintln!("[mcp-relay-client] tunnel closed after {streams} connections ({refused_streams} over the limit)");
        next
    }
}

/// What an update changes, against the configuration in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Change {
    /// A new address or label: a new tunnel.
    redial: bool,
    /// A new certificate or key (or label): swap what is served.
    cert: bool,
    /// A new ticket: renew it on the live tunnel.
    ticket: bool,
}

impl Change {
    fn between(old: &RelayConfig, new: &RelayConfig) -> Change {
        let redial = new.control_addr != old.control_addr || new.label != old.label;
        Change {
            redial,
            cert: redial || new.cert_chain_pem != old.cert_chain_pem || *new.key_pem != *old.key_pem,
            ticket: new.ticket != old.ticket,
        }
    }

    fn is_none(&self) -> bool {
        !self.redial && !self.cert && !self.ticket
    }
}

/// Resolves with the renewal's result, or never when none is in flight.
async fn renewal(r: &mut Option<(Renewal, String, u64)>) -> (MuxStream, bool) {
    match r {
        Some((f, _, _)) => f.as_mut().await,
        None => std::future::pending().await,
    }
}

/// Sends `RENEW <ticket>` on the control stream and reads the reply. Gives the stream back.
async fn renew(mut control: MuxStream, ticket: String, within: Duration) -> (MuxStream, bool) {
    let exchange = async {
        control.write_all(encode_renew(&ticket).as_bytes()).await.ok()?;
        control.flush().await.ok()?;
        let line = read_line(&mut control, MAX_LINE).await?;
        Some(parse_reply(&line) == Ok(Reply::Ok))
    };
    let ok = matches!(tokio::time::timeout(within, exchange).await, Ok(Some(true)));
    (control, ok)
}

/// Serves one public connection: TLS for the label name, then HTTP into the router. `slot` is
/// held until the connection ends.
fn spawn_stream(
    stream: MuxStream,
    slot: OwnedSemaphorePermit,
    acceptor: TlsAcceptor,
    router: axum::Router,
    session: CancellationToken,
) {
    tokio::spawn(async move {
        let _slot = slot;
        tokio::select! {
            _ = session.cancelled() => {}
            _ = serve_stream(stream, acceptor, router) => {}
        }
    });
}

async fn serve_stream(stream: MuxStream, acceptor: TlsAcceptor, router: axum::Router) {
    // A refused name (no certificate) or a stalled client ends here.
    let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(stream)).await else {
        return;
    };
    let service = hyper_util::service::TowerToHyperService::new(router);
    let mut http = hyper_util::server::conn::auto::Builder::new(hyper_util::rt::TokioExecutor::new());
    http.http1().timer(TokioTimer::new()).header_read_timeout(HEADER_READ_TIMEOUT);
    http.http2()
        .timer(TokioTimer::new())
        .max_concurrent_streams(H2_MAX_STREAMS)
        .keep_alive_interval(H2_KEEPALIVE_INTERVAL)
        .keep_alive_timeout(H2_KEEPALIVE_TIMEOUT);
    let _ = http.serve_connection(hyper_util::rt::TokioIo::new(tls), service).await;
}

enum DialError {
    Address,
    Unreachable,
    Certificate,
    Closed,
    Refused(String),
}

/// TCP, TLS and the hello. Returns the TLS stream after `OK`, ready for yamux.
async fn dial(
    addr: &str,
    tls: Arc<ClientConfig>,
    ticket: &str,
) -> Result<tokio_rustls::client::TlsStream<TcpStream>, DialError> {
    let host = host_of(addr).ok_or(DialError::Address)?;
    let name = ServerName::try_from(host.to_string()).map_err(|_| DialError::Address)?;
    let tcp = TcpStream::connect(addr).await.map_err(|_| DialError::Unreachable)?;
    let _ = tcp.set_nodelay(true);
    let _ = socket2::SockRef::from(&tcp).set_tcp_keepalive(&keepalive());
    let mut tls = TlsConnector::from(tls).connect(name, tcp).await.map_err(|e| {
        if is_certificate_error(&e) {
            DialError::Certificate
        } else {
            DialError::Unreachable
        }
    })?;
    tls.write_all(encode_hello(ticket).as_bytes()).await.map_err(|_| DialError::Closed)?;
    tls.flush().await.map_err(|_| DialError::Closed)?;
    // Byte by byte, so nothing after the newline (the start of yamux) is consumed here.
    let line = read_line(&mut tls, MAX_LINE).await.ok_or(DialError::Closed)?;
    match parse_reply(&line) {
        Ok(Reply::Ok) => Ok(tls),
        Ok(Reply::Err(reason)) => Err(DialError::Refused(reason)),
        Err(_) => Err(DialError::Closed),
    }
}

/// Probes after 30 s idle, every 10 s, and gives up after 3 missed probes where the platform lets
/// the count be set: a dead link is noticed in about a minute even with no traffic.
fn keepalive() -> socket2::TcpKeepalive {
    let k = socket2::TcpKeepalive::new().with_time(KEEPALIVE).with_interval(KEEPALIVE_INTERVAL);
    #[cfg(any(target_os = "linux", target_os = "android", target_os = "macos", target_os = "ios", target_os = "windows"))]
    let k = k.with_retries(KEEPALIVE_RETRIES);
    k
}

fn is_certificate_error(e: &io::Error) -> bool {
    e.get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>())
        .is_some_and(|e| matches!(e, rustls::Error::InvalidCertificate(_)))
}

/// The host part of `host:port` or `[v6]:port`.
fn host_of(addr: &str) -> Option<&str> {
    let (host, port) = addr.rsplit_once(':')?;
    port.parse::<u16>().ok()?;
    let host = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')).unwrap_or(host);
    (!host.is_empty()).then_some(host)
}

/// Reads one line, up to `max` bytes with its `\n`, one byte at a time. `None` on EOF, an error,
/// an over-long line or text that is not UTF-8.
async fn read_line<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> Option<String> {
    let mut line = Vec::new();
    while line.len() < max {
        let b = r.read_u8().await.ok()?;
        line.push(b);
        if b == b'\n' {
            return String::from_utf8(line).ok();
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_backoff_doubles_to_a_minute_with_jitter() {
        let mut b = Backoff::new(Duration::from_secs(1), Duration::from_secs(60));
        let bases: Vec<u64> = (0..9).map(|_| b.next_base().as_secs()).collect();
        assert_eq!(bases, [1, 2, 4, 8, 16, 32, 60, 60, 60]);
        b.reset();
        for _ in 0..200 {
            b.reset();
            let d = b.next_delay();
            assert!(d >= Duration::from_millis(800) && d <= Duration::from_millis(1200), "{d:?}");
        }
    }

    #[test]
    fn the_host_comes_from_the_address() {
        assert_eq!(host_of("relay.whimbrelapp.com:8443"), Some("relay.whimbrelapp.com"));
        assert_eq!(host_of("127.0.0.1:8443"), Some("127.0.0.1"));
        assert_eq!(host_of("[::1]:8443"), Some("::1"));
        assert_eq!(host_of("relay.whimbrelapp.com"), None);
        assert_eq!(host_of(":8443"), None);
        assert_eq!(host_of("relay.whimbrelapp.com:http"), None);
    }

    fn cfg() -> RelayConfig {
        RelayConfig {
            control_addr: "relay.whimbrelapp.com:8443".into(),
            label: "abcdefghij23".into(),
            cert_chain_pem: "cert".into(),
            key_pem: zeroize::Zeroizing::new("key".into()),
            ticket: "t.1".into(),
            ticket_exp_unix: 100,
        }
    }

    #[test]
    fn an_update_is_sorted_into_redial_cert_ticket_or_probe() {
        let old = cfg();
        // Nothing new: the update is a liveness probe.
        assert!(Change::between(&old, &cfg()).is_none());
        let mut new = cfg();
        new.ticket = "t.2".into();
        new.ticket_exp_unix = 200;
        assert_eq!(Change::between(&old, &new), Change { redial: false, cert: false, ticket: true });
        let mut new = cfg();
        new.key_pem = zeroize::Zeroizing::new("other".into());
        assert_eq!(Change::between(&old, &new), Change { redial: false, cert: true, ticket: false });
        let mut new = cfg();
        new.label = "zzzzzzzzzzzz".into();
        assert_eq!(Change::between(&old, &new), Change { redial: true, cert: true, ticket: false });
        let mut new = cfg();
        new.control_addr = "127.0.0.1:8443".into();
        assert!(Change::between(&old, &new).redial);
    }

    #[test]
    fn a_status_set_after_stop_is_ignored() {
        let s = Shared::new();
        s.set(RelayStatus::Connected);
        assert_eq!(s.status(), RelayStatus::Connected);
        s.stop();
        s.set(RelayStatus::Offline { reason: CLOSED.into() });
        assert_eq!(s.status(), RelayStatus::Off);
    }
}
