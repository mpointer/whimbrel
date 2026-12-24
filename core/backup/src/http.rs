//! The client for the hosted backup routes (spec section 19.1). Blocking (`ureq`, like `core/llm` and
//! `api::sync_ops`): shells call it off the UI thread and off the store queue.
//!
//! Two kinds of call. The Google-token routes (`status`, `begin`, `snapshots`, recovery) carry
//! `{idToken, devicePublicKey}` in the JSON body; an [`AuthSource`] supplies them fresh on every attempt,
//! because ID tokens expire. The object routes carry `Authorization: Bearer <token>` from `begin`.
//!
//! Every server answer becomes one [`ServerError`] variant, so a shell never parses an error body.
//! Network errors and 5xx answers are retried with backoff; nothing else is, except one immediate retry of
//! the first 401 on a new session (the KV record can lag across locations right after `begin`).

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};

/// A Google ID token and this device's public key (base64), as the Worker's other routes take them.
#[derive(Debug, Clone)]
pub struct Auth {
    pub id_token: String,
    pub device_public_key: String,
}

pub trait AuthSource: Send + Sync {
    /// A currently valid ID token. Called once per attempt.
    fn auth(&self) -> Result<Auth, ServerError>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerError {
    /// 403 `backups_not_available`: the plan has no hosted backups (the server's words).
    NotAvailable {
        reason: String,
        message: String,
    },
    /// 403 `backups_not_available` with reason `not_rolled_out`.
    NotRolledOut,
    /// 403 `backup_cap_reached`; `retired` is true for `reason: "retired_bytes"`.
    CapReached {
        retired: bool,
    },
    /// 409 `already_done`: a verified daily snapshot exists in the last 20 hours.
    AlreadyDone,
    TooManySeries,
    /// 409 `upload_in_progress`: another computer, or server cleanup, holds the upload slot.
    UploadInProgress,
    ManifestMissing,
    MissingChunks,
    /// 409 `already_committed` (a race the server could not resolve; the snapshot exists).
    AlreadyCommitted,
    RecoveryProofRequired,
    /// 403 `challenge_invalid` or `recovery_proof_invalid`: a wrong, replayed or expired proof.
    ChallengeInvalid,
    /// 429: five wrong proofs; `retry_after_s` when the server said how long.
    RecoveryPaused {
        retry_after_s: Option<u64>,
    },
    /// 404 `recovery_unavailable`: no recovery key stored (or not rolled out).
    RecoveryUnavailable,
    DeviceUnavailable,
    /// 401 on a Google-token route: sign in again.
    Unauthorized,
    /// 401 on an object route after the one immediate retry, or a session that ended.
    SessionExpired,
    /// 503 `backups_unavailable`: this server has no bucket.
    Unavailable,
    NotFound,
    /// 413: an object over the server's limit.
    TooLarge,
    /// 403 with another code (a revoked device, a session of the wrong mode).
    Forbidden(String),
    /// The request never got an answer.
    Network,
    Server(u16),
    Other {
        status: u16,
        code: String,
    },
}

impl ServerError {
    /// Worth trying again later without any change.
    pub fn retryable(&self) -> bool {
        matches!(self, ServerError::Network | ServerError::Server(_))
    }

    /// Stable strings the shells switch on to pick their words.
    pub fn user_code(&self) -> &'static str {
        match self {
            ServerError::NotAvailable { .. } => "not_available",
            ServerError::NotRolledOut => "not_rolled_out",
            ServerError::CapReached { retired: false } => "storage_full",
            ServerError::CapReached { retired: true } => "retired_bytes",
            ServerError::AlreadyDone => "already_done",
            ServerError::TooManySeries => "too_many_computers",
            ServerError::UploadInProgress => "busy",
            ServerError::ManifestMissing | ServerError::MissingChunks => "incomplete_upload",
            ServerError::AlreadyCommitted => "already_committed",
            ServerError::RecoveryProofRequired => "proof_required",
            ServerError::ChallengeInvalid => "wrong_key",
            ServerError::RecoveryPaused { .. } => "recovery_paused",
            ServerError::RecoveryUnavailable => "no_recovery_key",
            ServerError::DeviceUnavailable => "device_unavailable",
            ServerError::Unauthorized => "signed_out",
            ServerError::SessionExpired => "session_expired",
            ServerError::Unavailable => "not_set_up",
            ServerError::NotFound => "not_found",
            ServerError::TooLarge => "too_large",
            ServerError::Forbidden(c) if c == "start_fresh_not_available" => "start_fresh_not_available",
            ServerError::Forbidden(_) => "forbidden",
            ServerError::Network => "offline",
            ServerError::Server(_) => "server_error",
            ServerError::Other { code, .. } if code == "start_fresh_superseded" => "start_fresh_superseded",
            ServerError::Other { code, .. } if code == "reset_in_progress" => "reset_in_progress",
            ServerError::Other { .. } => "server_error",
        }
    }
}

impl std::fmt::Display for ServerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ServerError::NotAvailable { message, .. } if !message.is_empty() => {
                f.write_str(message)
            }
            other => write!(f, "backup server: {}", other.user_code()),
        }
    }
}

impl std::error::Error for ServerError {}

pub type HttpResult<T> = Result<T, ServerError>;

#[derive(Clone)]
pub struct RetryPolicy {
    /// Total tries for one call (so 6 means 5 retries).
    pub attempts: u32,
    /// Delay before the first retry; it doubles each time.
    pub base_delay: Duration,
    pub sleep: fn(Duration),
}

impl Default for RetryPolicy {
    fn default() -> Self {
        RetryPolicy {
            attempts: 6,
            base_delay: Duration::from_millis(500),
            sleep: std::thread::sleep,
        }
    }
}

impl RetryPolicy {
    /// Tests: same attempts, no waiting.
    pub fn instant() -> Self {
        RetryPolicy {
            sleep: |_| {},
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Upload,
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Daily,
    BeforeRestore,
}

#[derive(Debug, Clone, Copy)]
pub struct BeginRequest {
    pub mode: Mode,
    pub kind: Kind,
    /// "Back up now": skips the 20 hour rule.
    pub manual: bool,
}

/// An open session on the server. The token is a bearer secret: it is never logged or printed.
pub struct Session {
    token: String,
    pub snapshot_id: String,
    pub account_id: String,
    pub expires_at: i64,
    pub max_object_bytes: u64,
    pub budget_bytes: u64,
    pub mode: Mode,
    proven: AtomicBool,
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Session({}, <token>)", self.snapshot_id)
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct RecoveryKeyStatus {
    #[serde(default)]
    pub exists: bool,
    pub version: Option<i64>,
    pub updated_at: Option<i64>,
    #[serde(default)]
    pub reconfirm_needed: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Status {
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub eligible: bool,
    /// `full`, `restore_only` or `none`: what the server said, rendered as is.
    #[serde(default)]
    pub access: String,
    pub reason: Option<String>,
    pub message: Option<String>,
    #[serde(default)]
    pub account_id: String,
    pub last_backup_at: Option<i64>,
    #[serde(default)]
    pub bytes_stored: u64,
    #[serde(default)]
    pub retired_bytes: u64,
    #[serde(default)]
    pub soft_cap_bytes: u64,
    #[serde(default)]
    pub hard_cap_bytes: u64,
    #[serde(default)]
    pub soft_cap_reached: bool,
    #[serde(default)]
    pub hard_cap_reached: bool,
    #[serde(default)]
    pub series: u64,
    pub restorable_until: Option<i64>,
    #[serde(default)]
    pub recovery_key: RecoveryKeyStatus,
}

#[derive(Debug, Clone, Deserialize)]
pub struct SnapshotInfo {
    pub id: String,
    pub series: String,
    pub kind: String,
    pub created_at: i64,
    pub bytes: u64,
    pub chunks: u64,
    pub keep_until: Option<i64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Snapshots {
    pub account_id: String,
    pub snapshots: Vec<SnapshotInfo>,
}

/// One call of "Remove from backups too". `done: false` means more is left: ask again.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct RemoveAllResult {
    pub removed_snapshots: u64,
    pub removed_objects: u64,
    pub done: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct CommitResult {
    pub snapshot_id: String,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub chunks: u64,
    #[serde(default)]
    pub bytes_stored: u64,
    #[serde(default)]
    pub soft_cap_reached: bool,
    #[serde(default)]
    pub already_committed: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Challenge {
    pub account_id: String,
    pub nonce: String,
    pub expires_at: i64,
}

/// What Start fresh returns: a token and URL for the new, empty sync database.
#[derive(Clone, Deserialize)]
pub struct StartedFresh {
    #[serde(rename = "tursoToken")]
    pub turso_token: String,
    #[serde(rename = "tursoDatabaseUrl")]
    pub turso_database_url: String,
}

impl std::fmt::Debug for StartedFresh {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "StartedFresh(<redacted>)")
    }
}

#[derive(Clone, Deserialize)]
pub struct Enrolled {
    pub account_id: String,
    pub recovery_blob: String,
    pub recovery_version: i64,
    #[serde(rename = "tursoToken")]
    pub turso_token: String,
    #[serde(rename = "tursoDatabaseUrl")]
    pub turso_database_url: String,
}

impl std::fmt::Debug for Enrolled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Enrolled({}, <redacted>)", self.account_id)
    }
}

/// What `recovery/put` stores, both fields base64.
pub struct RecoveryPut<'a> {
    pub blob_b64: &'a str,
    pub verifier_public_key_b64: &'a str,
    pub version: i64,
    /// Replacing an existing key: the nonce from `recovery_challenge` and the CURRENT key's signature.
    pub proof: Option<(&'a str, &'a str)>,
}

pub struct BackupClient {
    base: String,
    agent: ureq::Agent,
    auth: Box<dyn AuthSource>,
    retry: RetryPolicy,
}

enum Body<'a> {
    None,
    Json(Value),
    Bytes(&'a [u8]),
}

fn parse_error(status: u16, retry_after: Option<u64>, body: &str) -> ServerError {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    let code = v
        .get("error")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let reason = v
        .get("reason")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    match (status, code.as_str()) {
        (401, _) => ServerError::Unauthorized,
        (403, "backups_not_available") if reason == "not_rolled_out" => ServerError::NotRolledOut,
        (403, "backups_not_available") => ServerError::NotAvailable {
            reason,
            message: v
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string(),
        },
        (403, "backup_cap_reached") => ServerError::CapReached {
            retired: reason == "retired_bytes",
        },
        (403, "recovery_proof_required") => ServerError::RecoveryProofRequired,
        (403, "challenge_invalid") | (403, "recovery_proof_invalid") => {
            ServerError::ChallengeInvalid
        }
        (403, _) => ServerError::Forbidden(code),
        (404, "recovery_unavailable") => ServerError::RecoveryUnavailable,
        (404, _) => ServerError::NotFound,
        (409, "already_done") => ServerError::AlreadyDone,
        (409, "too_many_series") => ServerError::TooManySeries,
        (409, "upload_in_progress") => ServerError::UploadInProgress,
        (409, "manifest_missing") => ServerError::ManifestMissing,
        (409, "missing_chunks") => ServerError::MissingChunks,
        (409, "already_committed") => ServerError::AlreadyCommitted,
        (409, "device_unavailable") => ServerError::DeviceUnavailable,
        (413, _) => ServerError::TooLarge,
        (429, _) => ServerError::RecoveryPaused {
            retry_after_s: retry_after,
        },
        (503, "backups_unavailable") => ServerError::Unavailable,
        (s, _) if s >= 500 => ServerError::Server(s),
        (s, _) => ServerError::Other { status: s, code },
    }
}

impl BackupClient {
    pub fn new(base_url: &str, auth: Box<dyn AuthSource>) -> Self {
        BackupClient {
            base: base_url.trim_end_matches('/').to_string(),
            agent: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(15))
                .timeout(Duration::from_secs(120))
                .build(),
            auth,
            retry: RetryPolicy::default(),
        }
    }

    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// One attempt. Returns the body bytes of a 2xx answer.
    fn once(
        &self,
        method: &str,
        path: &str,
        body: &Body<'_>,
        bearer: Option<&str>,
        google: bool,
    ) -> HttpResult<Vec<u8>> {
        let url = format!("{}/{}", self.base, path.trim_start_matches('/'));
        let mut req = self.agent.request(method, &url);
        if let Some(t) = bearer {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let result = match body {
            Body::Bytes(b) => req
                .set("Content-Type", "application/octet-stream")
                .send_bytes(b),
            Body::Json(v) => {
                let mut v = v.clone();
                if google {
                    let a = self.auth.auth()?;
                    v["idToken"] = json!(a.id_token);
                    v["devicePublicKey"] = json!(a.device_public_key);
                }
                req.send_json(v)
            }
            Body::None if method == "GET" => req.call(),
            Body::None => req.send_bytes(&[]),
        };
        match result {
            Ok(resp) => {
                let mut out = Vec::new();
                resp.into_reader()
                    .take(64 * 1024 * 1024)
                    .read_to_end(&mut out)
                    .map_err(|_| ServerError::Network)?;
                Ok(out)
            }
            Err(ureq::Error::Status(code, resp)) => {
                let retry_after = resp
                    .header("retry-after")
                    .and_then(|v| v.trim().parse().ok());
                let text = resp.into_string().unwrap_or_default();
                Err(parse_error(code, retry_after, &text))
            }
            Err(ureq::Error::Transport(_)) => Err(ServerError::Network),
        }
    }

    /// With retries for network errors and 5xx.
    fn send(
        &self,
        method: &str,
        path: &str,
        body: &Body<'_>,
        bearer: Option<&str>,
        google: bool,
    ) -> HttpResult<Vec<u8>> {
        let mut delay = self.retry.base_delay;
        let mut attempt = 1;
        loop {
            match self.once(method, path, body, bearer, google) {
                Err(e) if e.retryable() && attempt < self.retry.attempts => {
                    (self.retry.sleep)(delay);
                    delay = delay.saturating_mul(2);
                    attempt += 1;
                }
                other => return other,
            }
        }
    }

    fn json_call<T: for<'de> Deserialize<'de>>(&self, path: &str, body: Value) -> HttpResult<T> {
        let bytes = self.send("POST", path, &Body::Json(body), None, true)?;
        serde_json::from_slice(&bytes).map_err(|_| ServerError::Other {
            status: 200,
            code: "bad_json".into(),
        })
    }

    /// An object-route call: the bearer token, one immediate retry of a 401 until the session has
    /// answered once (KV can lag right after `begin`), then `SessionExpired`.
    fn session_call(
        &self,
        s: &Session,
        method: &str,
        path: &str,
        body: Body<'_>,
    ) -> HttpResult<Vec<u8>> {
        let mut r = self.send(method, path, &body, Some(&s.token), false);
        if matches!(r, Err(ServerError::Unauthorized)) && !s.proven.load(Ordering::Relaxed) {
            r = self.send(method, path, &body, Some(&s.token), false);
        }
        match r {
            Ok(b) => {
                s.proven.store(true, Ordering::Relaxed);
                Ok(b)
            }
            Err(ServerError::Unauthorized) => Err(ServerError::SessionExpired),
            Err(e) => Err(e),
        }
    }

    // Google-token routes.

    pub fn status(&self) -> HttpResult<Status> {
        self.json_call("v1/backup/status", json!({}))
    }

    pub fn begin(&self, req: BeginRequest) -> HttpResult<Session> {
        #[derive(Deserialize)]
        struct R {
            token: String,
            snapshot_id: String,
            account_id: String,
            expires_at: i64,
            max_object_bytes: u64,
            #[serde(default)]
            budget_bytes: u64,
        }
        let mut body = json!({
            "mode": match req.mode { Mode::Upload => "upload", Mode::Restore => "restore" },
        });
        if req.mode == Mode::Upload {
            body["kind"] = json!(match req.kind {
                Kind::Daily => "daily",
                Kind::BeforeRestore => "before_restore",
            });
            if req.manual {
                body["manual"] = json!(true);
            }
        }
        let r: R = self.json_call("v1/backup/begin", body)?;
        Ok(Session {
            token: r.token,
            snapshot_id: r.snapshot_id,
            account_id: r.account_id,
            expires_at: r.expires_at,
            max_object_bytes: r.max_object_bytes,
            budget_bytes: r.budget_bytes,
            mode: req.mode,
            proven: AtomicBool::new(false),
        })
    }

    /// "Remove from backups too" (irreversible): deletes every snapshot of the account and its objects now. A
    /// computer may do it while backups are allowed or in the 30 day grace after a lapse. 409 `upload_in_progress`
    /// while an upload or cleanup holds the slot ([`ServerError::UploadInProgress`]); 429 after 10 calls an hour
    /// ([`ServerError::RecoveryPaused`], the same mapping every 429 gets). Ask again while `done` is false.
    pub fn remove_all(&self) -> HttpResult<RemoveAllResult> {
        self.json_call("v1/backup/remove_all", json!({ "confirm": "remove_all" }))
    }

    /// Start fresh with this library: the server makes a new, empty sync database, signs every other
    /// computer out and keeps the old database 30 days. Only a computer that joined by recovery key in the
    /// last 30 days may ask (403 `start_fresh_not_available`). `request_id` is made once per attempt and
    /// reused on a retry, so a lost reply gets the same database back.
    pub fn start_fresh(&self, request_id: &str) -> HttpResult<StartedFresh> {
        self.json_call("v1/backup/start_fresh", json!({ "confirm": true, "request_id": request_id }))
    }

    pub fn snapshots(&self) -> HttpResult<Snapshots> {
        self.json_call("v1/backup/snapshots", json!({}))
    }

    pub fn recovery_put(&self, p: &RecoveryPut<'_>) -> HttpResult<()> {
        let mut body = json!({
            "blob": p.blob_b64,
            "verifierPublicKey": p.verifier_public_key_b64,
            "version": p.version,
        });
        if let Some((nonce, signature)) = p.proof {
            body["nonce"] = json!(nonce);
            body["signature"] = json!(signature);
        }
        if p.proof.is_some() {
            // One attempt, as for enrolment: the server consumes the challenge before it answers, so a second try of
            // the same proof reads as a wrong key and counts toward the pause.
            self.once("POST", "v1/recovery/put", &Body::Json(body), None, true)?;
            return Ok(());
        }
        let _: Value = self.json_call("v1/recovery/put", body)?;
        Ok(())
    }

    pub fn recovery_challenge(&self) -> HttpResult<Challenge> {
        self.json_call("v1/recovery/challenge", json!({}))
    }

    pub fn recovery_enroll(
        &self,
        nonce: &str,
        signature_b64: &str,
        platform: Option<&str>,
    ) -> HttpResult<Enrolled> {
        let mut body = json!({ "nonce": nonce, "signature": signature_b64 });
        if let Some(p) = platform {
            body["platform"] = json!(p);
        }
        // One attempt, never retried: the server consumes the challenge before it answers, so a second try of the
        // same proof is a replay, and a replay counts as a wrong proof toward the 5-in-10-minutes pause.
        let bytes = self.once("POST", "v1/recovery/enroll", &Body::Json(body), None, true)?;
        serde_json::from_slice(&bytes).map_err(|_| ServerError::Other {
            status: 200,
            code: "bad_json".into(),
        })
    }

    // Object routes (bearer).

    /// Which of `ids` the server does not hold (an old chunk no snapshot references counts as missing).
    pub fn missing(&self, s: &Session, ids: &[String]) -> HttpResult<Vec<String>> {
        let bytes = self.session_call(
            s,
            "POST",
            "v1/backup/missing",
            Body::Json(json!({ "chunkIds": ids })),
        )?;
        let v: Value = serde_json::from_slice(&bytes).map_err(|_| ServerError::Other {
            status: 200,
            code: "bad_json".into(),
        })?;
        Ok(v.get("missing")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| x.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default())
    }

    pub fn put_chunk(&self, s: &Session, id: &str, sealed: &[u8]) -> HttpResult<()> {
        self.session_call(
            s,
            "PUT",
            &format!("v1/backup/chunk/{id}"),
            Body::Bytes(sealed),
        )
        .map(|_| ())
    }

    pub fn put_manifest(&self, s: &Session, sealed: &[u8]) -> HttpResult<()> {
        self.session_call(s, "PUT", "v1/backup/manifest", Body::Bytes(sealed))
            .map(|_| ())
    }

    pub fn commit(&self, s: &Session, chunk_ids: &[String]) -> HttpResult<CommitResult> {
        let bytes = self.session_call(
            s,
            "POST",
            "v1/backup/commit",
            Body::Json(json!({ "chunkIds": chunk_ids })),
        )?;
        serde_json::from_slice(&bytes).map_err(|_| ServerError::Other {
            status: 200,
            code: "bad_json".into(),
        })
    }

    pub fn verify(&self, s: &Session) -> HttpResult<()> {
        self.session_call(s, "POST", "v1/backup/verify", Body::Json(json!({})))
            .map(|_| ())
    }

    pub fn get_chunk(&self, s: &Session, id: &str) -> HttpResult<Vec<u8>> {
        self.session_call(s, "GET", &format!("v1/backup/chunk/{id}"), Body::None)
    }

    pub fn get_manifest(&self, s: &Session, snapshot_id: &str) -> HttpResult<Vec<u8>> {
        self.session_call(
            s,
            "GET",
            &format!("v1/backup/manifest/{snapshot_id}"),
            Body::None,
        )
    }
}
