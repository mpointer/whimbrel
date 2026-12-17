//! Relay settings, read from the environment.
//!
//! | Variable | Default | Meaning |
//! |---|---|---|
//! | `RELAY_PUBLIC_ADDR` | `0.0.0.0:443` | where public (cloud client) TLS connections arrive |
//! | `RELAY_CONTROL_ADDR` | `0.0.0.0:8443` | where computers open their tunnels |
//! | `RELAY_DOMAIN` | `mcp.whimbrelapp.com` | labels are `<label>.<RELAY_DOMAIN>` |
//! | `RELAY_TICKET_PUBLIC_KEY` | required | base64 of the 32-byte Ed25519 key that signs tickets |
//! | `RELAY_CONTROL_CERT` | required | PEM certificate chain for the control address |
//! | `RELAY_CONTROL_KEY` | required | PEM private key for that certificate |
//! | `RELAY_PROXY_PROTOCOL` | off | `1` to expect a PROXY protocol v2 header first on both the public and the control address (behind Fly's `proxy_proto`) |
//! `RELAY_PROXY_PROTOCOL=1` trusts the header from any peer, so use it only where the public port
//! and the control port are reachable solely through the proxy.
//!
//! The relay must never be able to terminate TLS for a label name, so the loader refuses a
//! control certificate that names `<RELAY_DOMAIN>`, anything under it, or a wildcard covering it.

use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::VerifyingKey;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};
use rustls::ServerConfig;

use crate::limits::Limits;

pub const DEFAULT_PUBLIC_ADDR: &str = "0.0.0.0:443";
pub const DEFAULT_CONTROL_ADDR: &str = "0.0.0.0:8443";
pub const DEFAULT_DOMAIN: &str = "mcp.whimbrelapp.com";
/// A spliced public connection with no bytes either way for this long is closed.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_secs(10 * 60);
pub const DEFAULT_MAX_PUBLIC_CONNS: usize = 10_000;
pub const DEFAULT_MAX_CONTROL_CONNS: usize = 2_000;
pub const DEFAULT_MAX_PUBLIC_CONNS_PER_IP: usize = 64;
pub const DEFAULT_MAX_UNAUTH_CONTROL_CONNS_PER_IP: usize = 16;

pub struct Config {
    pub public_addr: SocketAddr,
    pub control_addr: SocketAddr,
    /// Lowercase, no trailing dot.
    pub domain: String,
    pub ticket_key: VerifyingKey,
    pub control_tls: Arc<ServerConfig>,
    /// Expect a PROXY protocol v2 header first on the public listener, and take the client
    /// address from it. Off by default: without a proxy in front, the TCP peer is the client.
    pub proxy_protocol: bool,
    pub limits: Limits,
    /// Idle limit for spliced public connections. There is no overall cap: MCP may hold long streams.
    pub idle_timeout: Duration,
    /// Concurrent connections, checked before a task is spawned.
    pub max_public_conns: usize,
    pub max_control_conns: usize,
    /// Concurrent public connections one source address may hold.
    pub max_public_conns_per_ip: usize,
    /// Concurrent control connections one peer address may hold before its ticket is accepted.
    pub max_unauth_control_conns_per_ip: usize,
    #[cfg(feature = "test-tap")]
    pub tap: Option<crate::tap::Tap>,
}

#[derive(Debug)]
pub enum ConfigError {
    /// A required variable is not set.
    Missing(&'static str),
    /// A variable is set but unusable.
    Invalid(&'static str, String),
    /// The control certificate names the label domain or a name under it.
    LabelCertificate(String),
    /// The certificate and key do not make a TLS configuration.
    Tls(String),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Missing(k) => write!(f, "{k} is not set"),
            ConfigError::Invalid(k, why) => write!(f, "{k} is not valid: {why}"),
            ConfigError::LabelCertificate(name) => write!(
                f,
                "the control certificate names {name}, which covers label names; the relay must not hold one"
            ),
            ConfigError::Tls(why) => write!(f, "the control certificate or key is not usable: {why}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl Config {
    pub fn from_env() -> Result<Config, ConfigError> {
        Config::from_lookup(|k| std::env::var(k).ok())
    }

    /// Reads the settings through `get` (the environment, or a map in tests).
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Config, ConfigError> {
        let addr = |k: &'static str, default: &str| -> Result<SocketAddr, ConfigError> {
            get(k)
                .unwrap_or_else(|| default.to_string())
                .parse()
                .map_err(|e: std::net::AddrParseError| ConfigError::Invalid(k, e.to_string()))
        };
        let required = |k: &'static str| get(k).filter(|v| !v.is_empty()).ok_or(ConfigError::Missing(k));

        let public_addr = addr("RELAY_PUBLIC_ADDR", DEFAULT_PUBLIC_ADDR)?;
        let control_addr = addr("RELAY_CONTROL_ADDR", DEFAULT_CONTROL_ADDR)?;
        let domain = normalize(&get("RELAY_DOMAIN").unwrap_or_else(|| DEFAULT_DOMAIN.to_string()));
        if domain.is_empty() || !domain.contains('.') {
            return Err(ConfigError::Invalid("RELAY_DOMAIN", "needs a full domain name".into()));
        }

        let key_b64 = required("RELAY_TICKET_PUBLIC_KEY")?;
        let key_bytes = STANDARD
            .decode(key_b64.trim())
            .map_err(|e| ConfigError::Invalid("RELAY_TICKET_PUBLIC_KEY", e.to_string()))?;
        let key_bytes: [u8; 32] = key_bytes
            .try_into()
            .map_err(|_| ConfigError::Invalid("RELAY_TICKET_PUBLIC_KEY", "needs 32 bytes".into()))?;
        let ticket_key = VerifyingKey::from_bytes(&key_bytes)
            .map_err(|e| ConfigError::Invalid("RELAY_TICKET_PUBLIC_KEY", e.to_string()))?;

        let cert_path = required("RELAY_CONTROL_CERT")?;
        let key_path = required("RELAY_CONTROL_KEY")?;
        let cert_pem =
            std::fs::read(&cert_path).map_err(|e| ConfigError::Invalid("RELAY_CONTROL_CERT", e.to_string()))?;
        let key_pem =
            std::fs::read(&key_path).map_err(|e| ConfigError::Invalid("RELAY_CONTROL_KEY", e.to_string()))?;
        let control_tls = control_tls_from_pem(&cert_pem, &key_pem, &domain)?;

        Ok(Config {
            public_addr,
            control_addr,
            domain,
            ticket_key,
            control_tls,
            proxy_protocol: get("RELAY_PROXY_PROTOCOL").is_some_and(|v| v.trim() == "1"),
            limits: Limits::default(),
            idle_timeout: DEFAULT_IDLE_TIMEOUT,
            max_public_conns: DEFAULT_MAX_PUBLIC_CONNS,
            max_control_conns: DEFAULT_MAX_CONTROL_CONNS,
            max_public_conns_per_ip: DEFAULT_MAX_PUBLIC_CONNS_PER_IP,
            max_unauth_control_conns_per_ip: DEFAULT_MAX_UNAUTH_CONTROL_CONNS_PER_IP,
            #[cfg(feature = "test-tap")]
            tap: None,
        })
    }
}

/// Builds the control listener's TLS configuration, refusing any certificate in the chain that
/// names `domain`, a name under it, or a wildcard that covers either.
pub fn control_tls_from_pem(cert_pem: &[u8], key_pem: &[u8], domain: &str) -> Result<Arc<ServerConfig>, ConfigError> {
    let domain = normalize(domain);
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<_, _>>()
        .map_err(|e| ConfigError::Invalid("RELAY_CONTROL_CERT", e.to_string()))?;
    if certs.is_empty() {
        return Err(ConfigError::Invalid("RELAY_CONTROL_CERT", "no certificate in the file".into()));
    }
    for cert in &certs {
        refuse_label_names(cert, &domain)?;
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|e| ConfigError::Invalid("RELAY_CONTROL_KEY", e.to_string()))?;
    let cfg = ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| ConfigError::Tls(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| ConfigError::Tls(e.to_string()))?;
    Ok(Arc::new(cfg))
}

fn refuse_label_names(cert: &CertificateDer<'_>, domain: &str) -> Result<(), ConfigError> {
    let parsed = webpki::EndEntityCert::try_from(cert)
        .map_err(|e| ConfigError::Invalid("RELAY_CONTROL_CERT", format!("{e:?}")))?;
    for name in parsed.valid_dns_names() {
        if covers_label_names(&normalize(name), domain) {
            return Err(ConfigError::LabelCertificate(name.to_string()));
        }
    }
    // Old clients fall back to the subject's common name. Refuse any subject that mentions the
    // domain at all; a control certificate has no reason to.
    let subject = String::from_utf8_lossy(parsed.subject()).to_ascii_lowercase();
    if subject.contains(domain) {
        return Err(ConfigError::LabelCertificate(format!("subject containing {domain}")));
    }
    Ok(())
}

/// True when a certificate for `name` would be valid for `domain` or any name under it.
fn covers_label_names(name: &str, domain: &str) -> bool {
    if name == domain || name.ends_with(&format!(".{domain}")) {
        return true;
    }
    // `*.<parent>` is valid for one name directly under `<parent>`. It covers `domain` itself when
    // `domain` is a child of `<parent>` (so `*.whimbrelapp.com` covers `mcp.whimbrelapp.com`).
    if let Some(parent) = name.strip_prefix("*.") {
        if let Some(head) = domain.strip_suffix(&format!(".{parent}")) {
            return !head.contains('.');
        }
    }
    false
}

fn normalize(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_cover_label_names() {
        let d = "mcp.whimbrelapp.com";
        for n in [
            "mcp.whimbrelapp.com",
            "*.mcp.whimbrelapp.com",
            "abcdefghij23.mcp.whimbrelapp.com",
            "a.b.mcp.whimbrelapp.com",
            "*.whimbrelapp.com",
        ] {
            assert!(covers_label_names(n, d), "{n}");
        }
        for n in [
            "relay.whimbrelapp.com",
            "whimbrelapp.com",
            "*.relay.whimbrelapp.com",
            "xmcp.whimbrelapp.com",
            "mcp.whimbrelapp.com.evil.com",
            "*.com",
        ] {
            assert!(!covers_label_names(n, d), "{n}");
        }
    }
}
