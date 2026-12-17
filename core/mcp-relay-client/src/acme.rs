//! The certificate for `<label>.mcp.whimbrelapp.com`, issued by ACME with a DNS-01 challenge.
//!
//! [`issue_cert`] makes a fresh P-256 key and a CSR for exactly the label's name (rcgen), opens a fresh
//! ACME account, orders the certificate (instant-acme), and answers the DNS-01 challenge through the
//! Whimbrel Worker: the app cannot write DNS, so [`AcmeTxt::set_txt`] asks the Worker to put the value
//! in `_acme-challenge.<label>.mcp.whimbrelapp.com`. After the record shows up in public DNS
//! ([`Propagation`]) the challenge is set ready. The record is cleared afterwards on success, on error and
//! on a panic; if the issuance future is dropped part way, the clear is spawned on the current tokio
//! runtime (best effort: it needs a runtime that keeps running).
//!
//! The key PEM is returned once, to the app, which keeps it in the system keychain. Nothing here logs
//! it. Errors are plain [`RelayError`] codes and never carry the CA's or the Worker's text.
//!
//! Account keys are not kept: every issuance opens a new ACME account. Let's Encrypt allows plenty of
//! new accounts per address for a certificate that is renewed every couple of months.

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, Instant};

use std::panic::AssertUnwindSafe;

use bytes::Bytes;
use futures::FutureExt;
use instant_acme::{
    Account, AuthorizationStatus, BodyWrapper, BytesResponse, ChallengeType, HttpClient, Identifier,
    NewAccount, NewOrder, OrderStatus, RetryPolicy,
};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, ServerName};
use serde::Deserialize;
use zeroize::Zeroizing;

use crate::tls::{certified_key, LABEL_DOMAIN};
use crate::worker::{http_client, RelayError};

/// Let's Encrypt production: for real use.
pub const LETS_ENCRYPT_PRODUCTION: &str = "https://acme-v02.api.letsencrypt.org/directory";
/// Let's Encrypt staging: for development (its certificates are not trusted by browsers or clients).
pub const LETS_ENCRYPT_STAGING: &str = "https://acme-staging-v02.api.letsencrypt.org/directory";
/// The public DNS-over-HTTPS resolver that is asked whether the challenge record is out yet.
pub const CLOUDFLARE_DOH: &str = "https://cloudflare-dns.com/dns-query";

/// Where the DNS-01 value goes. The Whimbrel Worker in the app ([`crate::WorkerClient`]); a fake in tests.
pub trait AcmeTxt: Sync {
    /// Puts `value` in this device's `_acme-challenge` record, replacing what was there.
    fn set_txt(&self, value: &str) -> impl Future<Output = Result<(), RelayError>> + Send;
    /// Removes the record.
    fn clear_txt(&self) -> impl Future<Output = Result<(), RelayError>> + Send;
    /// The same removal as an owned future that needs nothing borrowed, for when the issuance is dropped
    /// part way and the record must still go (see [`issue_cert`]). `None` when there is no such thing.
    fn clear_txt_detached(&self) -> Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>> {
        None
    }
}

/// How to wait for the challenge record to reach public DNS before the CA is asked to look.
#[derive(Debug, Clone)]
pub enum Propagation {
    /// Wait a fixed time. Zero in tests.
    Fixed(Duration),
    /// Ask a DNS-over-HTTPS resolver (JSON API, `accept: application/dns-json`) every `every` until the
    /// TXT record holds the value, for at most `cap`; then [`RelayError::DnsTimeout`]. Only the record
    /// name and type go in the URL.
    Doh { resolver_url: String, every: Duration, cap: Duration },
}

impl Propagation {
    /// Cloudflare's public resolver, every 5 seconds for at most 2 minutes.
    pub fn cloudflare() -> Propagation {
        Propagation::doh(CLOUDFLARE_DOH)
    }

    /// Another DNS-over-HTTPS JSON resolver, with the same timings as [`Propagation::cloudflare`].
    pub fn doh(resolver_url: &str) -> Propagation {
        Propagation::Doh { resolver_url: resolver_url.to_string(), every: Duration::from_secs(5), cap: Duration::from_secs(120) }
    }
}

/// An issued certificate. No `Debug`: it holds the private key.
pub struct IssuedCert {
    /// PEM chain, leaf first.
    pub cert_chain_pem: String,
    /// PEM (PKCS#8) P-256 private key for the leaf.
    pub key_pem: Zeroizing<String>,
    /// When the leaf stops being valid (Unix seconds).
    pub not_after_unix: u64,
}

/// `<label>.mcp.whimbrelapp.com`, for a label that is already a valid lowercase label.
fn label_name(label: &str) -> Result<String, RelayError> {
    if !relay_proto::is_valid_label(label) {
        return Err(RelayError::BadRequest);
    }
    Ok(format!("{label}.{LABEL_DOMAIN}"))
}

/// An `https://` URL, or `http://` to this computer only (a local test CA or resolver).
fn usable_url(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    match u.scheme() {
        "https" => u.host_str().is_some(),
        "http" => matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")),
        _ => false,
    }
}

/// Issues a certificate for `<label>.mcp.whimbrelapp.com` from the ACME directory at `directory_url`
/// ([`LETS_ENCRYPT_STAGING`] in development, [`LETS_ENCRYPT_PRODUCTION`] for real use).
///
/// Errors: [`RelayError::BadRequest`] for a label that is not a lowercase label or an unusable URL (no
/// call is made); [`RelayError::PlusRequired`], [`RelayError::NotSignedIn`] or [`RelayError::Network`]
/// from the Worker; [`RelayError::DnsTimeout`] when the record never showed up; otherwise
/// [`RelayError::AcmeFailed`]. Once the order has started, the record is cleared before this returns,
/// on success, on error, and on a panic (which is then passed on). If this future is dropped before it
/// finishes, the clear is spawned on the current tokio runtime when there is one. A failure to clear
/// never hides the result.
pub async fn issue_cert<T: AcmeTxt>(
    txt: &T,
    label: &str,
    directory_url: &str,
    propagation: &Propagation,
) -> Result<IssuedCert, RelayError> {
    issue(txt, label, directory_url, propagation, None).await
}

/// [`issue_cert`] from a CA whose directory is served with a certificate from `root_pem` (a local
/// test CA such as Pebble). Not for production.
pub async fn issue_cert_trusting<T: AcmeTxt>(
    txt: &T,
    label: &str,
    directory_url: &str,
    propagation: &Propagation,
    root_pem: &str,
) -> Result<IssuedCert, RelayError> {
    issue(txt, label, directory_url, propagation, Some(root_pem)).await
}

async fn issue<T: AcmeTxt>(
    txt: &T,
    label: &str,
    directory_url: &str,
    propagation: &Propagation,
    root_pem: Option<&str>,
) -> Result<IssuedCert, RelayError> {
    let name = label_name(label)?;
    if !usable_url(directory_url) {
        return Err(RelayError::BadRequest);
    }
    if let Propagation::Doh { resolver_url, .. } = propagation {
        if !usable_url(resolver_url) {
            return Err(RelayError::BadRequest);
        }
    }
    let http = http_client(root_pem)?;
    // From here on the record may be set, so it is cleared on every way out:
    // - success or error: `clear_txt` is awaited below;
    // - a panic inside the order: caught, the record cleared, then the panic passed on;
    // - this future dropped part way (a cancelled command, a timeout around it): `ClearOnDrop` spawns
    //   the owned clear from `clear_txt_detached` on the current tokio runtime.
    // A failed clear is ignored: a stale record is harmless (the next issuance replaces it), and it never
    // replaces the order's own result.
    let guard = ClearOnDrop(txt.clear_txt_detached());
    let result = AssertUnwindSafe(order(txt, &http, &name, directory_url, propagation)).catch_unwind().await;
    let _ = txt.clear_txt().await;
    guard.disarm();
    match result {
        Ok(result) => result,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Spawns the owned clear when dropped while still armed. It needs a tokio runtime that keeps running
/// after the drop (as the app's does); with no runtime, or one that is shutting down, it cannot run.
struct ClearOnDrop(Option<Pin<Box<dyn Future<Output = ()> + Send + 'static>>>);

impl ClearOnDrop {
    fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for ClearOnDrop {
    fn drop(&mut self) {
        if let Some(clear) = self.0.take() {
            if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                runtime.spawn(clear);
            }
        }
    }
}

async fn order<T: AcmeTxt>(
    txt: &T,
    http: &reqwest::Client,
    name: &str,
    directory_url: &str,
    propagation: &Propagation,
) -> Result<IssuedCert, RelayError> {
    const FAILED: RelayError = RelayError::AcmeFailed;
    let (account, _credentials) = Account::builder_with_http(Box::new(ReqwestHttp(http.clone())))
        .create(
            &NewAccount { contact: &[], terms_of_service_agreed: true, only_return_existing: false },
            directory_url.to_string(),
            None,
        )
        .await
        .map_err(|_| FAILED)?;
    let identifiers = [Identifier::Dns(name.to_string())];
    let mut order = account.new_order(&NewOrder::new(&identifiers)).await.map_err(|_| FAILED)?;

    let mut authorizations = order.authorizations();
    while let Some(authz) = authorizations.next().await {
        let mut authz = authz.map_err(|_| FAILED)?;
        match authz.status {
            AuthorizationStatus::Pending => {}
            AuthorizationStatus::Valid => continue,
            _ => return Err(FAILED),
        }
        let mut challenge = authz.challenge(ChallengeType::Dns01).ok_or(FAILED)?;
        let value = challenge.key_authorization().dns_value();
        txt.set_txt(&value).await?;
        wait_for_record(http, propagation, &format!("_acme-challenge.{name}"), &value).await?;
        challenge.set_ready().await.map_err(|_| FAILED)?;
    }

    let polling = RetryPolicy::new().initial_delay(Duration::from_millis(500)).backoff(1.5).timeout(Duration::from_secs(120));
    let status = order.poll_ready(&polling).await.map_err(|_| FAILED)?;
    if status != OrderStatus::Ready {
        return Err(FAILED);
    }

    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).map_err(|_| FAILED)?;
    let mut params = rcgen::CertificateParams::new(vec![name.to_string()]).map_err(|_| FAILED)?;
    // No subject: the default holds a placeholder common name that is not the label's name.
    params.distinguished_name = rcgen::DistinguishedName::new();
    let csr = params.serialize_request(&key).map_err(|_| FAILED)?;
    order.finalize_csr(csr.der()).await.map_err(|_| FAILED)?;
    let cert_chain_pem = order.poll_certificate(&polling).await.map_err(|_| FAILED)?;
    let key_pem = Zeroizing::new(key.serialize_pem());

    let not_after_unix = check_chain(&cert_chain_pem, &key_pem, name)?;
    Ok(IssuedCert { cert_chain_pem, key_pem, not_after_unix })
}

/// Checks that the chain's leaf goes with `key_pem` and is valid for `name`, and returns its notAfter.
fn check_chain(chain_pem: &str, key_pem: &str, name: &str) -> Result<u64, RelayError> {
    const FAILED: RelayError = RelayError::AcmeFailed;
    certified_key(chain_pem, key_pem).map_err(|_| FAILED)?;
    let leaf = CertificateDer::pem_slice_iter(chain_pem.as_bytes()).next().ok_or(FAILED)?.map_err(|_| FAILED)?;
    let server_name = ServerName::try_from(name).map_err(|_| FAILED)?;
    webpki::EndEntityCert::try_from(&leaf)
        .map_err(|_| FAILED)?
        .verify_is_valid_for_subject_name(&server_name)
        .map_err(|_| FAILED)?;
    not_after_unix(&leaf).ok_or(FAILED)
}

async fn wait_for_record(http: &reqwest::Client, propagation: &Propagation, record: &str, value: &str) -> Result<(), RelayError> {
    match propagation {
        Propagation::Fixed(d) => {
            if !d.is_zero() {
                tokio::time::sleep(*d).await;
            }
            Ok(())
        }
        Propagation::Doh { resolver_url, every, cap } => {
            let deadline = Instant::now() + *cap;
            loop {
                // Wait first: a question asked before the record reaches the zone's servers can leave a
                // "no such record" answer in the resolver's cache, and every later poll would read it.
                if Instant::now() + *every > deadline {
                    return Err(RelayError::DnsTimeout);
                }
                tokio::time::sleep(*every).await;
                if doh_has(http, resolver_url, record, value).await {
                    return Ok(());
                }
            }
        }
    }
}

/// Whether the resolver's answer for the TXT `record` holds `value`. Any failure counts as "not yet".
async fn doh_has(http: &reqwest::Client, resolver_url: &str, record: &str, value: &str) -> bool {
    #[derive(Deserialize)]
    struct Answer {
        #[serde(rename = "type")]
        kind: u16,
        data: String,
    }
    #[derive(Deserialize)]
    struct Reply {
        #[serde(rename = "Answer", default)]
        answer: Vec<Answer>,
    }
    let sent = http
        .get(resolver_url)
        .query(&[("name", record), ("type", "TXT")])
        .header(reqwest::header::ACCEPT, "application/dns-json")
        .timeout(Duration::from_secs(10))
        .send()
        .await;
    let Ok(resp) = sent else { return false };
    if !resp.status().is_success() {
        return false;
    }
    let Ok(reply) = resp.json::<Reply>().await else { return false };
    // TXT data comes quoted, and a long value may be split into several quoted strings.
    reply.answer.iter().filter(|a| a.kind == 16).any(|a| a.data.split('"').collect::<String>().trim() == value)
}

/// instant-acme over the same reqwest client as the Worker calls (rustls with ring), so plain `http://`
/// works for a local test CA and no second TLS stack is pulled in.
struct ReqwestHttp(reqwest::Client);

impl HttpClient for ReqwestHttp {
    fn request(
        &self,
        req: http::Request<BodyWrapper<Bytes>>,
    ) -> Pin<Box<dyn Future<Output = Result<BytesResponse, instant_acme::Error>> + Send>> {
        let client = self.0.clone();
        Box::pin(async move {
            let (parts, body) = req.into_parts();
            let body = match http_body_util::BodyExt::collect(body).await {
                Ok(collected) => collected.to_bytes(),
                Err(never) => match never {},
            };
            let resp = client
                .request(parts.method, parts.uri.to_string())
                .headers(parts.headers)
                .body(body)
                .send()
                .await
                .map_err(|e| instant_acme::Error::Other(Box::new(e)))?;
            let mut builder = http::Response::builder().status(resp.status());
            if let Some(h) = builder.headers_mut() {
                h.extend(resp.headers().iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            let bytes = resp.bytes().await.map_err(|e| instant_acme::Error::Other(Box::new(e)))?;
            let (parts, ()) = builder.body(()).map_err(|e| instant_acme::Error::Other(Box::new(e)))?.into_parts();
            Ok(BytesResponse { parts, body: Box::new(bytes) })
        })
    }
}

// ---- notAfter from the leaf (a small DER read; no X.509 parser in the tree) ----

/// One DER element: (tag, contents, rest).
fn tlv(buf: &[u8]) -> Option<(u8, &[u8], &[u8])> {
    let (&tag, rest) = buf.split_first()?;
    let (&first, rest) = rest.split_first()?;
    let (len, rest) = if first < 0x80 {
        (first as usize, rest)
    } else {
        let n = (first & 0x7f) as usize;
        if n == 0 || n > 4 || rest.len() < n {
            return None;
        }
        let len = rest[..n].iter().fold(0usize, |acc, b| (acc << 8) | *b as usize);
        (len, &rest[n..])
    };
    if rest.len() < len {
        return None;
    }
    Some((tag, &rest[..len], &rest[len..]))
}

/// The notAfter of an X.509 certificate, in Unix seconds.
pub(crate) fn not_after_unix(cert_der: &[u8]) -> Option<u64> {
    let (0x30, cert, _) = tlv(cert_der)? else { return None };
    let (0x30, tbs, _) = tlv(cert)? else { return None };
    let mut rest = tbs;
    let (tag, _, r) = tlv(rest)?;
    if tag == 0xa0 {
        rest = r; // [0] version
    }
    for expected in [0x02, 0x30, 0x30] {
        // serialNumber, signature, issuer
        let (tag, _, r) = tlv(rest)?;
        if tag != expected {
            return None;
        }
        rest = r;
    }
    let (0x30, validity, _) = tlv(rest)? else { return None };
    let (_, _, after_before) = tlv(validity)?;
    let (tag, time, _) = tlv(after_before)?;
    parse_time(tag, std::str::from_utf8(time).ok()?)
}

/// UTCTime (`YYMMDDHHMMSSZ`) or GeneralizedTime (`YYYYMMDDHHMMSSZ`), as RFC 5280 requires them.
fn parse_time(tag: u8, s: &str) -> Option<u64> {
    // ASCII first: the slicing below is by byte, and would panic inside a multi-byte character.
    if !s.is_ascii() {
        return None;
    }
    let s = s.strip_suffix('Z')?;
    let (year, rest) = match tag {
        0x17 if s.len() == 12 => {
            let yy: i64 = s[..2].parse().ok()?;
            (if yy < 50 { 2000 + yy } else { 1900 + yy }, &s[2..])
        }
        0x18 if s.len() == 14 => (s[..4].parse().ok()?, &s[4..]),
        _ => return None,
    };
    if !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n = |i: usize| rest[i..i + 2].parse::<i64>().ok();
    let (month, day, hour, min, sec) = (n(0)?, n(2)?, n(4)?, n(6)?, n(8)?);
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || min > 59 || sec > 60 {
        return None;
    }
    let secs = days_from_civil(year, month, day) * 86_400 + hour * 3_600 + min * 60 + sec;
    u64::try_from(secs).ok()
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_days_match_known_dates() {
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
        assert_eq!(days_from_civil(2026, 12, 15), 20_802);
    }

    #[test]
    fn not_after_is_read_from_a_certificate() {
        for (y, m, d) in [(2027, 3, 15), (2049, 12, 31), (2051, 1, 2)] {
            // 2049 is written as UTCTime, 2051 as GeneralizedTime.
            let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
            let mut params = rcgen::CertificateParams::new(vec!["abcdefghijkl.mcp.whimbrelapp.com".to_string()]).unwrap();
            params.not_after = rcgen::date_time_ymd(y, m, d);
            let cert = params.self_signed(&key).unwrap();
            let want = days_from_civil(y as i64, m as i64, d as i64) as u64 * 86_400;
            assert_eq!(not_after_unix(cert.der()), Some(want), "{y}-{m}-{d}");
        }
        assert_eq!(not_after_unix(b"not a certificate"), None);
        assert_eq!(not_after_unix(&[]), None);
    }

    #[test]
    fn a_non_ascii_time_is_refused_without_a_panic() {
        // A multi-byte character across the slice points used for the year.
        assert_eq!(parse_time(0x17, "1\u{e9}101000000Z"), None);
        assert_eq!(parse_time(0x18, "202\u{e9}010100000Z"), None);
        assert_eq!(parse_time(0x17, "\u{e9}0101000000Z"), None);
        assert_eq!(parse_time(0x17, "270315000000Z"), Some(days_from_civil(2027, 3, 15) as u64 * 86_400));
    }

    #[test]
    fn only_lowercase_labels_have_a_name() {
        assert_eq!(label_name("abcdefghij23").unwrap(), "abcdefghij23.mcp.whimbrelapp.com");
        for bad in ["ABCDEFGHIJ23", "abcdefghij2", "abc.example/x", "", "abcdefghij01"] {
            assert_eq!(label_name(bad).err(), Some(RelayError::BadRequest), "{bad}");
        }
    }

    #[test]
    fn urls_must_be_https_or_local() {
        assert!(usable_url(LETS_ENCRYPT_PRODUCTION));
        assert!(usable_url(LETS_ENCRYPT_STAGING));
        assert!(usable_url("http://127.0.0.1:14000/dir"));
        assert!(!usable_url("http://acme.example/dir"));
        assert!(!usable_url("ftp://acme.example/dir"));
        assert!(!usable_url("not a url"));
    }

    #[test]
    fn a_chain_for_another_name_or_key_is_refused() {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params = rcgen::CertificateParams::new(vec!["abcdefghijkl.mcp.whimbrelapp.com".to_string()]).unwrap();
        let cert = params.self_signed(&key).unwrap();
        let key_pem = key.serialize_pem();
        assert!(check_chain(&cert.pem(), &key_pem, "abcdefghijkl.mcp.whimbrelapp.com").is_ok());
        assert_eq!(check_chain(&cert.pem(), &key_pem, "zzzzzzzzzzzz.mcp.whimbrelapp.com"), Err(RelayError::AcmeFailed));
        let other = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        assert_eq!(check_chain(&cert.pem(), &other.serialize_pem(), "abcdefghijkl.mcp.whimbrelapp.com"), Err(RelayError::AcmeFailed));
    }
}
