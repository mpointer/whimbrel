//! PROXY protocol v2 on the public listener.
//!
//! Behind a proxy that sends the header (Fly's `proxy_proto` handler), the TCP peer is the proxy,
//! not the client. The header carries the real source address; the per-address limit uses it.
//! Only the fixed part and the address block are read; any trailing TLV data is skipped.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use tokio::io::{AsyncRead, AsyncReadExt};

const SIGNATURE: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";
/// Longest header body accepted (addresses plus TLVs). Larger is refused.
const MAX_BODY: usize = 1024;

/// Reads one PROXY v2 header and returns the client's address. `None` for anything else: no
/// signature, a LOCAL command, a family other than TCP over IPv4 or IPv6, or a short read.
/// Reads exactly the header's bytes, so the TLS bytes after it are left in the socket.
pub async fn read_proxy_v2<R: AsyncRead + Unpin>(r: &mut R) -> Option<IpAddr> {
    let mut head = [0u8; 16];
    r.read_exact(&mut head).await.ok()?;
    if head[..12] != SIGNATURE || head[12] != 0x21 {
        // 0x21 is version 2, command PROXY. Version 2 command LOCAL (0x20) has no client.
        return None;
    }
    let len = u16::from_be_bytes([head[14], head[15]]) as usize;
    if len > MAX_BODY {
        return None;
    }
    let mut body = vec![0u8; len];
    r.read_exact(&mut body).await.ok()?;
    match head[13] {
        // TCP over IPv4: source, destination, two ports.
        0x11 if len >= 12 => Some(IpAddr::V4(Ipv4Addr::new(body[0], body[1], body[2], body[3]))),
        // TCP over IPv6.
        0x21 if len >= 36 => {
            let mut a = [0u8; 16];
            a.copy_from_slice(&body[..16]);
            Some(IpAddr::V6(Ipv6Addr::from(a)))
        }
        _ => None,
    }
}

/// Builds a v2 header for a TCP connection from `src`. For tests and tools.
pub fn encode_proxy_v2(src: std::net::SocketAddr) -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    out.push(0x21);
    match src {
        std::net::SocketAddr::V4(a) => {
            out.push(0x11);
            out.extend_from_slice(&12u16.to_be_bytes());
            out.extend_from_slice(&a.ip().octets());
            out.extend_from_slice(&[10, 0, 0, 1]);
            out.extend_from_slice(&a.port().to_be_bytes());
            out.extend_from_slice(&443u16.to_be_bytes());
        }
        std::net::SocketAddr::V6(a) => {
            out.push(0x21);
            out.extend_from_slice(&36u16.to_be_bytes());
            out.extend_from_slice(&a.ip().octets());
            out.extend_from_slice(&[0u8; 16]);
            out.extend_from_slice(&a.port().to_be_bytes());
            out.extend_from_slice(&443u16.to_be_bytes());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn parse(bytes: &[u8]) -> Option<IpAddr> {
        let mut r = bytes;
        read_proxy_v2(&mut r).await
    }

    #[tokio::test]
    async fn ipv4_and_ipv6_sources_are_read() {
        assert_eq!(parse(&encode_proxy_v2("203.0.113.9:5555".parse().unwrap())).await, Some("203.0.113.9".parse().unwrap()));
        assert_eq!(parse(&encode_proxy_v2("[2001:db8::7]:1".parse().unwrap())).await, Some("2001:db8::7".parse().unwrap()));
    }

    #[tokio::test]
    async fn only_the_header_is_consumed() {
        let mut bytes = encode_proxy_v2("203.0.113.9:5555".parse().unwrap());
        bytes.extend_from_slice(b"\x16\x03\x01tls");
        let mut r = &bytes[..];
        assert!(read_proxy_v2(&mut r).await.is_some());
        assert_eq!(r, b"\x16\x03\x01tls");
    }

    #[tokio::test]
    async fn bad_headers_are_refused() {
        let good = encode_proxy_v2("203.0.113.9:5555".parse().unwrap());
        assert_eq!(parse(b"\x16\x03\x01 a tls hello").await, None);
        assert_eq!(parse(&good[..20]).await, None, "short");
        let mut local = good.clone();
        local[12] = 0x20;
        assert_eq!(parse(&local).await, None, "LOCAL");
        let mut udp = good.clone();
        udp[13] = 0x12;
        assert_eq!(parse(&udp).await, None, "not TCP");
        let mut big = good.clone();
        big[14..16].copy_from_slice(&5000u16.to_be_bytes());
        assert_eq!(parse(&big).await, None, "too long");
        let mut small = good;
        small[14..16].copy_from_slice(&4u16.to_be_bytes());
        assert_eq!(parse(&small).await, None, "block shorter than the family needs");
    }
}
