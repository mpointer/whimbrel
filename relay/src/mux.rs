//! A yamux session driven by one task, with a cloneable handle to open streams and close it.
//!
//! yamux 0.13's `Connection` only makes progress while someone polls it, so one task owns it and
//! polls inbound streams, outbound open requests and the close signal together. The relay uses
//! it in `Mode::Server`; the computer's side (and the tests' fake computer) in `Mode::Client`.

use std::future::Future;
use std::io;
use std::pin::{pin, Pin};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot, OwnedSemaphorePermit, Semaphore};
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use tokio_util::sync::CancellationToken;

/// Streams this side may have open at once, by default.
pub const DEFAULT_MAX_OUTBOUND: usize = 48;

/// One yamux stream, with tokio's I/O traits. A stream this side opened holds one of the
/// session's outbound slots until it is dropped.
pub struct MuxStream {
    inner: Compat<yamux::Stream>,
    _slot: Option<OwnedSemaphorePermit>,
}

impl AsyncRead for MuxStream {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl AsyncWrite for MuxStream {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// How long a stream open may wait for the session before giving up.
pub const OPEN_TIMEOUT: Duration = Duration::from_secs(10);
/// How long closing may spend flushing before the socket is dropped.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// How long a closed session's socket is kept open, read and discarded, so the peer can finish.
const LINGER_TIMEOUT: Duration = Duration::from_secs(2);
/// The most a closed session's socket reads and discards while it lingers.
const LINGER_MAX_BYTES: usize = 64 * 1024;
/// yamux's initial receive window per stream (not configurable).
const YAMUX_DEFAULT_WINDOW: usize = 256 * 1024;
/// Total receive window for a session allowed `max_streams` streams.
fn connection_window(max_streams: usize) -> usize {
    max_streams * YAMUX_DEFAULT_WINDOW
}

/// The session's socket, closed gracefully when the session ends.
///
/// A socket closed while the peer's bytes are still arriving makes the kernel send a reset, and
/// a reset throws away whatever the peer has received but not yet read: the last frames of a
/// session (such as an `ERR stale` reply) would be lost, and the peer's own write fails with a
/// broken pipe, which ends its session before it reads them. So on drop the write side is shut
/// down (a normal FIN) and the socket is kept open, read to the end and discarded, for at most
/// `LINGER_TIMEOUT` or `LINGER_MAX_BYTES`, so a dead or chatty peer cannot hold the task. The slot
/// permit, if any, is released only when the socket is closed.
struct Linger<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> {
    io: Option<T>,
    /// A connection slot held until the socket is really closed, so lingering sockets stay counted.
    permit: Option<OwnedSemaphorePermit>,
}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Linger<T> {
    fn io(&mut self) -> Pin<&mut T> {
        Pin::new(self.io.as_mut().expect("the socket is only taken on drop"))
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncRead for Linger<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.io().poll_read(cx, buf)
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> AsyncWrite for Linger<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.io().poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.io().poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.io().poll_shutdown(cx)
    }
}

impl<T: AsyncRead + AsyncWrite + Unpin + Send + 'static> Drop for Linger<T> {
    fn drop(&mut self) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let permit = self.permit.take();
        let (Some(mut io), Ok(rt)) = (self.io.take(), tokio::runtime::Handle::try_current()) else {
            return;
        };
        rt.spawn(async move {
            let _ = tokio::time::timeout(LINGER_TIMEOUT, async {
                let _ = io.shutdown().await;
                let mut buf = [0u8; 4096];
                let mut total = 0;
                while total < LINGER_MAX_BYTES {
                    match io.read(&mut buf).await {
                        Ok(n) if n > 0 => total += n,
                        _ => break,
                    }
                }
            })
            .await;
            drop(io);
            drop(permit);
        });
    }
}

/// Inbound streams waiting to be taken; more are refused.
const INBOUND_BACKLOG: usize = 32;

type OpenReply = oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>;

/// A handle to a running session. Clones share the same session.
#[derive(Clone)]
pub struct MuxHandle {
    open_tx: mpsc::Sender<OpenReply>,
    /// Outbound slots. Kept well under yamux's own stream limit: yamux 0.13 ends the whole
    /// session when an open hits that limit, so the cap must refuse the open first.
    slots: Arc<Semaphore>,
    /// Cancelled to ask the session to close, and by the session when it has ended.
    done: CancellationToken,
}

impl MuxHandle {
    /// Opens a new stream to the peer. Fails at once, leaving the session up, when this side
    /// already has its maximum number of streams open.
    pub async fn open(&self) -> io::Result<MuxStream> {
        let slot = self
            .slots
            .clone()
            .try_acquire_owned()
            .map_err(|_| io::Error::new(io::ErrorKind::WouldBlock, "too many open streams"))?;
        let (tx, rx) = oneshot::channel();
        let gone = || io::Error::new(io::ErrorKind::NotConnected, "the tunnel is closed");
        let attempt = async {
            self.open_tx.send(tx).await.map_err(|_| gone())?;
            match rx.await {
                Ok(Ok(s)) => Ok(MuxStream { inner: s.compat(), _slot: Some(slot) }),
                Ok(Err(e)) => Err(io::Error::new(io::ErrorKind::NotConnected, e)),
                Err(_) => Err(gone()),
            }
        };
        match tokio::time::timeout(OPEN_TIMEOUT, attempt).await {
            Ok(r) => r,
            Err(_) => Err(io::Error::new(io::ErrorKind::TimedOut, "opening a stream timed out")),
        }
    }

    /// Asks the session to close. Returns at once; `closed` resolves when it has.
    pub fn close(&self) {
        self.done.cancel();
    }

    /// Resolves once the session is closing or closed.
    pub async fn closed(&self) {
        self.done.cancelled().await
    }

    pub fn is_closed(&self) -> bool {
        self.done.is_cancelled()
    }
}

enum Event {
    Close,
    Ended,
    Opened(OpenReply, Result<yamux::Stream, yamux::ConnectionError>),
    Inbound(yamux::Stream),
}

/// Starts a yamux session over `io`. Returns a handle and the streams the peer opens.
pub fn spawn<T>(io: T, mode: yamux::Mode) -> (MuxHandle, mpsc::Receiver<MuxStream>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    spawn_with_limit(io, mode, DEFAULT_MAX_OUTBOUND)
}

/// Like `spawn`, with at most `max_outbound` streams opened by this side at once. yamux's own
/// limit (which also counts the peer's streams and closed streams not yet cleaned up) is set
/// to twice that plus a margin, so the cap is what refuses an open.
pub fn spawn_with_limit<T>(io: T, mode: yamux::Mode, max_outbound: usize) -> (MuxHandle, mpsc::Receiver<MuxStream>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    spawn_held(io, mode, max_outbound, None)
}

/// Like `spawn_with_limit`; `permit` (a connection slot) is held until the socket is closed,
/// including the time it lingers after the session ends.
pub fn spawn_held<T>(
    io: T,
    mode: yamux::Mode,
    max_outbound: usize,
    permit: Option<OwnedSemaphorePermit>,
) -> (MuxHandle, mpsc::Receiver<MuxStream>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let max_streams = max_outbound * 2 + 16;
    let mut cfg = yamux::Config::default();
    cfg.set_max_num_streams(max_streams);
    // yamux's default lets a session's receive windows grow to 1 GiB in total, so a few slow
    // readers behind a fast sender could make the relay buffer far more than any tunnel needs.
    // Cap the total at the least yamux allows: its 256 KiB default per stream times the stream
    // limit (about 28 MiB at 112 streams). Each stream keeps its default window.
    cfg.set_max_connection_receive_window(Some(connection_window(max_streams)));
    let conn = yamux::Connection::new(Linger { io: Some(io), permit }.compat(), cfg, mode);
    let (open_tx, open_rx) = mpsc::channel(16);
    let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_BACKLOG);
    let done = CancellationToken::new();
    tokio::spawn(drive(conn, open_rx, inbound_tx, done.clone()));
    (MuxHandle { open_tx, slots: Arc::new(Semaphore::new(max_outbound)), done }, inbound_rx)
}

async fn drive<T>(
    mut conn: yamux::Connection<T>,
    mut open_rx: mpsc::Receiver<OpenReply>,
    inbound_tx: mpsc::Sender<MuxStream>,
    done: CancellationToken,
) where
    T: futures::AsyncRead + futures::AsyncWrite + Unpin,
{
    let mut pending: Option<OpenReply> = None;
    let mut open_rx_open = true;
    let mut cancelled = pin!(done.clone().cancelled_owned());
    loop {
        let event = std::future::poll_fn(|cx| {
            if cancelled.as_mut().poll(cx).is_ready() {
                return Poll::Ready(Event::Close);
            }
            if pending.is_none() && open_rx_open {
                match open_rx.poll_recv(cx) {
                    Poll::Ready(Some(reply)) => pending = Some(reply),
                    Poll::Ready(None) => open_rx_open = false,
                    Poll::Pending => {}
                }
            }
            if pending.is_some() {
                if let Poll::Ready(r) = conn.poll_new_outbound(cx) {
                    return Poll::Ready(Event::Opened(pending.take().expect("checked"), r));
                }
            }
            match conn.poll_next_inbound(cx) {
                Poll::Ready(Some(Ok(s))) => Poll::Ready(Event::Inbound(s)),
                Poll::Ready(Some(Err(_))) | Poll::Ready(None) => Poll::Ready(Event::Ended),
                Poll::Pending => Poll::Pending,
            }
        })
        .await;
        match event {
            Event::Close => {
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, std::future::poll_fn(|cx| conn.poll_close(cx))).await;
                break;
            }
            Event::Ended => break,
            Event::Opened(reply, r) => {
                // Only errors that end the session end the loop. `TooManyStreams` is per open;
                // the cap in `MuxHandle::open` keeps it from being reached (see `spawn_with_limit`).
                let fatal = matches!(
                    r,
                    Err(yamux::ConnectionError::Closed
                        | yamux::ConnectionError::Io(_)
                        | yamux::ConnectionError::NoMoreStreamIds
                        | yamux::ConnectionError::Decode(_))
                );
                let _ = reply.send(r);
                if fatal {
                    break;
                }
            }
            // A full backlog, or nobody taking inbound streams, refuses the stream by dropping it.
            Event::Inbound(s) => {
                let _ = inbound_tx.try_send(MuxStream { inner: s.compat(), _slot: None });
            }
        }
    }
    done.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn streams_open_both_ways_and_close_ends_both_sides() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let (client, mut client_in) = spawn(a, yamux::Mode::Client);
        let (server, mut server_in) = spawn(b, yamux::Mode::Server);

        let mut s = server.open().await.unwrap();
        s.write_all(b"from server").await.unwrap();
        let mut got = client_in.recv().await.unwrap();
        let mut buf = [0u8; 11];
        got.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"from server");

        let mut c = client.open().await.unwrap();
        c.write_all(b"hi").await.unwrap();
        let mut got = server_in.recv().await.unwrap();
        let mut buf = [0u8; 2];
        got.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"hi");

        server.close();
        tokio::time::timeout(Duration::from_secs(5), client.closed()).await.unwrap();
        assert!(client.open().await.is_err());
    }

    /// A closed session keeps its connection slot while its socket lingers, and gives it back
    /// once the socket is closed, even if the peer never stops sending.
    #[tokio::test]
    async fn a_closed_session_keeps_its_slot_until_the_socket_is_closed() {
        let slots = Arc::new(Semaphore::new(1));
        let permit = slots.clone().try_acquire_owned().unwrap();
        let (a, mut b) = tokio::io::duplex(1024);
        let (server, _inbound) = spawn_held(a, yamux::Mode::Server, DEFAULT_MAX_OUTBOUND, Some(permit));
        server.close();
        tokio::time::timeout(Duration::from_secs(5), server.closed()).await.unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(slots.available_permits(), 0, "the slot was freed while the socket was still open");
        assert!(slots.clone().try_acquire_owned().is_err());
        // The peer keeps sending far more than the linger reads: the linger stops at its byte cap.
        let writer = tokio::spawn(async move {
            let chunk = [0u8; 4096];
            for _ in 0..(4 * LINGER_MAX_BYTES / 4096) {
                if b.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            b
        });
        let freed = tokio::time::timeout(Duration::from_secs(1), slots.clone().acquire_owned()).await;
        assert!(freed.is_ok(), "the slot was not freed after the byte cap");
        drop(writer);
    }

    #[test]
    fn the_session_window_is_about_28_mib_by_default() {
        let mib = connection_window(DEFAULT_MAX_OUTBOUND * 2 + 16) / (1024 * 1024);
        assert_eq!(mib, 28);
    }

    /// Hitting the stream limit refuses that one open; it must not end the session (a stranger
    /// who knows a label could otherwise close the tunnel with stalled public connections).
    #[tokio::test]
    async fn a_full_session_refuses_the_open_but_stays_up() {
        let (a, b) = tokio::io::duplex(64 * 1024);
        let (_client, mut client_in) = spawn(a, yamux::Mode::Client);
        let (server, _server_in) = spawn_with_limit(b, yamux::Mode::Server, 2);

        let mut first = server.open().await.unwrap();
        let mut second = server.open().await.unwrap();
        first.write_all(b"1").await.unwrap();
        second.write_all(b"2").await.unwrap();
        let mut got_first = client_in.recv().await.unwrap();
        let _got_second = client_in.recv().await.unwrap();

        assert!(server.open().await.is_err(), "a third stream was allowed");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!server.is_closed(), "one refused open closed the whole session");

        // Streams already open keep working.
        first.write_all(b"x").await.unwrap();
        let mut buf = [0u8; 2];
        got_first.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"1x");

        // Once a stream is gone, a new one can be opened.
        drop(second);
        let mut third = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if let Ok(s) = server.open().await {
                    return s;
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no stream could be opened after one closed");
        third.write_all(b"3").await.unwrap();
        let mut got_third = client_in.recv().await.unwrap();
        let mut buf = [0u8; 1];
        got_third.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"3");
        assert!(!server.is_closed());
    }
}
