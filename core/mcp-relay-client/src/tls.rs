//! TLS on the computer.
//!
//! - **Public side.** Each stream the relay opens carries a cloud client's TLS session for
//!   `<label>.mcp.whimbrelapp.com`, and it ends here. The certificate sits behind a
//!   [`ResolvesServerCert`] that can be swapped while the tunnel stays up. A server name other
//!   than this computer's own label name gets no certificate, so its handshake fails.
//! - **Control side.** The tunnel itself runs over TLS to the relay's control address, checked
//!   against the public web roots (or a root store the caller gives, for tests).
//!
//! rustls with the ring provider throughout; protocol versions are rustls's safe defaults
//! (TLS 1.2 and 1.3).

use std::fmt;
use std::sync::{Arc, RwLock};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls::{ClientConfig, RootCertStore, ServerConfig};

/// Labels are served as `<label>.<LABEL_DOMAIN>`.
pub const LABEL_DOMAIN: &str = "mcp.whimbrelapp.com";

pub(crate) fn provider() -> Arc<CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// `<label>.<LABEL_DOMAIN>`.
pub(crate) fn label_host(label: &str) -> String {
    format!("{}.{LABEL_DOMAIN}", label.trim().to_ascii_lowercase())
}

/// Why a certificate and key could not be used. The text is shown to the user as is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CertError(pub &'static str);

/// Parses the PEM chain and key and checks that the key belongs to the first certificate.
pub(crate) fn certified_key(chain_pem: &str, key_pem: &str) -> Result<Arc<CertifiedKey>, CertError> {
    const BAD_CERT: CertError = CertError("the certificate could not be read");
    let chain: Vec<CertificateDer<'static>> =
        CertificateDer::pem_slice_iter(chain_pem.as_bytes()).collect::<Result<_, _>>().map_err(|_| BAD_CERT)?;
    if chain.is_empty() {
        return Err(BAD_CERT);
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes())
        .map_err(|_| CertError("the private key could not be read"))?;
    match CertifiedKey::from_der(chain, key, &provider()) {
        Ok(k) => Ok(Arc::new(k)),
        Err(rustls::Error::InconsistentKeys(_)) => Err(CertError("the private key does not match the certificate")),
        Err(rustls::Error::InvalidCertificate(_)) => Err(BAD_CERT),
        Err(_) => Err(CertError("the private key could not be used")),
    }
}

/// The certificate for this computer's label name, swappable while connections are served.
pub(crate) struct LabelCert {
    current: RwLock<Option<Served>>,
}

#[derive(Clone)]
struct Served {
    host: String,
    key: Arc<CertifiedKey>,
}

impl LabelCert {
    pub(crate) fn new() -> LabelCert {
        LabelCert { current: RwLock::new(None) }
    }

    /// Serves `key` for `<label>.<LABEL_DOMAIN>` from the next handshake on.
    pub(crate) fn set(&self, label: &str, key: Arc<CertifiedKey>) {
        let served = Served { host: label_host(label), key };
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = Some(served);
    }

    /// Serves nothing: every handshake fails.
    pub(crate) fn clear(&self) {
        *self.current.write().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

// The resolver trait wants Debug; never print the key.
impl fmt::Debug for LabelCert {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("LabelCert")
    }
}

impl ResolvesServerCert for LabelCert {
    fn resolve(&self, hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        let name = hello.server_name()?;
        let served = self.current.read().unwrap_or_else(|e| e.into_inner()).clone()?;
        names_match(name, &served.host).then_some(served.key)
    }
}

/// DNS names compare without regard to ASCII case or a trailing dot.
fn names_match(sni: &str, host: &str) -> bool {
    sni.trim_end_matches('.').eq_ignore_ascii_case(host)
}

/// The public side's TLS: the swappable label certificate, HTTP/2 and HTTP/1.1 by ALPN.
pub(crate) fn public_server_config(cert: Arc<LabelCert>) -> Arc<ServerConfig> {
    let mut cfg = ServerConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()
        .expect("ring supports the default protocol versions")
        .with_no_client_auth()
        .with_cert_resolver(cert);
    cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Arc::new(cfg)
}

/// The control side's TLS: `roots`, or the public web roots when `None`.
pub(crate) fn control_client_config(roots: Option<Arc<RootCertStore>>) -> Arc<ClientConfig> {
    let roots = roots.unwrap_or_else(|| Arc::new(RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() }));
    Arc::new(
        ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .expect("ring supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_compare_without_case_or_a_trailing_dot() {
        let host = label_host("abcdefghij23");
        assert_eq!(host, "abcdefghij23.mcp.whimbrelapp.com");
        assert!(names_match("abcdefghij23.mcp.whimbrelapp.com", &host));
        assert!(names_match("ABCDEFGHIJ23.MCP.whimbrelapp.com.", &host));
        for other in [
            "zzzzzzzzzzzz.mcp.whimbrelapp.com",
            "mcp.whimbrelapp.com",
            "x.abcdefghij23.mcp.whimbrelapp.com",
            "abcdefghij23.mcp.whimbrelapp.com.evil.example",
            "abcdefghij23.example.com",
            "",
        ] {
            assert!(!names_match(other, &host), "{other}");
        }
    }

    #[test]
    fn a_bad_pem_or_a_mismatched_key_is_refused() {
        let a = rcgen::generate_simple_self_signed(vec!["abcdefghij23.mcp.whimbrelapp.com".into()]).unwrap();
        let b = rcgen::generate_simple_self_signed(vec!["abcdefghij23.mcp.whimbrelapp.com".into()]).unwrap();
        let (cert, key) = (a.cert.pem(), a.signing_key.serialize_pem());
        assert!(certified_key(&cert, &key).is_ok());
        assert_eq!(certified_key("nope", &key).unwrap_err().0, "the certificate could not be read");
        assert_eq!(certified_key(&cert, "nope").unwrap_err().0, "the private key could not be read");
        assert_eq!(
            certified_key(&cert, &b.signing_key.serialize_pem()).unwrap_err().0,
            "the private key does not match the certificate"
        );
    }
}
