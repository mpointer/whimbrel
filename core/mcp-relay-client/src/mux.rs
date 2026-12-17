//! The computer's yamux session over the control connection, driven by one task.
//!
//! The same shape and settings as the relay's `relay/src/mux.rs`, in client mode: yamux 0.13's
//! `Connection` only makes progress while someone polls it, so one task owns it and polls the
//! relay's new streams, this side's open requests and the close signal together. Everything
//! else (writing RENEW, serving streams) happens in other tasks, through the stream handles.

use std::future::Future;
use std::io;
use std::pin::{pin, Pin};
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::{mpsc, oneshot};
use tokio_util::compat::{Compat, FuturesAsyncReadCompatExt, TokioAsyncReadCompatExt};
use tokio_util::sync::CancellationToken;

/// The relay's per-tunnel cap on the streams it opens (relay/src/mux.rs `DEFAULT_MAX_OUTBOUND`).
const RELAY_MAX_STREAMS: usize = 48;
/// yamux's own stream limit, as the relay sets it: twice the cap plus a margin (112).
const MAX_STREAMS: usize = RELAY_MAX_STREAMS * 2 + 16;
/// yamux's initial receive window per stream (not configurable).
const YAMUX_DEFAULT_WINDOW: usize = 256 * 1024;
/// The whole session's receive window: the per-stream default times the stream limit (28 MiB),
/// the same as the relay's, so neither side buffers more than the other expects.
const CONNECTION_WINDOW: usize = MAX_STREAMS * YAMUX_DEFAULT_WINDOW;
/// How long closing may spend flushing before the socket is dropped.
const CLOSE_TIMEOUT: Duration = Duration::from_secs(2);
/// New streams waiting to be taken. More than the relay can open at once, so none is refused.
const INBOUND_BACKLOG: usize = MAX_STREAMS;

/// One yamux stream, with tokio's I/O traits.
pub(crate) struct MuxStream {
    inner: Compat<yamux::Stream>,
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

type OpenReply = oneshot::Sender<Result<yamux::Stream, yamux::ConnectionError>>;

/// A handle to the running session.
pub(crate) struct MuxHandle {
    open_tx: mpsc::Sender<OpenReply>,
    /// Cancelled to ask the session to close, and by the session when it has ended.
    done: CancellationToken,
}

impl MuxHandle {
    /// Opens a stream to the relay.
    pub(crate) async fn open(&self) -> io::Result<MuxStream> {
        let gone = || io::Error::new(io::ErrorKind::NotConnected, "the tunnel is closed");
        let (tx, rx) = oneshot::channel();
        self.open_tx.send(tx).await.map_err(|_| gone())?;
        match rx.await {
            Ok(Ok(s)) => Ok(MuxStream { inner: s.compat() }),
            Ok(Err(e)) => Err(io::Error::new(io::ErrorKind::NotConnected, e)),
            Err(_) => Err(gone()),
        }
    }

    /// Asks the session to close. Returns at once; `closed` resolves when it has.
    pub(crate) fn close(&self) {
        self.done.cancel();
    }

    /// Resolves once the session is closing or closed.
    pub(crate) async fn closed(&self) {
        self.done.cancelled().await
    }
}

enum Event {
    Close,
    Ended,
    Opened(OpenReply, Result<yamux::Stream, yamux::ConnectionError>),
    Inbound(yamux::Stream),
}

/// Starts a client-mode yamux session over `io`. Returns a handle and the streams the relay opens.
pub(crate) fn spawn<T>(io: T) -> (MuxHandle, mpsc::Receiver<MuxStream>)
where
    T: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let mut cfg = yamux::Config::default();
    cfg.set_max_num_streams(MAX_STREAMS);
    cfg.set_max_connection_receive_window(Some(CONNECTION_WINDOW));
    let conn = yamux::Connection::new(io.compat(), cfg, yamux::Mode::Client);
    let (open_tx, open_rx) = mpsc::channel(4);
    let (inbound_tx, inbound_rx) = mpsc::channel(INBOUND_BACKLOG);
    let done = CancellationToken::new();
    tokio::spawn(drive(conn, open_rx, inbound_tx, done.clone()));
    (MuxHandle { open_tx, done }, inbound_rx)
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
            // A full backlog refuses the stream by dropping it; the relay caps streams below it.
            Event::Inbound(s) => {
                let _ = inbound_tx.try_send(MuxStream { inner: s.compat() });
            }
        }
    }
    done.cancel();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_windows_match_the_relays() {
        assert_eq!(MAX_STREAMS, 112);
        assert_eq!(CONNECTION_WINDOW / (1024 * 1024), 28);
    }
}
