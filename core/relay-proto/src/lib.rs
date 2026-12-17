//! Wire format shared by the MCP relay and the app's tunnel client.
//!
//! Two parts:
//! - **Tickets.** A short-lived, Ed25519-signed grant that lets one computer hold the tunnel for one
//!   label. `ticket = base64url_nopad(JSON) + "." + base64url_nopad(signature)`, where the signature
//!   covers the ASCII bytes of the first part (the base64url text, not the JSON). The JSON object has
//!   exactly the keys `label`, `account_id`, `device_id`, `exp_unix` and `gen` (both integers).
//!   `gen` is the label's generation: the Worker raises it when a label changes hands or its device is
//!   revoked, and the relay refuses a ticket older than the highest generation it has seen for the label.
//!   The Worker that issues tickets (TypeScript) must produce the same bytes; see the test vector in the tests below.
//! - **Control lines.** After TLS, the client writes `WHIMBREL-RELAY/1 <ticket>\n` and the relay
//!   answers `OK\n` or `ERR <reason>\n`. Then yamux runs over the connection. The first stream the
//!   client opens is the control stream, where it sends `RENEW <ticket>\n` and gets `OK\n` or
//!   `ERR <reason>\n` back.
//!
//! No async runtime and no TLS: this crate only encodes, parses and checks.

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use serde::{Deserialize, Serialize};

/// The protocol name and version sent at the start of the control connection.
pub const PROTOCOL: &str = "WHIMBREL-RELAY/1";

/// Longest control line either side accepts, newline included.
pub const MAX_LINE: usize = 4096;

/// `ERR` reason: the ticket is malformed, expired or not signed by the ticket key.
pub const ERR_TICKET: &str = "ticket";
/// `ERR` reason: a renewal named a different label from the tunnel's.
pub const ERR_LABEL: &str = "label";
/// `ERR` reason: the line is not one the relay expected.
pub const ERR_PROTOCOL: &str = "protocol";
/// `ERR` reason: the ticket's generation is lower than one the relay has already seen for the label.
pub const ERR_STALE: &str = "stale";

/// Length of a label: 12 characters of lowercase base32 (`a`-`z`, `2`-`7`).
pub const LABEL_LEN: usize = 12;

/// A grant for one computer to hold the tunnel for `label` until `exp_unix`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Ticket {
    pub label: String,
    pub account_id: String,
    pub device_id: String,
    pub exp_unix: u64,
    /// The label's generation when the ticket was issued.
    pub gen: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TicketError {
    /// Not `payload.signature`, bad base64 or bad JSON.
    Malformed,
    /// The signature does not match the ticket key.
    BadSignature,
    /// `exp_unix` is now or in the past.
    Expired,
    /// The label is not 12 characters of `[a-z2-7]`.
    BadLabel,
}

impl std::fmt::Display for TicketError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let s = match self {
            TicketError::Malformed => "malformed ticket",
            TicketError::BadSignature => "bad ticket signature",
            TicketError::Expired => "expired ticket",
            TicketError::BadLabel => "bad label in ticket",
        };
        f.write_str(s)
    }
}

impl std::error::Error for TicketError {}

/// True when `label` is exactly 12 characters of `[a-z2-7]`.
pub fn is_valid_label(label: &str) -> bool {
    label.len() == LABEL_LEN && label.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b))
}

/// Signs `t` with `key` and returns the ticket string.
pub fn encode_ticket(t: &Ticket, key: &SigningKey) -> String {
    // Field order in the struct fixes the JSON key order; serde_json writes it compact.
    let json = serde_json::to_vec(t).expect("a ticket always serializes");
    let payload = URL_SAFE_NO_PAD.encode(json);
    let sig = key.sign(payload.as_bytes());
    format!("{payload}.{}", URL_SAFE_NO_PAD.encode(sig.to_bytes()))
}

/// Checks the signature, the label and the expiry, and returns the ticket.
/// The JSON's key order and whitespace do not matter.
pub fn verify_ticket(s: &str, key: &VerifyingKey, now_unix: u64) -> Result<Ticket, TicketError> {
    let mut parts = s.split('.');
    let (Some(payload), Some(sig), None) = (parts.next(), parts.next(), parts.next()) else {
        return Err(TicketError::Malformed);
    };
    if payload.is_empty() || sig.is_empty() {
        return Err(TicketError::Malformed);
    }
    // Decode both parts first so a format error is reported as one, then check the
    // signature before looking inside the JSON.
    let json = URL_SAFE_NO_PAD.decode(payload).map_err(|_| TicketError::Malformed)?;
    let sig = URL_SAFE_NO_PAD.decode(sig).map_err(|_| TicketError::Malformed)?;
    let sig: [u8; 64] = sig.try_into().map_err(|_| TicketError::Malformed)?;
    key.verify_strict(payload.as_bytes(), &Signature::from_bytes(&sig))
        .map_err(|_| TicketError::BadSignature)?;
    let t: Ticket = serde_json::from_slice(&json).map_err(|_| TicketError::Malformed)?;
    if !is_valid_label(&t.label) {
        return Err(TicketError::BadLabel);
    }
    if t.exp_unix <= now_unix {
        return Err(TicketError::Expired);
    }
    Ok(t)
}

/// Removes one trailing `\n` and refuses any other line break.
fn one_line(line: &str) -> Result<&str, LineError> {
    let body = line.strip_suffix('\n').unwrap_or(line);
    if body.bytes().any(|b| b == b'\n' || b == b'\r') {
        return Err(LineError::Malformed);
    }
    Ok(body)
}

/// A ticket argument: non-empty base64url text and dots, nothing else.
fn ticket_arg(arg: &str) -> Result<&str, LineError> {
    let ok = !arg.is_empty()
        && arg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.');
    if ok {
        Ok(arg)
    } else {
        Err(LineError::Malformed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LineError {
    /// The line is not the expected command, or its argument is missing or has spaces.
    Malformed,
}

impl std::fmt::Display for LineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("malformed control line")
    }
}

impl std::error::Error for LineError {}

/// A reply from the relay: `OK` or `ERR <reason>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reply {
    Ok,
    Err(String),
}

/// `WHIMBREL-RELAY/1 <ticket>\n`
pub fn encode_hello(ticket: &str) -> String {
    format!("{PROTOCOL} {ticket}\n")
}

/// Parses a hello line (with or without its trailing `\n`) and returns the ticket text.
pub fn parse_hello(line: &str) -> Result<&str, LineError> {
    let rest = one_line(line)?
        .strip_prefix(PROTOCOL)
        .and_then(|r| r.strip_prefix(' '))
        .ok_or(LineError::Malformed)?;
    ticket_arg(rest)
}

/// `RENEW <ticket>\n`
pub fn encode_renew(ticket: &str) -> String {
    format!("RENEW {ticket}\n")
}

/// Parses a renew line (with or without its trailing `\n`) and returns the ticket text.
pub fn parse_renew(line: &str) -> Result<&str, LineError> {
    let rest = one_line(line)?.strip_prefix("RENEW ").ok_or(LineError::Malformed)?;
    ticket_arg(rest)
}

/// `OK\n` or `ERR <reason>\n`. A reason is one word; anything that would break the line is replaced.
pub fn encode_reply(r: &Reply) -> String {
    match r {
        Reply::Ok => "OK\n".to_string(),
        Reply::Err(reason) if reason.is_empty() => "ERR unknown\n".to_string(),
        Reply::Err(reason) => {
            let word: String = reason
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
                .collect();
            format!("ERR {word}\n")
        }
    }
}

/// Parses `OK` or `ERR <reason>` (with or without the trailing `\n`).
pub fn parse_reply(line: &str) -> Result<Reply, LineError> {
    let body = one_line(line)?;
    if body == "OK" {
        return Ok(Reply::Ok);
    }
    let reason = body.strip_prefix("ERR ").ok_or(LineError::Malformed)?;
    if reason.is_empty() || reason.contains(' ') {
        return Err(LineError::Malformed);
    }
    Ok(Reply::Err(reason.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_900_000_000;

    fn key(seed: u8) -> SigningKey {
        SigningKey::from_bytes(&[seed; 32])
    }

    fn ticket(label: &str, exp_unix: u64) -> Ticket {
        ticket_gen(label, exp_unix, 0)
    }

    fn ticket_gen(label: &str, exp_unix: u64, gen: u64) -> Ticket {
        Ticket {
            label: label.into(),
            account_id: "acct_123".into(),
            device_id: "dev_456".into(),
            exp_unix,
            gen,
        }
    }

    fn b64(bytes: &[u8]) -> String {
        URL_SAFE_NO_PAD.encode(bytes)
    }

    /// Signs an arbitrary payload text the way the Worker does, for tests that need odd JSON.
    fn sign_raw(json: &str, k: &SigningKey) -> String {
        let payload = b64(json.as_bytes());
        let sig = k.sign(payload.as_bytes());
        format!("{payload}.{}", b64(&sig.to_bytes()))
    }

    #[test]
    fn a_signed_ticket_verifies() {
        let k = key(1);
        let t = ticket("abcdefghij23", NOW + 300);
        let s = encode_ticket(&t, &k);
        assert_eq!(verify_ticket(&s, &k.verifying_key(), NOW), Ok(t));
    }

    #[test]
    fn an_expired_ticket_is_refused() {
        let k = key(1);
        let s = encode_ticket(&ticket("abcdefghij23", NOW), &k);
        assert_eq!(verify_ticket(&s, &k.verifying_key(), NOW), Err(TicketError::Expired));
        assert_eq!(verify_ticket(&s, &k.verifying_key(), NOW + 1), Err(TicketError::Expired));
        assert!(verify_ticket(&s, &k.verifying_key(), NOW - 1).is_ok());
    }

    #[test]
    fn a_ticket_signed_by_another_key_is_refused() {
        let s = encode_ticket(&ticket("abcdefghij23", NOW + 300), &key(1));
        assert_eq!(
            verify_ticket(&s, &key(2).verifying_key(), NOW),
            Err(TicketError::BadSignature)
        );
    }

    #[test]
    fn a_tampered_label_is_refused() {
        let k = key(1);
        let s = encode_ticket(&ticket("abcdefghij23", NOW + 300), &k);
        let (_, sig) = s.split_once('.').unwrap();
        let forged_json =
            r#"{"label":"zzzzzzzzzzzz","account_id":"acct_123","device_id":"dev_456","exp_unix":1900000300,"gen":0}"#;
        let forged = format!("{}.{sig}", b64(forged_json.as_bytes()));
        assert_eq!(
            verify_ticket(&forged, &k.verifying_key(), NOW),
            Err(TicketError::BadSignature)
        );
    }

    /// The fixed vector the ticket Worker (TypeScript) must reproduce byte for byte.
    /// Seed: 32 bytes of 0x07. Payload JSON (compact, this key order):
    /// {"label":"abcdefghij23","account_id":"acct_123","device_id":"dev_456","exp_unix":1900000300,"gen":2}
    #[test]
    fn the_ticket_test_vector_is_stable() {
        // Regenerated for the `gen` key; the Worker's WebCrypto test must reproduce it (Ed25519 is deterministic).
        const VECTOR: &str = "eyJsYWJlbCI6ImFiY2RlZmdoaWoyMyIsImFjY291bnRfaWQiOiJhY2N0XzEyMyIsImRldmljZV9pZCI6ImRldl80NTYiLCJleHBfdW5peCI6MTkwMDAwMDMwMCwiZ2VuIjoyfQ.k3o43bxXGU0w_2Qtygme2F-YibB_jjRfbuHViIMjLedzRhLDndR0Y42zeUYOxXEQVt9WgCP5LBrCxGDLQ95lCQ";
        let k = key(7);
        let t = ticket_gen("abcdefghij23", 1_900_000_300, 2);
        assert_eq!(encode_ticket(&t, &k), VECTOR);
        assert_eq!(verify_ticket(VECTOR, &k.verifying_key(), NOW), Ok(t));
    }

    #[test]
    fn a_ticket_carries_its_generation() {
        let k = key(1);
        let s = encode_ticket(&ticket_gen("abcdefghij23", NOW + 300, 41), &k);
        assert_eq!(verify_ticket(&s, &k.verifying_key(), NOW).unwrap().gen, 41);
        let (payload, _) = s.split_once('.').unwrap();
        let json = String::from_utf8(URL_SAFE_NO_PAD.decode(payload).unwrap()).unwrap();
        assert!(json.ends_with(r#","gen":41}"#), "{json}");
        // A ticket without a generation, or with an unknown key, is refused.
        let no_gen = sign_raw(r#"{"label":"abcdefghij23","account_id":"a","device_id":"d","exp_unix":1900000300}"#, &k);
        assert_eq!(verify_ticket(&no_gen, &k.verifying_key(), NOW), Err(TicketError::Malformed));
        let extra = sign_raw(r#"{"label":"abcdefghij23","account_id":"a","device_id":"d","exp_unix":1900000300,"gen":1,"x":1}"#, &k);
        assert_eq!(verify_ticket(&extra, &k.verifying_key(), NOW), Err(TicketError::Malformed));
    }

    #[test]
    fn key_order_and_whitespace_do_not_matter() {
        let k = key(1);
        let json = "{ \"exp_unix\" : 1900000300,\n \"device_id\":\"dev_456\", \"label\":\"abcdefghij23\", \"account_id\":\"acct_123\", \"gen\":0 }";
        let s = sign_raw(json, &k);
        assert_eq!(
            verify_ticket(&s, &k.verifying_key(), NOW),
            Ok(ticket("abcdefghij23", NOW + 300))
        );
    }

    #[test]
    fn a_malformed_ticket_is_refused() {
        let k = key(1);
        let vk = k.verifying_key();
        let good = encode_ticket(&ticket("abcdefghij23", NOW + 300), &k);
        let (payload, sig) = good.split_once('.').unwrap();
        for bad in [
            String::new(),
            "no-dot".to_string(),
            format!("{payload}.{sig}.extra"),
            format!("{payload}."),
            format!(".{sig}"),
            format!("{payload}=.{sig}"),
            format!("{payload}.{sig}=="),
            format!("{payload}.{}", b64(&[1, 2, 3])),
            sign_raw("not json", &k),
            sign_raw(r#"{"label":"abcdefghij23","account_id":"a","device_id":"d","gen":0}"#, &k),
            sign_raw(r#"{"label":"abcdefghij23","account_id":"a","device_id":"d","exp_unix":"1900000300","gen":0}"#, &k),
            sign_raw(r#"{"label":"abcdefghij23","account_id":"a","device_id":"d","exp_unix":-1,"gen":0}"#, &k),
        ] {
            assert_eq!(verify_ticket(&bad, &vk, NOW), Err(TicketError::Malformed), "{bad:?}");
        }
        // A bad signature over a good payload is a signature error, not a format error.
        let other = encode_ticket(&ticket("abcdefghij23", NOW + 300), &key(2));
        let (_, other_sig) = other.split_once('.').unwrap();
        assert_eq!(
            verify_ticket(&format!("{payload}.{other_sig}"), &vk, NOW),
            Err(TicketError::BadSignature)
        );
    }

    #[test]
    fn a_signed_ticket_with_a_bad_label_is_refused() {
        let k = key(1);
        for label in ["ABCDEFGHIJ23", "abcdefghij2", "abcdefghij234", "abcdefghij01", "abc.efghij23", ""] {
            let s = encode_ticket(&ticket(label, NOW + 300), &k);
            assert_eq!(verify_ticket(&s, &k.verifying_key(), NOW), Err(TicketError::BadLabel), "{label:?}");
        }
    }

    #[test]
    fn labels_are_twelve_base32_characters() {
        assert!(is_valid_label("abcdefghij23"));
        assert!(is_valid_label("234567234567"));
        assert!(is_valid_label("zzzzzzzzzzzz"));
        assert!(!is_valid_label("abcdefghij2"));
        assert!(!is_valid_label("abcdefghij234"));
        assert!(!is_valid_label("abcdefghij18"));
        assert!(!is_valid_label("Abcdefghij23"));
        assert!(!is_valid_label("abcdefghij2-"));
        assert!(!is_valid_label("abcdéfghij2"));
        assert!(!is_valid_label(""));
    }

    #[test]
    fn hello_lines_round_trip() {
        assert_eq!(encode_hello("t.s"), "WHIMBREL-RELAY/1 t.s\n");
        assert_eq!(parse_hello("WHIMBREL-RELAY/1 t.s\n"), Ok("t.s"));
        assert_eq!(parse_hello("WHIMBREL-RELAY/1 t.s"), Ok("t.s"));
        for bad in [
            "",
            "\n",
            "WHIMBREL-RELAY/1\n",
            "WHIMBREL-RELAY/1 \n",
            "WHIMBREL-RELAY/2 t.s\n",
            "WHIMBREL-RELAY/1 t.s extra\n",
            "WHIMBREL-RELAY/1  t.s\n",
            "WHIMBREL-RELAY/1 t.s\r\n",
            "RENEW t.s\n",
            "WHIMBREL-RELAY/1 t.s\n\n",
        ] {
            assert_eq!(parse_hello(bad), Err(LineError::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn renew_lines_round_trip() {
        assert_eq!(encode_renew("t.s"), "RENEW t.s\n");
        assert_eq!(parse_renew("RENEW t.s\n"), Ok("t.s"));
        assert_eq!(parse_renew("RENEW t.s"), Ok("t.s"));
        for bad in ["", "RENEW\n", "RENEW \n", "renew t.s\n", "RENEW t.s x\n", "WHIMBREL-RELAY/1 t.s\n"] {
            assert_eq!(parse_renew(bad), Err(LineError::Malformed), "{bad:?}");
        }
    }

    #[test]
    fn replies_round_trip() {
        assert_eq!(encode_reply(&Reply::Ok), "OK\n");
        assert_eq!(encode_reply(&Reply::Err(ERR_TICKET.into())), "ERR ticket\n");
        assert_eq!(encode_reply(&Reply::Err("two words\nand more".into())), "ERR two_words_and_more\n");
        assert_eq!(encode_reply(&Reply::Err(String::new())), "ERR unknown\n");
        assert_eq!(parse_reply("OK\n"), Ok(Reply::Ok));
        assert_eq!(parse_reply("OK"), Ok(Reply::Ok));
        assert_eq!(parse_reply("ERR ticket\n"), Ok(Reply::Err("ticket".into())));
        for bad in ["", "ok\n", "OK x\n", "ERR\n", "ERR \n", "ERR a b\n", "NOPE\n"] {
            assert_eq!(parse_reply(bad), Err(LineError::Malformed), "{bad:?}");
        }
    }
}
