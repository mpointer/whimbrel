//! A fake Whimbrel Worker, a fake ACME CA and a fake DNS-over-HTTPS resolver on one wiremock server, for
//! the relay certificate tests. Also included by `core/ffi/tests/mcp_relay_ffi.rs`.
//!
//! - Worker: `POST /v1/mcp-relay/{challenge,label,ticket,acme,acme/clear,release}` with the Worker's request and
//!   response shapes (`idToken` and `devicePublicKey` in the body; `{challenge, expUnix}`, `{label}`,
//!   `{ticket, expUnix}`, 204). A wrong `idToken` gets 401. `/challenge` answers the Worker-sealed challenge of
//!   `tests/fixtures/relay-challenge-vector.json` (the device key here is that vector's), and every other route
//!   needs `proof: { value, expUnix }` with the value opened from it, else 401 `device_proof_required`. `/acme`
//!   stores the value as the device's TXT record.
//! - ACME (RFC 8555, enough for instant-acme): directory, nonce, account, order, authorization, a dns-01
//!   challenge, finalize and certificate. The challenge is checked like a real CA would: the TXT record
//!   must hold base64url(SHA-256(token "." account-key thumbprint)) at the moment the challenge is set
//!   ready. Finalize signs the CSR's own public key for the order's names with a test CA.
//! - DoH: `GET /dns-query?name=..&type=TXT` answers the stored TXT value in the JSON API's shape.
//!
//! Every step is recorded in [`World::events`] in order.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use serde_json::{json, Value};
use wiremock::matchers::{method, path, path_regex};
use wiremock::{Mock, MockServer, Request, Respond, ResponseTemplate};

pub const ID_TOKEN: &str = "test-google-id-token-SECRET-4f1c";
/// The device key pair of the shared challenge vector (standard base64, as the app keeps them).
pub const DEVICE_KEY: &str = "B6N8vBQgk8i3VdwbEOhstCY3StFqqFPtC9/AsrhtHHw=";
pub const DEVICE_SECRET: &str = "AQIDBAUGBwgJCgsMDQ4PEBESExQVFhcYGRobHB0eHyA=";
/// The vector's opened value, base64url: what a good `proof.value` holds.
pub const PROOF_VALUE: &str = "oKGio6SlpqeoqaqrrK2ur7CxsrO0tba3uLm6u7y9vr8";
const VECTOR: &str = include_str!("../fixtures/relay-challenge-vector.json");
pub const LABEL: &str = "abcdefghij23";
pub const TICKET: &str = "eyJsYWJlbCI6ImFiYyJ9.c2ln";
pub const TICKET_EXP: u64 = 1_900_000_000;
const TOKEN: &str = "challenge-token-ABCDEF0123456789";
const NONCE: &str = "fake-nonce";

/// What a test can change about the fake.
#[derive(Clone, Copy, Default)]
pub struct Knobs {
    /// `/ticket` and `/acme` answer 402 `{error: "plus required"}`.
    pub not_plus: bool,
    /// The DoH resolver never shows the record.
    pub doh_silent: bool,
    /// The CA marks the challenge invalid whatever the record holds.
    pub reject_challenge: bool,
    /// The Worker answers 503 on every route.
    pub worker_down: bool,
    /// `/acme/clear` answers 500 and leaves the record.
    pub clear_fails: bool,
    /// This many proof-carrying calls answer 401 `device_proof_required` even with a good proof (a proof the Worker
    /// no longer takes, as after its five minutes or with a clock that is off).
    pub refuse_proofs: usize,
    /// The account is not on the relay allow-list: every Worker route answers 403 `relay_not_enabled` after sign-in.
    pub not_enabled: bool,
    /// The device is not approved: every Worker route answers 403 `device not approved` after sign-in.
    pub not_approved: bool,
    /// An older Worker with no relay routes: every Worker route answers 404.
    pub no_relay_routes: bool,
}

#[derive(Default)]
pub struct State {
    pub knobs: Knobs,
    /// The device's `_acme-challenge` TXT value at the Worker, if any.
    pub txt: Option<String>,
    pub events: Vec<String>,
    /// How many times `/challenge` was called.
    pub challenges: usize,
    /// How many relay calls came with no proof or a bad one.
    pub refused_proofs: usize,
    thumbprint: Option<String>,
    names: Vec<String>,
    challenge_valid: bool,
    cert_chain: Option<String>,
}

pub struct World {
    pub server: MockServer,
    pub state: Arc<Mutex<State>>,
    pub ca_pem: String,
}

pub struct Ca {
    key: rcgen::KeyPair,
    params: rcgen::CertificateParams,
    pem: String,
}

impl Ca {
    fn new() -> Ca {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let mut params = rcgen::CertificateParams::new(Vec::<String>::new()).unwrap();
        params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        params.distinguished_name.push(rcgen::DnType::CommonName, "Fake ACME Test CA");
        let pem = params.self_signed(&key).unwrap().pem();
        Ca { key, params, pem }
    }
}

/// The notAfter the fake CA writes in every leaf: 2027-03-15T00:00:00Z.
pub const LEAF_NOT_AFTER_UNIX: u64 = 1_805_068_800;

impl World {
    pub fn url(&self) -> String {
        self.server.uri()
    }

    pub fn directory_url(&self) -> String {
        format!("{}/acme/directory", self.server.uri())
    }

    pub fn doh_url(&self) -> String {
        format!("{}/dns-query", self.server.uri())
    }

    pub fn events(&self) -> Vec<String> {
        self.state.lock().unwrap().events.clone()
    }

    pub fn txt(&self) -> Option<String> {
        self.state.lock().unwrap().txt.clone()
    }

    pub fn challenges(&self) -> usize {
        self.state.lock().unwrap().challenges
    }

    pub fn refused_proofs(&self) -> usize {
        self.state.lock().unwrap().refused_proofs
    }

    pub async fn start(knobs: Knobs) -> World {
        let server = MockServer::start().await;
        let base = server.uri();
        let state = Arc::new(Mutex::new(State { knobs, ..State::default() }));
        let ca = Arc::new(Ca::new());
        let ca_pem = ca.pem.clone();
        let r = |kind: Kind| Responder { kind, base: base.clone(), state: state.clone(), ca: ca.clone() };

        for (route, kind) in [
            ("challenge", Kind::WorkerChallenge),
            ("label", Kind::Label),
            ("ticket", Kind::Ticket),
            ("acme", Kind::AcmeSet),
            ("acme/clear", Kind::AcmeClear),
            ("release", Kind::Release),
        ] {
            Mock::given(method("POST")).and(path(format!("/v1/mcp-relay/{route}"))).respond_with(r(kind)).mount(&server).await;
        }
        Mock::given(method("GET")).and(path("/acme/directory")).respond_with(r(Kind::Directory)).mount(&server).await;
        Mock::given(method("HEAD")).and(path("/acme/nonce")).respond_with(r(Kind::Nonce)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/account")).respond_with(r(Kind::Account)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/order")).respond_with(r(Kind::NewOrder)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/order/1")).respond_with(r(Kind::Order)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/authz/1")).respond_with(r(Kind::Authz)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/chall/1")).respond_with(r(Kind::Challenge)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/finalize/1")).respond_with(r(Kind::Finalize)).mount(&server).await;
        Mock::given(method("POST")).and(path("/acme/cert/1")).respond_with(r(Kind::Cert)).mount(&server).await;
        Mock::given(method("GET")).and(path_regex("^/dns-query$")).respond_with(r(Kind::Doh)).mount(&server).await;
        World { server, state, ca_pem }
    }
}

#[derive(Clone, Copy)]
enum Kind {
    /// The Worker's `/challenge` (the ACME challenge is `Challenge`).
    WorkerChallenge,
    Label,
    Ticket,
    AcmeSet,
    AcmeClear,
    Release,
    Directory,
    Nonce,
    Account,
    NewOrder,
    Order,
    Authz,
    Challenge,
    Finalize,
    Cert,
    Doh,
}

struct Responder {
    kind: Kind,
    base: String,
    state: Arc<Mutex<State>>,
    ca: Arc<Ca>,
}

fn b64(s: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(s.trim_end_matches('=')).unwrap()
}

/// The protected header and payload of a flattened JWS body.
fn jws(req: &Request) -> (Value, Value) {
    let body: Value = serde_json::from_slice(&req.body).unwrap();
    let protected: Value = serde_json::from_slice(&b64(body["protected"].as_str().unwrap())).unwrap();
    let payload_b64 = body["payload"].as_str().unwrap();
    let payload = if payload_b64.is_empty() { Value::Null } else { serde_json::from_slice(&b64(payload_b64)).unwrap() };
    (protected, payload)
}

fn sha256_b64(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(ring::digest::digest(&ring::digest::SHA256, data).as_ref())
}

/// RFC 7638 thumbprint of an EC JWK.
fn thumbprint(jwk: &Value) -> String {
    let canonical = format!(
        r#"{{"crv":"{}","kty":"{}","x":"{}","y":"{}"}}"#,
        jwk["crv"].as_str().unwrap(),
        jwk["kty"].as_str().unwrap(),
        jwk["x"].as_str().unwrap(),
        jwk["y"].as_str().unwrap()
    );
    sha256_b64(canonical.as_bytes())
}

/// One DER element: (tag, contents, rest).
fn tlv(buf: &[u8]) -> (u8, &[u8], &[u8]) {
    let tag = buf[0];
    let (len, start) = if buf[1] < 0x80 {
        (buf[1] as usize, 2)
    } else {
        let n = (buf[1] & 0x7f) as usize;
        (buf[2..2 + n].iter().fold(0usize, |a, b| (a << 8) | *b as usize), 2 + n)
    };
    (tag, &buf[start..start + len], &buf[start + len..])
}

/// The raw public key (the BIT STRING contents) of a PKCS#10 request.
fn csr_public_key(csr: &[u8]) -> Vec<u8> {
    let (_, req, _) = tlv(csr);
    let (_, info, _) = tlv(req);
    let (_, _, rest) = tlv(info); // version
    let (_, _, rest) = tlv(rest); // subject
    let (_, spki, _) = tlv(rest);
    let (_, _, rest) = tlv(spki); // algorithm
    let (tag, bits, _) = tlv(rest);
    assert_eq!(tag, 0x03);
    bits[1..].to_vec()
}

struct RawP256(Vec<u8>);

impl rcgen::PublicKeyData for RawP256 {
    fn der_bytes(&self) -> &[u8] {
        &self.0
    }

    fn algorithm(&self) -> &'static rcgen::SignatureAlgorithm {
        &rcgen::PKCS_ECDSA_P256_SHA256
    }
}

fn worker_ok(req: &Request) -> bool {
    let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    body["idToken"] == ID_TOKEN && body["devicePublicKey"] == DEVICE_KEY
}

/// The body's `proof` is the vector's opened value and expiry.
fn proof_ok(req: &Request) -> bool {
    let body: Value = serde_json::from_slice(&req.body).unwrap_or(Value::Null);
    let v: Value = serde_json::from_str(VECTOR).unwrap();
    body["proof"]["value"] == PROOF_VALUE && body["proof"]["expUnix"] == v["exp_unix"]
}

impl Responder {
    fn acme_json(&self, status: u16, v: Value) -> ResponseTemplate {
        ResponseTemplate::new(status).insert_header("Replay-Nonce", NONCE).set_body_json(v)
    }

    fn order_json(&self, s: &State) -> Value {
        let status = if s.cert_chain.is_some() {
            "valid"
        } else if s.challenge_valid {
            "ready"
        } else {
            "pending"
        };
        let mut v = json!({
            "status": status,
            "identifiers": s.names.iter().map(|n| json!({ "type": "dns", "value": n })).collect::<Vec<_>>(),
            "authorizations": [format!("{}/acme/authz/1", self.base)],
            "finalize": format!("{}/acme/finalize/1", self.base),
        });
        if s.cert_chain.is_some() {
            v["certificate"] = json!(format!("{}/acme/cert/1", self.base));
        }
        v
    }
}

impl Respond for Responder {
    fn respond(&self, req: &Request) -> ResponseTemplate {
        let mut s = self.state.lock().unwrap();
        let worker_route = matches!(self.kind, Kind::WorkerChallenge | Kind::Label | Kind::Ticket | Kind::AcmeSet | Kind::AcmeClear | Kind::Release);
        if worker_route {
            if s.knobs.no_relay_routes {
                return ResponseTemplate::new(404);
            }
            if s.knobs.worker_down {
                return ResponseTemplate::new(503).set_body_json(json!({ "error": "relay_unavailable" }));
            }
            if !worker_ok(req) {
                // A real Worker's text; the client must never pass it on.
                return ResponseTemplate::new(401).set_body_json(json!({ "error": format!("invalid Google ID token {ID_TOKEN}") }));
            }
            if s.knobs.not_approved {
                return ResponseTemplate::new(403).set_body_json(json!({ "error": "device not approved" }));
            }
            if s.knobs.not_enabled {
                return ResponseTemplate::new(403).set_body_json(json!({ "error": "relay_not_enabled" }));
            }
            if !matches!(self.kind, Kind::WorkerChallenge) {
                let refuse = s.knobs.refuse_proofs > 0;
                if refuse || !proof_ok(req) {
                    s.knobs.refuse_proofs = s.knobs.refuse_proofs.saturating_sub(1);
                    s.refused_proofs += 1;
                    return ResponseTemplate::new(401).set_body_json(json!({ "error": "device_proof_required" }));
                }
            }
        }
        let plus_required = || ResponseTemplate::new(402).set_body_json(json!({ "error": "plus required" }));
        match self.kind {
            Kind::WorkerChallenge => {
                s.challenges += 1;
                let v: Value = serde_json::from_str(VECTOR).unwrap();
                ResponseTemplate::new(200).set_body_json(json!({ "challenge": v["sealed"], "expUnix": v["exp_unix"] }))
            }
            Kind::Label => {
                s.events.push("label".into());
                ResponseTemplate::new(200).set_body_json(json!({ "label": LABEL }))
            }
            Kind::Ticket => {
                s.events.push("ticket".into());
                if s.knobs.not_plus {
                    return plus_required();
                }
                ResponseTemplate::new(200).set_body_json(json!({ "ticket": TICKET, "expUnix": TICKET_EXP }))
            }
            Kind::AcmeSet => {
                let body: Value = serde_json::from_slice(&req.body).unwrap();
                let value = body["value"].as_str().unwrap_or("").to_string();
                let ok = value.len() == 43 && value.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                if !ok {
                    return ResponseTemplate::new(400).set_body_json(json!({ "error": "value must be 43 base64url characters" }));
                }
                if s.knobs.not_plus {
                    return plus_required();
                }
                s.events.push(format!("set:{value}"));
                s.txt = Some(value);
                ResponseTemplate::new(204)
            }
            Kind::AcmeClear => {
                if s.knobs.clear_fails {
                    s.events.push("clear:failed".into());
                    return ResponseTemplate::new(500);
                }
                s.events.push("clear".into());
                s.txt = None;
                ResponseTemplate::new(204)
            }
            Kind::Release => {
                s.events.push("release".into());
                ResponseTemplate::new(204)
            }
            Kind::Directory => ResponseTemplate::new(200).set_body_json(json!({
                "newNonce": format!("{}/acme/nonce", self.base),
                "newAccount": format!("{}/acme/account", self.base),
                "newOrder": format!("{}/acme/order", self.base),
            })),
            Kind::Nonce => ResponseTemplate::new(200).insert_header("Replay-Nonce", NONCE),
            Kind::Account => {
                let (protected, _) = jws(req);
                s.thumbprint = Some(thumbprint(&protected["jwk"]));
                s.events.push("account".into());
                self.acme_json(201, json!({ "status": "valid" }))
                    .insert_header("Location", format!("{}/acme/account/1", self.base).as_str())
            }
            Kind::NewOrder => {
                let (_, payload) = jws(req);
                s.names = payload["identifiers"].as_array().unwrap().iter().map(|i| i["value"].as_str().unwrap().to_string()).collect();
                let event = format!("order:{}", s.names.join(","));
                s.events.push(event);
                let v = self.order_json(&s);
                self.acme_json(201, v).insert_header("Location", format!("{}/acme/order/1", self.base).as_str())
            }
            Kind::Order => {
                let v = self.order_json(&s);
                self.acme_json(200, v)
            }
            Kind::Authz => {
                let status = if s.challenge_valid { "valid" } else { "pending" };
                let v = json!({
                    "status": status,
                    "identifier": { "type": "dns", "value": s.names.first().cloned().unwrap_or_default() },
                    "challenges": [
                        { "type": "http-01", "url": format!("{}/acme/chall/http", self.base), "token": TOKEN, "status": "pending" },
                        { "type": "dns-01", "url": format!("{}/acme/chall/1", self.base), "token": TOKEN, "status": status },
                    ],
                });
                self.acme_json(200, v)
            }
            Kind::Challenge => {
                let want = sha256_b64(format!("{TOKEN}.{}", s.thumbprint.clone().unwrap_or_default()).as_bytes());
                let good = !s.knobs.reject_challenge && s.txt.as_deref() == Some(want.as_str());
                s.events.push(if good { "ready".into() } else { "ready:wrong-record".into() });
                if !good {
                    return self.acme_json(200, json!({
                        "type": "dns-01", "url": format!("{}/acme/chall/1", self.base), "token": TOKEN, "status": "invalid",
                        "error": { "type": "urn:ietf:params:acme:error:incorrectResponse", "detail": "wrong TXT record", "status": 403 },
                    }));
                }
                s.challenge_valid = true;
                self.acme_json(200, json!({
                    "type": "dns-01", "url": format!("{}/acme/chall/1", self.base), "token": TOKEN, "status": "valid",
                }))
            }
            Kind::Finalize => {
                let (_, payload) = jws(req);
                let csr = b64(payload["csr"].as_str().unwrap());
                let public = RawP256(csr_public_key(&csr));
                let mut params = rcgen::CertificateParams::new(s.names.clone()).unwrap();
                params.distinguished_name = rcgen::DistinguishedName::new();
                params.not_after = rcgen::date_time_ymd(2027, 3, 15);
                let issuer = rcgen::Issuer::from_params(&self.ca.params, &self.ca.key);
                let leaf = params.signed_by(&public, &issuer).unwrap();
                s.cert_chain = Some(format!("{}{}", leaf.pem(), self.ca.pem));
                s.events.push("finalize".into());
                let v = self.order_json(&s);
                self.acme_json(200, v)
            }
            Kind::Cert => ResponseTemplate::new(200)
                .insert_header("Replay-Nonce", NONCE)
                .insert_header("Content-Type", "application/pem-certificate-chain")
                .set_body_string(s.cert_chain.clone().unwrap_or_default()),
            Kind::Doh => {
                let name = req.url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.to_string()).unwrap_or_default();
                s.events.push(format!("doh:{name}"));
                let answer = match (&s.txt, s.knobs.doh_silent) {
                    (Some(v), false) => vec![json!({ "name": name, "type": 16, "TTL": 60, "data": format!("\"{v}\"") })],
                    _ => vec![],
                };
                ResponseTemplate::new(200)
                    .insert_header("Content-Type", "application/dns-json")
                    .set_body_json(json!({ "Status": 0, "Answer": answer }))
            }
        }
    }
}
