//! The app's calls to the Whimbrel Worker for the relay: `/v1/mcp-relay/{label,ticket,acme,acme/clear,release}`, and
//! [`WorkerClient::enabled`], which asks whether this account may use the relay at all (`MCP_RELAY_EMAILS`).
//!
//! Every call is a POST whose JSON body carries `idToken` and `devicePublicKey`, as every approved-device
//! route of the Worker, plus `proof: { value, expUnix }`: proof that this computer holds the device's private key.
//! The client gets it from `/v1/mcp-relay/challenge`, opens it with the device secret ([`crate::proof`]), and reuses
//! it for [`PROOF_REUSE`] (the Worker accepts it for five minutes). A 401 on a reused proof fetches a fresh one and
//! tries once more, which also covers a clock that is off. The device secret never leaves this process. The app, not `whimbrel-mcp-server`, makes these calls: only the app can refresh the
//! Google ID token. The client keeps the token in a [`Zeroizing`] string (the request bodies made from it
//! are ordinary buffers) and never logs it, puts it in an error, or echoes it. Errors are a [`RelayError`] code taken from the response status only; the
//! Worker's response body is never read into an error. The one exception: a 403 body is compared with the fixed
//! `{"error":"relay_not_enabled"}` to tell [`RelayError::NotEnabled`] from a device that is not approved.

use std::fmt;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde_json::{json, Value};
use zeroize::Zeroizing;

use crate::proof::DeviceSecret;

/// How long a proof from `/challenge` is reused, timed from when it was asked for. The Worker accepts one for five
/// minutes; the margin covers a slow call.
const PROOF_REUSE: Duration = Duration::from_secs(240);

/// Why a relay call failed. [`RelayError::code`] is the plain code the app gets.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RelayError {
    /// The account is not on Plus (the Worker answered 402).
    PlusRequired,
    /// The Google sign-in is missing or no longer good, or this computer is not an approved device
    /// (the Worker answered 401 or 403).
    NotSignedIn,
    /// The Worker could not be reached, answered with a server error, or answered something unusable.
    Network,
    /// The certificate could not be issued.
    AcmeFailed,
    /// The challenge record did not show up in public DNS in time.
    DnsTimeout,
    /// The request was not usable (a missing field, a label that is not a label, and so on).
    BadRequest,
    /// The account is not on the Worker's relay allow-list (403 `{"error":"relay_not_enabled"}`).
    NotEnabled,
    /// The Worker has no relay routes (404): an older or self-hosted Worker. Worth asking again only much later.
    NotFound,
}

impl RelayError {
    pub fn code(self) -> &'static str {
        match self {
            RelayError::PlusRequired => "plus_required",
            RelayError::NotSignedIn => "not_signed_in",
            RelayError::Network => "network",
            RelayError::AcmeFailed => "acme_failed",
            RelayError::DnsTimeout => "dns_timeout",
            RelayError::BadRequest => "bad_request",
            RelayError::NotEnabled => "relay_not_enabled",
            RelayError::NotFound => "not_found",
        }
    }

    /// The Worker's status code, read on its own. 409 comes only from `/acme` ("no label": this device
    /// holds no live label to put the record under).
    fn from_status(status: u16) -> RelayError {
        match status {
            400 => RelayError::BadRequest,
            401 | 403 => RelayError::NotSignedIn,
            402 => RelayError::PlusRequired,
            404 => RelayError::NotFound,
            409 => RelayError::AcmeFailed,
            _ => RelayError::Network,
        }
    }
}

impl fmt::Display for RelayError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.code())
    }
}

impl std::error::Error for RelayError {}

/// A relay ticket from the Worker.
#[derive(Clone, PartialEq, Eq)]
pub struct RelayTicket {
    pub ticket: String,
    /// When the ticket expires (Unix seconds).
    pub exp_unix: u64,
}

impl fmt::Debug for RelayTicket {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayTicket").field("exp_unix", &self.exp_unix).finish_non_exhaustive()
    }
}

/// The HTTP client the relay calls share: rustls with the ring provider and the public web roots
/// (webpki-roots), as the tunnel's control side, plus `extra_root_pem` when given (a local test CA such
/// as Pebble's). The TLS settings are built here and handed to reqwest whole, so they do not depend on
/// which reqwest features other crates turn on (one of them turns on the system's native roots, which
/// are slow to read and differ from machine to machine).
pub(crate) fn http_client(extra_root_pem: Option<&str>) -> Result<reqwest::Client, RelayError> {
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(pem) = extra_root_pem {
        for cert in rustls::pki_types::CertificateDer::pem_slice_iter(pem.as_bytes()) {
            roots.add(cert.map_err(|_| RelayError::BadRequest)?).map_err(|_| RelayError::BadRequest)?;
        }
    }
    let mut tls = rustls::ClientConfig::builder_with_provider(crate::tls::provider())
        .with_safe_default_protocol_versions()
        .map_err(|_| RelayError::Network)?
        .with_root_certificates(roots)
        .with_no_client_auth();
    tls.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    reqwest::Client::builder()
        .use_preconfigured_tls(tls)
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(60))
        .user_agent(concat!("whimbrel-mcp-relay-client/", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|_| RelayError::Network)
}

/// One signed-in device talking to the Worker. No `Debug`: it holds the ID token and the device secret.
pub struct WorkerClient {
    http: reqwest::Client,
    base_url: String,
    id_token: Zeroizing<String>,
    device_public_key: String,
    device: DeviceSecret,
    /// The last opened challenge, shared with the detached clear (see [`crate::acme::AcmeTxt::clear_txt_detached`]).
    proof: Arc<Mutex<Option<CachedProof>>>,
}

#[derive(Clone)]
struct CachedProof {
    value: Zeroizing<String>,
    exp_unix: u64,
    asked_at: Instant,
}

/// A failed POST: the status, kept apart so a 401 can be told from a 403, or a failure with no status.
enum Failure {
    Status(u16),
    Other(RelayError),
}

impl From<Failure> for RelayError {
    fn from(f: Failure) -> RelayError {
        match f {
            Failure::Status(s) => RelayError::from_status(s),
            Failure::Other(e) => e,
        }
    }
}

impl WorkerClient {
    /// `base_url` is the Worker's origin, such as `https://api.whimbrelapp.com`. `device_secret_key` is this
    /// device's X25519 secret, standard base64 (the one sync keeps), and must be the secret of `device_public_key`.
    /// An empty `id_token` is [`RelayError::NotSignedIn`]; an empty `base_url`, an empty or mismatched key, or a
    /// secret that is not 32 bytes of base64 is [`RelayError::BadRequest`].
    pub fn new(base_url: &str, id_token: &str, device_public_key: &str, device_secret_key: &str) -> Result<WorkerClient, RelayError> {
        if id_token.is_empty() {
            return Err(RelayError::NotSignedIn);
        }
        let base_url = base_url.trim().trim_end_matches('/');
        if base_url.is_empty() || device_public_key.is_empty() {
            return Err(RelayError::BadRequest);
        }
        let device = DeviceSecret::from_base64(device_secret_key).ok_or(RelayError::BadRequest)?;
        if device.public_key_base64() != device_public_key.trim() {
            return Err(RelayError::BadRequest);
        }
        Ok(WorkerClient {
            http: http_client(None)?,
            base_url: base_url.to_string(),
            id_token: Zeroizing::new(id_token.to_string()),
            device_public_key: device_public_key.to_string(),
            device,
            proof: Arc::new(Mutex::new(None)),
        })
    }

    /// POSTs `body` to `/v1/mcp-relay/<route>` and returns the JSON body of a success (`Value::Null` for 204).
    async fn send(&self, route: &str, body: &Value) -> Result<Value, Failure> {
        let bytes = Zeroizing::new(serde_json::to_vec(body).map_err(|_| Failure::Other(RelayError::BadRequest))?);
        let resp = self
            .http
            .post(format!("{}/v1/mcp-relay/{route}", self.base_url))
            .header(reqwest::header::CONTENT_TYPE, "application/json")
            .body(bytes.to_vec())
            .send()
            .await
            .map_err(|_| Failure::Other(RelayError::Network))?;
        let status = resp.status();
        if status == reqwest::StatusCode::FORBIDDEN {
            // Only compared with one fixed answer; nothing of the body is kept.
            let text = resp.bytes().await.unwrap_or_default();
            if is_not_enabled(&text) {
                return Err(Failure::Other(RelayError::NotEnabled));
            }
            return Err(Failure::Status(403));
        }
        if !status.is_success() {
            return Err(Failure::Status(status.as_u16()));
        }
        if status == reqwest::StatusCode::NO_CONTENT {
            return Ok(Value::Null);
        }
        let text = resp.bytes().await.map_err(|_| Failure::Other(RelayError::Network))?;
        if text.is_empty() {
            return Ok(Value::Null);
        }
        serde_json::from_slice(&text).map_err(|_| Failure::Other(RelayError::Network))
    }

    /// The credentials, the proof when given, and `extra`.
    fn body(&self, proof: Option<&CachedProof>, extra: &Value) -> Value {
        let mut body = json!({ "idToken": self.id_token.as_str(), "devicePublicKey": self.device_public_key });
        if let (Some(b), Some(p)) = (body.as_object_mut(), proof) {
            b.insert("proof".into(), json!({ "value": p.value.as_str(), "expUnix": p.exp_unix }));
        }
        if let (Some(b), Value::Object(more)) = (body.as_object_mut(), extra) {
            b.extend(more.clone());
        }
        body
    }

    /// `POST /challenge`, opened with the device secret, and kept for reuse.
    async fn fresh_proof(&self) -> Result<CachedProof, RelayError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Out {
            challenge: String,
            exp_unix: u64,
        }
        let asked_at = Instant::now();
        let out: Out = serde_json::from_value(self.send("challenge", &self.body(None, &json!({}))).await?).map_err(|_| RelayError::Network)?;
        // The key pair was checked in `new`, so a challenge that does not open was changed on the way.
        let value = self.device.open(&out.challenge, out.exp_unix).ok_or(RelayError::Network)?;
        let proof = CachedProof { value, exp_unix: out.exp_unix, asked_at };
        *self.proof.lock().unwrap_or_else(|e| e.into_inner()) = Some(proof.clone());
        Ok(proof)
    }

    /// A proof still inside [`PROOF_REUSE`], if there is one.
    fn cached_proof(&self) -> Option<CachedProof> {
        let mut slot = self.proof.lock().unwrap_or_else(|e| e.into_inner());
        match &*slot {
            Some(p) if p.asked_at.elapsed() < PROOF_REUSE => Some(p.clone()),
            _ => {
                *slot = None;
                None
            }
        }
    }

    fn forget_proof(&self) {
        *self.proof.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }

    /// POSTs `extra` plus the credentials and a proof to `/v1/mcp-relay/<route>`. A 401 on a reused proof gets a
    /// fresh one and one more try.
    async fn post(&self, route: &str, extra: Value) -> Result<Value, RelayError> {
        let (proof, reused) = match self.cached_proof() {
            Some(p) => (p, true),
            None => (self.fresh_proof().await?, false),
        };
        match self.send(route, &self.body(Some(&proof), &extra)).await {
            Err(Failure::Status(401)) if reused => {
                self.forget_proof();
                let proof = self.fresh_proof().await?;
                Ok(self.send(route, &self.body(Some(&proof), &extra)).await?)
            }
            r => Ok(r?),
        }
    }

    /// Whether this account may use the relay: `POST /challenge`, which the Worker answers 403 `relay_not_enabled` for an
    /// account not on its allow-list, before anything else it checks after sign-in. `Ok(true)` once a challenge came
    /// back and opened, `Ok(false)` for `relay_not_enabled`, and any other failure as it is (the answer is unknown).
    /// Makes no label and writes nothing. The proof it gets is kept for the calls after it, as any other.
    pub async fn enabled(&self) -> Result<bool, RelayError> {
        match self.fresh_proof().await {
            Ok(_) => Ok(true),
            Err(RelayError::NotEnabled) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `POST /label`: this device's label, made on the first call. The label is checked to be a real
    /// label before it is returned.
    pub async fn label(&self) -> Result<String, RelayError> {
        #[derive(Deserialize)]
        struct Out {
            label: String,
        }
        let out: Out = serde_json::from_value(self.post("label", json!({})).await?).map_err(|_| RelayError::Network)?;
        if !relay_proto::is_valid_label(&out.label) {
            return Err(RelayError::Network);
        }
        Ok(out.label)
    }

    /// `POST /ticket`: a signed ticket for this device's label. Plus and Cloud only
    /// ([`RelayError::PlusRequired`] otherwise).
    pub async fn ticket(&self) -> Result<RelayTicket, RelayError> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Out {
            ticket: String,
            exp_unix: u64,
        }
        let out: Out = serde_json::from_value(self.post("ticket", json!({})).await?).map_err(|_| RelayError::Network)?;
        if out.ticket.is_empty() {
            return Err(RelayError::Network);
        }
        Ok(RelayTicket { ticket: out.ticket, exp_unix: out.exp_unix })
    }

    /// `POST /acme {value}`: puts the DNS-01 value in `_acme-challenge.<label>.mcp.whimbrelapp.com`. The
    /// record name comes from the Worker's own record of this device's label, never from the app.
    pub async fn set_acme_txt(&self, value: &str) -> Result<(), RelayError> {
        self.post("acme", json!({ "value": value })).await.map(drop)
    }

    /// `POST /acme/clear`: removes the challenge record. Not plan-gated.
    pub async fn clear_acme_txt(&self) -> Result<(), RelayError> {
        self.post("acme/clear", json!({})).await.map(drop)
    }

    /// `POST /release`: gives this device's label back.
    pub async fn release(&self) -> Result<(), RelayError> {
        self.post("release", json!({})).await.map(drop)
    }
}

/// True when a 403 body is exactly the Worker's `{"error":"relay_not_enabled"}` (any JSON spacing).
fn is_not_enabled(body: &[u8]) -> bool {
    serde_json::from_slice::<Value>(body).ok().and_then(|v| v.get("error").and_then(Value::as_str).map(|e| e == "relay_not_enabled")) == Some(true)
}

impl crate::acme::AcmeTxt for WorkerClient {
    fn set_txt(&self, value: &str) -> impl std::future::Future<Output = Result<(), RelayError>> + Send {
        self.set_acme_txt(value)
    }

    fn clear_txt(&self) -> impl std::future::Future<Output = Result<(), RelayError>> + Send {
        self.clear_acme_txt()
    }

    fn clear_txt_detached(
        &self,
    ) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>>> {
        let owned = WorkerClient {
            http: self.http.clone(),
            base_url: self.base_url.clone(),
            id_token: self.id_token.clone(),
            device_public_key: self.device_public_key.clone(),
            device: self.device.clone(),
            proof: self.proof.clone(),
        };
        Some(Box::pin(async move {
            let _ = owned.clear_acme_txt().await;
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_map_to_plain_codes() {
        assert_eq!(RelayError::from_status(402).code(), "plus_required");
        assert_eq!(RelayError::from_status(401).code(), "not_signed_in");
        assert_eq!(RelayError::from_status(403).code(), "not_signed_in");
        assert_eq!(RelayError::from_status(400).code(), "bad_request");
        assert_eq!(RelayError::from_status(409).code(), "acme_failed");
        assert_eq!(RelayError::from_status(503).code(), "network");
        assert_eq!(RelayError::from_status(500).code(), "network");
        assert_eq!(RelayError::NotEnabled.code(), "relay_not_enabled");
        assert_eq!(RelayError::from_status(404).code(), "not_found");
    }

    #[test]
    fn only_the_exact_relay_not_enabled_body_is_not_enabled() {
        assert!(is_not_enabled(br#"{"error":"relay_not_enabled"}"#));
        assert!(is_not_enabled(br#"{ "error" : "relay_not_enabled" }"#));
        assert!(!is_not_enabled(br#"{"error":"device not approved"}"#));
        assert!(!is_not_enabled(br#"{"error":"relay_not_enabled "}"#));
        assert!(!is_not_enabled(br#"relay_not_enabled"#));
        assert!(!is_not_enabled(b""));
    }

    #[test]
    fn an_empty_token_is_not_signed_in_and_the_key_pair_must_match() {
        use base64::engine::general_purpose::STANDARD;
        use base64::Engine;
        let secret = STANDARD.encode([3u8; 32]);
        let public = DeviceSecret::from_base64(&secret).unwrap().public_key_base64();
        assert_eq!(WorkerClient::new("https://w.example", "", &public, &secret).err(), Some(RelayError::NotSignedIn));
        assert_eq!(WorkerClient::new("", "t", &public, &secret).err(), Some(RelayError::BadRequest));
        assert_eq!(WorkerClient::new("https://w.example", "t", "", &secret).err(), Some(RelayError::BadRequest));
        assert_eq!(WorkerClient::new("https://w.example", "t", &public, "").err(), Some(RelayError::BadRequest));
        // A secret that is not this public key's.
        assert_eq!(WorkerClient::new("https://w.example", "t", &public, &STANDARD.encode([4u8; 32])).err(), Some(RelayError::BadRequest));
        assert!(WorkerClient::new("https://w.example", "t", &public, &secret).is_ok());
    }
}
