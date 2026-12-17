//! Test only (feature `test-tap`): records every byte the relay forwards for public connections,
//! so a test can show the relay handles ciphertext only. Release builds do not compile this.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

/// A shared buffer of forwarded bytes, in both directions, from every public connection.
#[derive(Clone, Default)]
pub struct Tap(Arc<Mutex<Vec<u8>>>);

impl Tap {
    pub fn new() -> Tap {
        Tap::default()
    }

    /// Everything recorded so far.
    pub fn bytes(&self) -> Vec<u8> {
        self.0.lock().expect("tap lock").clone()
    }

    pub(crate) fn record(&self, b: &[u8]) {
        self.0.lock().expect("tap lock").extend_from_slice(b);
    }
}

/// Wraps the public side of a connection and records what passes through it.
pub(crate) struct TapIo<T> {
    pub(crate) inner: T,
    pub(crate) tap: Tap,
}

impl<T: AsyncRead + Unpin> AsyncRead for TapIo<T> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        if let Poll::Ready(Ok(())) = r {
            let new = buf.filled()[before..].to_vec();
            self.tap.record(&new);
        }
        r
    }
}

impl<T: AsyncWrite + Unpin> AsyncWrite for TapIo<T> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        let r = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = r {
            self.tap.record(&buf[..n]);
        }
        r
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}
