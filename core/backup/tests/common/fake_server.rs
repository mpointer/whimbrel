//! A fake backup Worker for tests: the section 19.1 routes in memory over a real local socket. It never
//! touches the network beyond 127.0.0.1. Faults are injected per route.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signature, Verifier, VerifyingKey};
use serde_json::{json, Value};

pub const ID_TOKEN: &str = "good-token";
pub const ACCOUNT_ID: &str = "acct-1";

#[derive(Default)]
pub struct State {
    pub chunks: HashMap<String, Vec<u8>>,
    pub manifests: HashMap<String, Vec<u8>>,
    /// token -> (mode, snapshot id, calls answered)
    pub sessions: HashMap<String, (String, String, u32)>,
    pub committed: Vec<(String, Vec<String>)>,
    pub verified: Vec<String>,
    pub recovery: Option<(Vec<u8>, Vec<u8>)>, // blob, verifier public key
    pub nonces: HashSet<String>,
    pub wrong_proofs: u32,
    pub slot_held_by_other: bool,
    pub already_done: bool,
    /// Faults: (method path-prefix, status, json body), each used once, in order.
    pub faults: VecDeque<(String, u16, String)>,
    /// The first N object calls answer 401 (KV lag after begin).
    pub object_401s: u32,
    pub log: Vec<String>,
    pub puts: usize,
    pub missing_calls: usize,
    pub counter: u32,
    /// Chunk PUTs after this many stored answer 400 (an upload cut short).
    pub fail_puts_after: Option<usize>,
    /// Chunk GETs return damaged bytes.
    pub corrupt_on_get: bool,
}

#[derive(Clone)]
pub struct Fake {
    pub url: String,
    pub state: Arc<Mutex<State>>,
}

fn respond(mut s: TcpStream, status: u16, ctype: &str, body: &[u8], extra: &str) {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
}

fn json_resp(s: TcpStream, status: u16, v: Value) {
    respond(s, status, "application/json", v.to_string().as_bytes(), "");
}

fn read_request(
    stream: &mut TcpStream,
) -> Option<(String, String, HashMap<String, String>, Vec<u8>)> {
    let mut raw = Vec::new();
    let mut buf = [0u8; 65536];
    let head_end = loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(p) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            break p;
        }
    };
    let head = String::from_utf8_lossy(&raw[..head_end]).to_string();
    let mut lines = head.lines();
    let first = lines.next()?;
    let mut parts = first.split(' ');
    let method = parts.next()?.to_string();
    let path = parts.next()?.to_string();
    let headers: HashMap<String, String> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let len: usize = headers
        .get("content-length")
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut body = raw[head_end + 4..].to_vec();
    while body.len() < len {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buf[..n]);
    }
    Some((method, path, headers, body))
}

impl Fake {
    pub fn start() -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let state = Arc::new(Mutex::new(State::default()));
        let st = state.clone();
        std::thread::spawn(move || {
            for conn in listener.incoming() {
                let Ok(mut conn) = conn else { continue };
                let st = st.clone();
                std::thread::spawn(move || {
                    if let Some((m, p, h, b)) = read_request(&mut conn) {
                        handle(&st, conn, &m, &p, &h, &b);
                    }
                });
            }
        });
        Fake { url, state }
    }

    pub fn fault(&self, route: &str, status: u16, body: Value) {
        self.state
            .lock()
            .unwrap()
            .faults
            .push_back((route.to_string(), status, body.to_string()));
    }

    pub fn count(&self, route: &str) -> usize {
        self.state
            .lock()
            .unwrap()
            .log
            .iter()
            .filter(|l| l.starts_with(route))
            .count()
    }

    /// Replaces every stored chunk with garbage of the same size (a bucket that lost its contents).
    pub fn corrupt_all_chunks(&self) {
        for v in self.state.lock().unwrap().chunks.values_mut() {
            for b in v.iter_mut().skip(1) {
                *b ^= 0xff;
            }
        }
    }
}

fn handle(
    st: &Arc<Mutex<State>>,
    conn: TcpStream,
    method: &str,
    path: &str,
    headers: &HashMap<String, String>,
    body: &[u8],
) {
    let mut s = st.lock().unwrap();
    let key = format!("{method} {path}");
    s.log.push(key.clone());
    if let Some(pos) = s
        .faults
        .iter()
        .position(|(r, _, _)| key.starts_with(r.as_str()))
    {
        let (_, status, text) = s.faults.remove(pos).unwrap();
        drop(s);
        return respond(conn, status, "application/json", text.as_bytes(), "");
    }
    let bearer = headers
        .get("authorization")
        .and_then(|h| h.strip_prefix("Bearer "))
        .map(str::to_string);
    let is_object = matches!(
        path,
        "/v1/backup/missing" | "/v1/backup/manifest" | "/v1/backup/commit" | "/v1/backup/verify"
    ) || path.starts_with("/v1/backup/chunk/")
        || path.starts_with("/v1/backup/manifest/");
    if is_object {
        let Some(token) = bearer.clone().filter(|t| s.sessions.contains_key(t)) else {
            drop(s);
            return json_resp(conn, 401, json!({"error": "unauthorized"}));
        };
        if s.object_401s > 0 {
            s.object_401s -= 1;
            drop(s);
            return json_resp(conn, 401, json!({"error": "unauthorized"}));
        }
        s.sessions.get_mut(&token).unwrap().2 += 1;
    }
    let jbody: Value = if body.first() == Some(&b'{') {
        serde_json::from_slice(body).unwrap_or(Value::Null)
    } else {
        Value::Null
    };
    let google = !is_object && path.starts_with("/v1/") && method == "POST";
    if google && jbody.get("idToken").and_then(Value::as_str) != Some(ID_TOKEN) {
        drop(s);
        return json_resp(conn, 401, json!({"error": "unauthorized"}));
    }
    let device_pk = jbody
        .get("devicePublicKey")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let session = bearer.as_ref().and_then(|t| s.sessions.get(t)).cloned();
    match (method, path) {
        ("POST", "/v1/backup/status") => {
            let exists = s.recovery.is_some();
            let last = s.verified.len() as i64;
            drop(s);
            json_resp(
                conn,
                200,
                json!({
                    "available": true, "eligible": true, "access": "full", "reason": null, "message": null,
                    "account_id": ACCOUNT_ID, "last_backup_at": if last > 0 { json!(1_700_000_000_000i64) } else { Value::Null },
                    "bytes_stored": 0, "retired_bytes": 0, "soft_cap_bytes": 5, "hard_cap_bytes": 10,
                    "soft_cap_reached": false, "hard_cap_reached": false, "series": 1, "restorable_until": null,
                    "recovery_key": {"exists": exists, "version": 1, "updated_at": null, "reconfirm_needed": false}
                }),
            )
        }
        ("POST", "/v1/backup/begin") => {
            let mode = jbody
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if mode == "upload" {
                if s.slot_held_by_other {
                    drop(s);
                    return json_resp(conn, 409, json!({"error": "upload_in_progress"}));
                }
                if s.already_done && jbody.get("manual") != Some(&json!(true)) {
                    drop(s);
                    return json_resp(
                        conn,
                        409,
                        json!({"error": "already_done", "last_backup_at": 1}),
                    );
                }
            }
            s.counter += 1;
            let snap = format!("snap-{}", s.counter);
            let token = format!("tok-{}", s.counter);
            s.sessions.insert(token.clone(), (mode, snap.clone(), 0));
            drop(s);
            json_resp(
                conn,
                200,
                json!({
                    "token": token, "snapshot_id": snap, "account_id": ACCOUNT_ID,
                    "expires_at": 4_000_000_000_000i64, "max_object_bytes": 16 * 1024 * 1024, "budget_bytes": 10_000_000_000i64,
                    "soft_cap_reached": false
                }),
            )
        }
        ("POST", "/v1/backup/remove_all") => {
            if jbody.get("confirm").and_then(Value::as_str) != Some("remove_all") {
                drop(s);
                return json_resp(conn, 400, json!({"error": "confirm_required"}));
            }
            if s.slot_held_by_other {
                drop(s);
                return json_resp(conn, 409, json!({"error": "upload_in_progress"}));
            }
            let removed = s.committed.len() as u64;
            s.committed.clear();
            s.verified.clear();
            s.manifests.clear();
            let objects = s.chunks.len() as u64;
            s.chunks.clear();
            drop(s);
            json_resp(conn, 200, json!({"removed_snapshots": removed, "removed_objects": objects, "done": true}))
        }
        ("POST", "/v1/backup/start_fresh") => {
            if jbody.get("confirm").and_then(Value::as_bool) != Some(true) {
                drop(s);
                return json_resp(conn, 400, json!({"error": "reset_confirm_required"}));
            }
            drop(s);
            json_resp(conn, 200, json!({"status": "approved", "tursoToken": "tok", "tursoDatabaseUrl": "libsql://fresh.example"}))
        }
        ("POST", "/v1/backup/snapshots") => {
            let list: Vec<Value> = s.committed.iter().filter(|(id, _)| s.verified.contains(id)).map(|(id, ids)| {
                json!({"id": id, "series": "dev-old", "kind": "daily", "created_at": 1_700_000_000_000i64, "bytes": 1, "chunks": ids.len(), "keep_until": null})
            }).collect();
            drop(s);
            json_resp(
                conn,
                200,
                json!({"account_id": ACCOUNT_ID, "snapshots": list}),
            )
        }
        ("POST", "/v1/backup/missing") => {
            s.missing_calls += 1;
            let ids: Vec<String> = jbody["chunkIds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            let missing: Vec<String> = ids
                .into_iter()
                .filter(|i| !s.chunks.contains_key(i))
                .collect();
            drop(s);
            json_resp(conn, 200, json!({"missing": missing}))
        }
        ("PUT", p) if p.starts_with("/v1/backup/chunk/") => {
            if headers.get("content-length").is_none() {
                drop(s);
                return json_resp(conn, 411, json!({"error": "length_required"}));
            }
            if body.len() > 16 * 1024 * 1024 {
                drop(s);
                return json_resp(conn, 413, json!({"error": "too_large"}));
            }
            if s.fail_puts_after.is_some_and(|n| s.puts >= n) {
                drop(s);
                return json_resp(conn, 400, json!({"error": "bad_object"}));
            }
            let id = p.trim_start_matches("/v1/backup/chunk/").to_string();
            s.chunks.insert(id, body.to_vec());
            s.puts += 1;
            drop(s);
            json_resp(conn, 200, json!({"stored": true, "bytes": body.len()}))
        }
        ("PUT", "/v1/backup/manifest") => {
            let snap = session.unwrap().1;
            s.manifests.insert(snap, body.to_vec());
            drop(s);
            json_resp(conn, 200, json!({"stored": true, "bytes": body.len()}))
        }
        ("POST", "/v1/backup/commit") => {
            let snap = session.unwrap().1;
            if !s.manifests.contains_key(&snap) {
                drop(s);
                return json_resp(conn, 409, json!({"error": "manifest_missing"}));
            }
            let ids: Vec<String> = jbody["chunkIds"]
                .as_array()
                .unwrap()
                .iter()
                .map(|v| v.as_str().unwrap().to_string())
                .collect();
            let missing: Vec<&String> = ids.iter().filter(|i| !s.chunks.contains_key(*i)).collect();
            if !missing.is_empty() {
                let m: Vec<String> = missing.into_iter().cloned().collect();
                drop(s);
                return json_resp(conn, 409, json!({"error": "missing_chunks", "missing": m}));
            }
            let again = s.committed.iter().any(|(i, _)| *i == snap);
            if !again {
                s.committed.push((snap.clone(), ids.clone()));
            }
            drop(s);
            json_resp(
                conn,
                200,
                json!({"snapshot_id": snap, "bytes": 1, "chunks": ids.len(), "bytes_stored": 1, "soft_cap_reached": false, "already_committed": again}),
            )
        }
        ("POST", "/v1/backup/verify") => {
            let snap = session.unwrap().1;
            s.verified.push(snap.clone());
            drop(s);
            json_resp(
                conn,
                200,
                json!({"verified": true, "snapshot_id": snap, "verified_at": 1}),
            )
        }
        ("GET", p) if p.starts_with("/v1/backup/chunk/") => {
            let id = p.trim_start_matches("/v1/backup/chunk/");
            let mut found = s.chunks.get(id).cloned();
            if s.corrupt_on_get {
                if let Some(b) = found.as_mut() {
                    for x in b.iter_mut().skip(20) {
                        *x ^= 0x55;
                    }
                }
            }
            drop(s);
            match found {
                Some(b) => respond(conn, 200, "application/octet-stream", &b, ""),
                None => json_resp(conn, 404, json!({"error": "not_found"})),
            }
        }
        ("GET", p) if p.starts_with("/v1/backup/manifest/") => {
            let id = p.trim_start_matches("/v1/backup/manifest/");
            let found = s.manifests.get(id).cloned();
            drop(s);
            match found {
                Some(b) => respond(conn, 200, "application/octet-stream", &b, ""),
                None => json_resp(conn, 404, json!({"error": "not_found"})),
            }
        }
        ("POST", "/v1/recovery/put") => {
            let blob = STANDARD
                .decode(jbody["blob"].as_str().unwrap_or(""))
                .unwrap_or_default();
            let ver = STANDARD
                .decode(jbody["verifierPublicKey"].as_str().unwrap_or(""))
                .unwrap_or_default();
            // As the Worker: the version must be the blob's first byte (the wrap format).
            if jbody["version"].as_i64() != blob.first().map(|b| i64::from(*b)) {
                drop(s);
                return json_resp(conn, 400, json!({"error": "invalid_recovery_blob"}));
            }
            if let Some((_, old_pk)) = s.recovery.clone() {
                let Some(nonce) = jbody.get("nonce").and_then(Value::as_str) else {
                    drop(s);
                    return json_resp(conn, 403, json!({"error": "recovery_proof_required"}));
                };
                let sig = STANDARD
                    .decode(jbody["signature"].as_str().unwrap_or(""))
                    .unwrap_or_default();
                let msg = format!(
                    "whimbrel recovery replace v1\n{ACCOUNT_ID}\n{nonce}\n{device_pk}\n{}",
                    jbody["verifierPublicKey"].as_str().unwrap_or("")
                );
                if !s.nonces.remove(nonce) || !verifies(&old_pk, &msg, &sig) {
                    drop(s);
                    return json_resp(conn, 403, json!({"error": "recovery_proof_invalid"}));
                }
            }
            s.recovery = Some((blob, ver));
            drop(s);
            json_resp(conn, 200, json!({"status": "ok", "account_id": ACCOUNT_ID}))
        }
        ("POST", "/v1/recovery/challenge") => {
            if s.recovery.is_none() {
                drop(s);
                return json_resp(conn, 404, json!({"error": "recovery_unavailable"}));
            }
            s.counter += 1;
            let nonce = format!("{:048x}", s.counter);
            s.nonces.insert(nonce.clone());
            drop(s);
            json_resp(
                conn,
                200,
                json!({"account_id": ACCOUNT_ID, "nonce": nonce, "expires_at": 4_000_000_000_000i64}),
            )
        }
        ("POST", "/v1/recovery/enroll") => {
            if s.wrong_proofs >= 5 {
                drop(s);
                return respond(
                    conn,
                    429,
                    "application/json",
                    br#"{"error":"rate_limited"}"#,
                    "Retry-After: 600\r\n",
                );
            }
            let Some((blob, pk)) = s.recovery.clone() else {
                drop(s);
                return json_resp(conn, 404, json!({"error": "recovery_unavailable"}));
            };
            let nonce = jbody["nonce"].as_str().unwrap_or("").to_string();
            let sig = STANDARD
                .decode(jbody["signature"].as_str().unwrap_or(""))
                .unwrap_or_default();
            let msg = format!("whimbrel recovery v1\n{ACCOUNT_ID}\n{nonce}\n{device_pk}");
            if !s.nonces.remove(&nonce) {
                s.wrong_proofs += 1;
                drop(s);
                return json_resp(conn, 403, json!({"error": "challenge_invalid"}));
            }
            if !verifies(&pk, &msg, &sig) {
                s.wrong_proofs += 1;
                drop(s);
                return json_resp(conn, 403, json!({"error": "recovery_proof_invalid"}));
            }
            s.wrong_proofs = 0;
            drop(s);
            json_resp(
                conn,
                200,
                json!({
                    "status": "approved", "account_id": ACCOUNT_ID, "recovery_blob": STANDARD.encode(blob),
                    "recovery_version": 1, "tursoToken": "t", "tursoDatabaseUrl": "libsql://x"
                }),
            )
        }
        _ => {
            drop(s);
            json_resp(conn, 404, json!({"error": "not_found"}))
        }
    }
}

fn verifies(pk: &[u8], msg: &str, sig: &[u8]) -> bool {
    let (Ok(pk), Ok(sig)) = (<[u8; 32]>::try_from(pk), <[u8; 64]>::try_from(sig)) else {
        return false;
    };
    VerifyingKey::from_bytes(&pk)
        .map(|k| {
            k.verify(msg.as_bytes(), &Signature::from_bytes(&sig))
                .is_ok()
        })
        .unwrap_or(false)
}
