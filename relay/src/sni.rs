//! Read the server name from a TLS ClientHello without decrypting anything.
//!
//! This module has no TLS library dependency. It only walks the plaintext
//! record and handshake framing far enough to find the `server_name`
//! extension, and hands back every byte it consumed so the caller can replay
//! them to the real destination.

use std::io;
use tokio::io::{AsyncRead, AsyncReadExt};

/// Largest number of bytes the relay will buffer while looking for the name.
pub const MAX_HELLO: usize = 16 * 1024;

#[derive(Debug)]
pub enum SniError {
    /// The hello is larger than the allowed maximum.
    TooLarge,
    /// The bytes are not a TLS ClientHello.
    NotTls,
    /// A valid ClientHello with no server name.
    NoSni,
    /// The peer closed the connection before the hello was complete.
    Eof,
    Io(io::Error),
}

impl From<io::Error> for SniError {
    fn from(e: io::Error) -> Self {
        if e.kind() == io::ErrorKind::UnexpectedEof {
            SniError::Eof
        } else {
            SniError::Io(e)
        }
    }
}

const RECORD_HANDSHAKE: u8 = 22;
const HANDSHAKE_CLIENT_HELLO: u8 = 1;
const EXT_SERVER_NAME: u16 = 0;

/// Reads TLS records from `r` until the ClientHello is complete, up to `max`
/// bytes in total. Returns every byte read (to replay) and the lowercase
/// server name.
pub async fn read_client_hello<R: AsyncRead + Unpin>(
    r: &mut R,
    max: usize,
) -> Result<(Vec<u8>, String), SniError> {
    let mut raw: Vec<u8> = Vec::new();
    let mut handshake: Vec<u8> = Vec::new();
    loop {
        let mut header = [0u8; 5];
        r.read_exact(&mut header).await?;
        raw.extend_from_slice(&header);
        if header[0] != RECORD_HANDSHAKE || header[1] != 3 {
            return Err(SniError::NotTls);
        }
        let len = u16::from_be_bytes([header[3], header[4]]) as usize;
        if len == 0 {
            return Err(SniError::NotTls);
        }
        if raw.len() + len > max {
            return Err(SniError::TooLarge);
        }
        let start = raw.len();
        raw.resize(start + len, 0);
        r.read_exact(&mut raw[start..]).await?;
        handshake.extend_from_slice(&raw[start..]);

        match parse_hello(&handshake, max)? {
            Parsed::Done(name) => return Ok((raw, name)),
            Parsed::NeedMore => continue,
        }
    }
}

enum Parsed {
    Done(String),
    NeedMore,
}

fn parse_hello(hs: &[u8], max: usize) -> Result<Parsed, SniError> {
    if hs.len() < 4 {
        return Ok(Parsed::NeedMore);
    }
    if hs[0] != HANDSHAKE_CLIENT_HELLO {
        return Err(SniError::NotTls);
    }
    let body_len = ((hs[1] as usize) << 16) | ((hs[2] as usize) << 8) | hs[3] as usize;
    if body_len + 4 > max {
        return Err(SniError::TooLarge);
    }
    if hs.len() < 4 + body_len {
        return Ok(Parsed::NeedMore);
    }
    let mut c = Cursor(&hs[4..4 + body_len]);
    c.skip(2)?; // legacy_version
    c.skip(32)?; // random
    let sid = c.u8()? as usize;
    c.skip(sid)?;
    let cs = c.u16()? as usize;
    c.skip(cs)?;
    let comp = c.u8()? as usize;
    c.skip(comp)?;
    if c.0.is_empty() {
        return Err(SniError::NoSni);
    }
    let ext_len = c.u16()? as usize;
    let mut exts = Cursor(c.take(ext_len)?);
    while !exts.0.is_empty() {
        let ty = exts.u16()?;
        let len = exts.u16()? as usize;
        let data = exts.take(len)?;
        if ty == EXT_SERVER_NAME {
            return server_name(data).map(Parsed::Done);
        }
    }
    Err(SniError::NoSni)
}

fn server_name(data: &[u8]) -> Result<String, SniError> {
    let mut c = Cursor(data);
    let list_len = c.u16()? as usize;
    let mut list = Cursor(c.take(list_len)?);
    while !list.0.is_empty() {
        let name_type = list.u8()?;
        let len = list.u16()? as usize;
        let name = list.take(len)?;
        if name_type == 0 {
            return normalize(name);
        }
    }
    Err(SniError::NoSni)
}

fn normalize(name: &[u8]) -> Result<String, SniError> {
    if name.is_empty()
        || !name
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_'))
    {
        return Err(SniError::NotTls);
    }
    let mut s = String::from_utf8_lossy(name).to_ascii_lowercase();
    if s.ends_with('.') {
        s.pop();
    }
    if s.is_empty() {
        return Err(SniError::NotTls);
    }
    Ok(s)
}

struct Cursor<'a>(&'a [u8]);

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], SniError> {
        if self.0.len() < n {
            return Err(SniError::NotTls);
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn skip(&mut self, n: usize) -> Result<(), SniError> {
        self.take(n).map(|_| ())
    }
    fn u8(&mut self) -> Result<u8, SniError> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, SniError> {
        let b = self.take(2)?;
        Ok(u16::from_be_bytes([b[0], b[1]]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, Rng, RngCore, SeedableRng};
    use std::sync::Arc;

    const NAME: &str = "abcdefghijkl.mcp.whimbrelapp.com";

    #[allow(deprecated)]
    fn hello(name: &str, sni: bool) -> Vec<u8> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(rustls::RootCertStore::empty())
            .with_no_client_auth();
        config.enable_sni = sni;
        let server_name = rustls::pki_types::ServerName::try_from(name.to_string()).unwrap();
        let mut conn = rustls::ClientConnection::new(Arc::new(config), server_name).unwrap();
        let mut out = Vec::new();
        conn.write_tls(&mut out).unwrap();
        out
    }

    #[tokio::test]
    async fn reads_sni_from_a_real_hello() {
        let bytes = hello(NAME, true);
        let mut r = &bytes[..];
        let (raw, name) = read_client_hello(&mut r, MAX_HELLO).await.unwrap();
        assert_eq!(name, NAME);
        assert_eq!(raw, bytes);
    }

    #[tokio::test]
    async fn lowercases_and_strips_trailing_dot() {
        let bytes = hello("AbCdEfGhIjKl.MCP.whimbrelapp.com.", true);
        let mut r = &bytes[..];
        let (_, name) = read_client_hello(&mut r, MAX_HELLO).await.unwrap();
        assert_eq!(name, "abcdefghijkl.mcp.whimbrelapp.com");
    }

    #[tokio::test]
    async fn reads_a_hello_split_into_one_byte_writes() {
        let bytes = hello(NAME, true);
        let mut b = tokio_test::io::Builder::new();
        for byte in &bytes {
            b.read(std::slice::from_ref(byte));
        }
        let mut mock = b.build();
        let (raw, name) = read_client_hello(&mut mock, MAX_HELLO).await.unwrap();
        assert_eq!(name, NAME);
        assert_eq!(raw, bytes);
    }

    #[tokio::test]
    async fn reads_a_hello_spanning_two_records() {
        let bytes = hello(NAME, true);
        let payload = &bytes[5..];
        let (a, b) = payload.split_at(40);
        let mut split = Vec::new();
        for part in [a, b] {
            split.extend_from_slice(&[22, 3, 1]);
            split.extend_from_slice(&(part.len() as u16).to_be_bytes());
            split.extend_from_slice(part);
        }
        let mut r = &split[..];
        let (raw, name) = read_client_hello(&mut r, MAX_HELLO).await.unwrap();
        assert_eq!(name, NAME);
        assert_eq!(raw, split);
    }

    #[tokio::test]
    async fn refuses_more_than_max() {
        let mut bytes = vec![22, 3, 1];
        bytes.extend_from_slice(&20_000u16.to_be_bytes());
        bytes.extend_from_slice(&[0u8; 64]);
        let mut r = &bytes[..];
        let err = read_client_hello(&mut r, MAX_HELLO).await.unwrap_err();
        assert!(matches!(err, SniError::TooLarge), "{err:?}");
    }

    #[tokio::test]
    async fn refuses_non_tls() {
        let mut r = &b"GET / HTTP/1.1\r\n"[..];
        let err = read_client_hello(&mut r, MAX_HELLO).await.unwrap_err();
        assert!(matches!(err, SniError::NotTls), "{err:?}");
    }

    #[tokio::test]
    async fn refuses_hello_without_sni() {
        let bytes = hello("127.0.0.1", false);
        let mut r = &bytes[..];
        let err = read_client_hello(&mut r, MAX_HELLO).await.unwrap_err();
        assert!(matches!(err, SniError::NoSni), "{err:?}");
    }

    #[tokio::test]
    async fn truncated_hello_is_eof() {
        let bytes = hello(NAME, true);
        let mut r = &bytes[..bytes.len() / 2];
        let err = read_client_hello(&mut r, MAX_HELLO).await.unwrap_err();
        assert!(matches!(err, SniError::Eof), "{err:?}");
    }

    #[tokio::test]
    async fn garbage_never_panics() {
        let mut rng = StdRng::seed_from_u64(0x57_484d);
        let real = hello(NAME, true);
        for i in 0..10_000 {
            let mut buf = match i % 3 {
                0 => {
                    let mut v = vec![0u8; rng.gen_range(0..300)];
                    rng.fill_bytes(&mut v);
                    v
                }
                1 => {
                    // valid-looking record header, random body
                    let n = rng.gen_range(0..300usize);
                    let mut v = vec![22, 3, 1];
                    v.extend_from_slice(&(n as u16).to_be_bytes());
                    let mut body = vec![0u8; n];
                    rng.fill_bytes(&mut body);
                    if !body.is_empty() {
                        body[0] = 1;
                    }
                    v.extend(body);
                    v
                }
                _ => real.clone(),
            };
            if i % 3 == 2 {
                for _ in 0..rng.gen_range(1..6) {
                    let at = rng.gen_range(0..buf.len());
                    buf[at] = rng.gen();
                }
                if rng.gen_bool(0.3) {
                    buf.truncate(rng.gen_range(0..buf.len()));
                }
            }
            let mut r = &buf[..];
            let _ = read_client_hello(&mut r, MAX_HELLO).await;
        }
    }
}
