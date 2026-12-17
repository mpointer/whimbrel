//! The two listeners: public connections routed by server name, and computers' control
//! connections that hold the tunnels.

use std::io;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use relay_proto::{
    encode_reply, parse_hello, parse_renew, Reply, ERR_LABEL, ERR_PROTOCOL, ERR_STALE, ERR_TICKET, MAX_LINE,
};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use tokio_rustls::TlsAcceptor;

use crate::config::Config;
use crate::mux::{self, MuxStream};
use crate::limits::{Admit, Guard, IpSlots, Limiter, Reason, SlotGuard};
use crate::proxy::read_proxy_v2;
use crate::registry::{Registry, TunnelHandle};
use crate::sni::{read_client_hello, MAX_HELLO};
use crate::ticket::{expires_too_late, is_valid_label, now_unix, time_left, verify_ticket};

/// How long a new public connection has to send its ClientHello.
pub const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a new control connection has to finish TLS and send its hello line.
pub const CONTROL_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// How long the relay waits to write one reply on the control stream. A computer that does not
/// read its replies for this long loses the tunnel.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// Pause after a failed accept.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);

/// The bound sockets the relay serves. Bind them first so tests can use port 0.
pub struct Listeners {
    pub public: TcpListener,
    pub control: TcpListener,
}

pub struct Relay {
    cfg: Config,
    registry: Registry,
    limiter: Limiter,
    public_slots: Arc<Semaphore>,
    control_slots: Arc<Semaphore>,
    public_per_ip: IpSlots,
    control_per_ip: IpSlots,
}

/// How often the refusal totals are logged.
const REPORT_EVERY: Duration = Duration::from_secs(60);

impl Relay {
    pub fn new(cfg: Config) -> Arc<Relay> {
        let limiter = Limiter::new(cfg.limits.clone());
        let public_slots = Arc::new(Semaphore::new(cfg.max_public_conns));
        let control_slots = Arc::new(Semaphore::new(cfg.max_control_conns));
        let public_per_ip = IpSlots::new(cfg.max_public_conns_per_ip);
        let control_per_ip = IpSlots::new(cfg.max_unauth_control_conns_per_ip);
        Arc::new(Relay { cfg, registry: Registry::new(), limiter, public_slots, control_slots, public_per_ip, control_per_ip })
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn config(&self) -> &Config {
        &self.cfg
    }

    /// Serves both listeners until one fails.
    pub async fn serve(self: Arc<Self>, listeners: Listeners) -> io::Result<()> {
        tokio::spawn(self.clone().report_refusals());
        let public = tokio::spawn(self.clone().accept_public(listeners.public));
        let control = tokio::spawn(self.accept_control(listeners.control));
        tokio::select! {
            r = public => r.map_err(io::Error::other)?,
            r = control => r.map_err(io::Error::other)?,
        }
    }

    /// Once a minute, logs how many connections were refused and why. Totals only: no address,
    /// no label.
    async fn report_refusals(self: Arc<Self>) {
        let mut tick = tokio::time::interval(REPORT_EVERY);
        tick.tick().await;
        loop {
            tick.tick().await;
            let counts = self.limiter.take_counts();
            if !counts.is_empty() {
                eprintln!("whimbrel-relay: {counts}");
            }
        }
    }

    async fn accept_public(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        loop {
            let (tcp, peer) = match listener.accept().await {
                Ok(c) => c,
                Err(e) if is_transient(&e) => {
                    // Back off briefly so running out of file descriptors does not spin.
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                    continue;
                }
                Err(e) => return Err(e),
            };
            // Over the cap the socket is dropped here, before a task exists.
            let Some(permit) = self.take_slot(&self.public_slots, Reason::PublicCap) else { continue };
            let relay = self.clone();
            tokio::spawn(async move {
                let _permit = permit;
                let _ = tcp.set_nodelay(true);
                relay.route_public(tcp, peer).await;
            });
        }
    }

    async fn accept_control(self: Arc<Self>, listener: TcpListener) -> io::Result<()> {
        let acceptor = TlsAcceptor::from(self.cfg.control_tls.clone());
        loop {
            let (tcp, peer) = match listener.accept().await {
                Ok(c) => c,
                Err(e) if is_transient(&e) => {
                    // Back off briefly so running out of file descriptors does not spin.
                    tokio::time::sleep(ACCEPT_BACKOFF).await;
                    continue;
                }
                Err(e) => return Err(e),
            };
            let Some(permit) = self.take_slot(&self.control_slots, Reason::ControlCap) else { continue };
            let relay = self.clone();
            let acceptor = acceptor.clone();
            tokio::spawn(async move {
                let mut tcp = tcp;
                let _ = tcp.set_nodelay(true);
                // Behind a PROXY protocol proxy the TCP peer is the proxy, so the header (read
                // here, not in the accept loop) names the computer. A bad header drops the socket.
                let ip = if relay.cfg.proxy_protocol {
                    let read = tokio::time::timeout(HELLO_TIMEOUT, read_proxy_v2(&mut tcp)).await;
                    let Ok(Some(ip)) = read else { return };
                    ip
                } else {
                    peer.ip()
                };
                // Held until the ticket is accepted, so one address cannot fill the control slots
                // with connections that never authenticate.
                let Some(unauth) = relay.control_per_ip.try_take(ip) else {
                    relay.limiter.note(Reason::IpOpen);
                    return;
                };
                relay.handle_control(acceptor, tcp, unauth, permit).await;
            });
        }
    }

    /// Takes one connection slot, or counts a refusal and returns `None`.
    fn take_slot(&self, slots: &Arc<Semaphore>, reason: Reason) -> Option<OwnedSemaphorePermit> {
        let permit = slots.clone().try_acquire_owned().ok();
        if permit.is_none() {
            self.limiter.note(reason);
        }
        permit
    }

    /// One public connection. Every failure drops the socket without writing a byte.
    async fn route_public(&self, mut tcp: TcpStream, peer: SocketAddr) {
        // The PROXY header (when required) and the ClientHello share one deadline.
        let front = async {
            let ip = if self.cfg.proxy_protocol { read_proxy_v2(&mut tcp).await? } else { peer.ip() };
            // As soon as the source is known, and held for the connection's life.
            let Some(slot) = self.public_per_ip.try_take(ip) else {
                self.limiter.note(Reason::IpOpen);
                return None;
            };
            let (hello, name) = read_client_hello(&mut tcp, MAX_HELLO).await.ok()?;
            Some((ip, hello, name, slot))
        };
        let Ok(Some((ip, hello, name, _slot))) = tokio::time::timeout(HELLO_TIMEOUT, front).await else {
            return;
        };
        let Some(label) = self.label_for(&name) else { return };
        let Some(tunnel) = self.registry.get(label) else { return };
        let Admit::Yes(guard) = self.limiter.admit(label, ip, std::time::Instant::now()) else { return };
        let Ok(stream) = tunnel.open_stream().await else { return };
        let idle = self.cfg.idle_timeout;
        #[cfg(feature = "test-tap")]
        if let Some(tap) = self.cfg.tap.clone() {
            tap.record(&hello);
            splice(crate::tap::TapIo { inner: tcp, tap }, &hello, stream, &guard, idle).await;
            return;
        }
        splice(tcp, &hello, stream, &guard, idle).await;
    }

    /// `<label>.<domain>` to `<label>`, if the label is valid.
    fn label_for<'a>(&self, name: &'a str) -> Option<&'a str> {
        let label = name.strip_suffix(self.cfg.domain.as_str())?.strip_suffix('.')?;
        is_valid_label(label).then_some(label)
    }

    /// `permit` is the global control slot. Once the tunnel is up the mux holds it until the socket
    /// is really closed (it may linger after the session ends), so lingering sockets stay counted.
    async fn handle_control(&self, acceptor: TlsAcceptor, tcp: TcpStream, unauth: SlotGuard, permit: OwnedSemaphorePermit) {
        let handshake = async {
            let mut tls = acceptor.accept(tcp).await.ok()?;
            // Byte by byte, so nothing after the newline (the start of yamux) is consumed here.
            let line = read_line_unbuffered(&mut tls, MAX_LINE).await;
            Some((tls, line))
        };
        let Ok(Some((mut tls, line))) = tokio::time::timeout(CONTROL_HANDSHAKE_TIMEOUT, handshake).await else {
            return;
        };
        let ticket = match line.as_deref().map(parse_hello) {
            Some(Ok(t)) => t,
            _ => return refuse(&mut tls, ERR_PROTOCOL).await,
        };
        let ticket = match verify_ticket(ticket, &self.cfg.ticket_key, now_unix()) {
            Ok(t) => t,
            Err(_) => return refuse(&mut tls, ERR_TICKET).await,
        };
        if expires_too_late(ticket.exp_unix, now_unix()) {
            self.limiter.note(Reason::FarTicket);
            return refuse(&mut tls, ERR_TICKET).await;
        }
        if !self.registry.admit_gen(&ticket.label, ticket.gen) {
            return refuse(&mut tls, ERR_STALE).await;
        }
        // Authenticated: the per-address pre-auth slot is no longer needed.
        drop(unauth);
        if tls.write_all(encode_reply(&Reply::Ok).as_bytes()).await.is_err() || tls.flush().await.is_err() {
            return;
        }

        let (handle, inbound) = mux::spawn_held(tls, yamux::Mode::Server, mux::DEFAULT_MAX_OUTBOUND, Some(permit));
        let tunnel = TunnelHandle::new(handle);
        match self.registry.register(&ticket.label, ticket.gen, tunnel.clone()) {
            Ok(Some(old)) => old.close(),
            Ok(None) => {}
            // A newer generation registered while this one's reply was being written.
            Err(_stale) => return tunnel.close(),
        }
        self.supervise(&ticket.label, ticket.exp_unix, tunnel.clone(), inbound).await;
        self.registry.remove_if(&ticket.label, tunnel.id());
        tunnel.close();
    }

    /// Runs until the tunnel closes, its ticket expires, or the control stream ends or fails.
    async fn supervise(
        &self,
        label: &str,
        mut exp_unix: u64,
        tunnel: TunnelHandle,
        mut inbound: tokio::sync::mpsc::Receiver<MuxStream>,
    ) {
        let expiry = tokio::time::sleep(time_left(exp_unix));
        tokio::pin!(expiry);
        // The first stream the computer opens is the control stream.
        let mut control = tokio::select! {
            biased;
            _ = tunnel.closed() => return,
            _ = &mut expiry => return,
            s = inbound.recv() => match s {
                Some(s) => BufReader::new(s),
                None => return,
            },
        };
        // Any later stream the computer opens is refused: the relay opens streams, not the computer.
        drop(inbound);
        let mut line = Vec::new();
        // Renewals in the current one-minute window. Over the limit the tunnel closes without a
        // reply, so pipelined renewals cannot pile up unanswered.
        let max_renewals = self.cfg.limits.renewals_per_tunnel_per_min;
        let mut window = (tokio::time::Instant::now(), 0u32);
        loop {
            // Close and expiry are checked first, so a flood of lines cannot starve them.
            tokio::select! {
                biased;
                _ = tunnel.closed() => return,
                _ = &mut expiry => return,
                r = read_line_buffered(&mut control, &mut line, MAX_LINE) => {
                    let Ok(Some(text)) = r else { return };
                    let now = tokio::time::Instant::now();
                    if now.duration_since(window.0) >= crate::limits::WINDOW {
                        window = (now, 0);
                    }
                    window.1 += 1;
                    if window.1 > max_renewals {
                        return;
                    }
                    let reply = match parse_renew(&text) {
                        Err(_) => Err(ERR_PROTOCOL),
                        Ok(t) => match verify_ticket(t, &self.cfg.ticket_key, now_unix()) {
                            Err(_) => Err(ERR_TICKET),
                            Ok(t) if t.label != label => Err(ERR_LABEL),
                            Ok(t) if !self.registry.admit_gen(label, t.gen) => Err(ERR_STALE),
                            Ok(t) if expires_too_late(t.exp_unix, now_unix()) => {
                                self.limiter.note(Reason::FarTicket);
                                Err(ERR_TICKET)
                            }
                            Ok(t) => Ok(t.exp_unix),
                        },
                    };
                    match reply {
                        Ok(exp) => {
                            exp_unix = exp_unix.max(exp);
                            expiry.as_mut().reset(tokio::time::Instant::now() + time_left(exp_unix));
                            // The reply is written outside the select above, so it races close
                            // and expiry itself: a computer that never reads cannot stall them.
                            let write = write_reply(&mut control, &Reply::Ok);
                            if !within(write, &tunnel, expiry.as_mut()).await {
                                return;
                            }
                        }
                        Err(reason) => {
                            let refuse = async {
                                write_reply(&mut control, &Reply::Err(reason.into())).await?;
                                control.get_mut().shutdown().await
                            };
                            let _ = within(refuse, &tunnel, expiry.as_mut()).await;
                            return;
                        }
                    }
                }
            }
        }
    }
}

/// Runs a control-stream write until it finishes, the tunnel closes, the ticket expires or
/// `REPLY_TIMEOUT` passes. True only when the write finished without error.
async fn within(
    write: impl std::future::Future<Output = io::Result<()>>,
    tunnel: &TunnelHandle,
    expiry: std::pin::Pin<&mut tokio::time::Sleep>,
) -> bool {
    tokio::select! {
        biased;
        _ = tunnel.closed() => false,
        _ = expiry => false,
        r = tokio::time::timeout(REPLY_TIMEOUT, write) => matches!(r, Ok(Ok(()))),
    }
}

/// Writes `ERR <reason>` and closes the TLS connection.
async fn refuse<S: AsyncWrite + Unpin>(s: &mut S, reason: &str) {
    let _ = s.write_all(encode_reply(&Reply::Err(reason.into())).as_bytes()).await;
    let _ = s.shutdown().await;
}

async fn write_reply<S: AsyncWrite + Unpin>(s: &mut S, r: &Reply) -> io::Result<()> {
    s.write_all(encode_reply(r).as_bytes()).await?;
    s.flush().await
}

/// Replays the ClientHello to the computer, then copies bytes both ways until both sides end or
/// `idle` passes with no bytes in either direction. Every byte is counted against the label's
/// byte limit. There is no overall time cap: MCP may hold a stream open for a long while.
async fn splice<P: AsyncRead + AsyncWrite + Unpin>(
    public: P,
    hello: &[u8],
    mut stream: MuxStream,
    guard: &Guard,
    idle: Duration,
) {
    let clock = Activity::new();
    guard.add_bytes(hello.len() as u64);
    if stream.write_all(hello).await.is_err() {
        return;
    }
    let mut public = Metered { inner: public, guard, clock: &clock };
    let copy = tokio::io::copy_bidirectional(&mut public, &mut stream);
    tokio::select! {
        _ = copy => {}
        _ = clock.idle_for(idle) => {}
    }
}

/// When bytes last moved on a connection, in milliseconds since it started.
struct Activity {
    start: tokio::time::Instant,
    last_ms: AtomicU64,
}

impl Activity {
    fn new() -> Activity {
        Activity { start: tokio::time::Instant::now(), last_ms: AtomicU64::new(0) }
    }

    fn touch(&self) {
        self.last_ms.store(self.start.elapsed().as_millis() as u64, Ordering::Relaxed);
    }

    /// Resolves once no bytes have moved for `idle`.
    async fn idle_for(&self, idle: Duration) {
        loop {
            let seen = self.last_ms.load(Ordering::Relaxed);
            tokio::time::sleep_until(self.start + Duration::from_millis(seen) + idle).await;
            if self.last_ms.load(Ordering::Relaxed) == seen {
                return;
            }
        }
    }
}

/// The public side of a splice: notes activity and counts bytes in both directions.
struct Metered<'a, P> {
    inner: P,
    guard: &'a Guard,
    clock: &'a Activity,
}

impl<P: AsyncRead + Unpin> AsyncRead for Metered<'_, P> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = std::pin::Pin::new(&mut self.inner).poll_read(cx, buf);
        let n = buf.filled().len() - before;
        if n > 0 {
            self.clock.touch();
            self.guard.add_bytes(n as u64);
        }
        r
    }
}

impl<P: AsyncWrite + Unpin> AsyncWrite for Metered<'_, P> {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<io::Result<usize>> {
        let r = std::pin::Pin::new(&mut self.inner).poll_write(cx, buf);
        if let std::task::Poll::Ready(Ok(n)) = &r {
            if *n > 0 {
                self.clock.touch();
                self.guard.add_bytes(*n as u64);
            }
        }
        r
    }

    fn poll_flush(mut self: std::pin::Pin<&mut Self>, cx: &mut std::task::Context<'_>) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        std::pin::Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// Reads one line, up to `max` bytes with its `\n`, one byte at a time. `None` on EOF, error or
/// an over-long line.
async fn read_line_unbuffered<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> Option<String> {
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

/// Reads one line from a buffered reader. Safe to cancel: a partial line stays in `line` and the
/// next call continues it. `Ok(None)` on a clean EOF; an error for an over-long line.
async fn read_line_buffered<R: AsyncBufRead + Unpin>(
    r: &mut R,
    line: &mut Vec<u8>,
    max: usize,
) -> io::Result<Option<String>> {
    loop {
        let available = r.fill_buf().await?;
        if available.is_empty() {
            return Ok(None);
        }
        let (take, done) = match available.iter().position(|&b| b == b'\n') {
            Some(i) => (i + 1, true),
            None => (available.len(), false),
        };
        line.extend_from_slice(&available[..take]);
        r.consume(take);
        if line.len() > max {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "control line too long"));
        }
        if done {
            let text = String::from_utf8(std::mem::take(line))
                .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "control line is not UTF-8"))?;
            return Ok(Some(text));
        }
    }
}

/// Accept errors that concern one connection, not the listener.
fn is_transient(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset | io::ErrorKind::Interrupted
    ) || e.raw_os_error() == Some(24) // EMFILE: too many open files; keep serving the rest.
}

/// Starts the relay on already-bound listeners.
pub async fn run(cfg: Config, listeners: Listeners) -> io::Result<()> {
    Relay::new(cfg).serve(listeners).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn buffered_lines_survive_a_cancelled_read() {
        let (mut w, r) = tokio::io::duplex(64);
        let mut r = BufReader::new(r);
        let mut line = Vec::new();
        w.write_all(b"RENEW ab").await.unwrap();
        let first = tokio::time::timeout(Duration::from_millis(50), read_line_buffered(&mut r, &mut line, 64)).await;
        assert!(first.is_err(), "no newline yet");
        w.write_all(b"c\nOK\n").await.unwrap();
        assert_eq!(read_line_buffered(&mut r, &mut line, 64).await.unwrap().unwrap(), "RENEW abc\n");
        assert_eq!(read_line_buffered(&mut r, &mut line, 64).await.unwrap().unwrap(), "OK\n");
        drop(w);
        assert!(read_line_buffered(&mut r, &mut line, 64).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn over_long_lines_are_refused() {
        let (mut w, mut r) = tokio::io::duplex(64);
        w.write_all(&[b'a'; 40]).await.unwrap();
        assert!(read_line_unbuffered(&mut r, 16).await.is_none());
        let (mut w, r) = tokio::io::duplex(64);
        w.write_all(&[b'a'; 40]).await.unwrap();
        let mut r = BufReader::new(r);
        assert!(read_line_buffered(&mut r, &mut Vec::new(), 16).await.is_err());
    }
}
