//! Sync device enrollment (M3.0 part 2, Task 11), moved from apps/macos
//! `SyncClient.swift` (the auth Worker's routes) and the status/decision logic of
//! `SyncState.swift`. Network only, no `Store`; the ID token and device keys are
//! arguments. The polling loops, Keychain (`SyncKeychain`), the Google Sign-In browser
//! hop and the Devices UI stay in the shell.

use std::time::Duration;

/// Mirrors the Swift `SyncStatus` enum. `Display` never prints the Turso token or
/// database URL (`\.ready`'s payload), so a status can be logged safely.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum SyncStatus {
    NotSignedIn,
    SigningIn,
    WaitingForApproval,
    /// Approved but no group key held yet: the 5-minute handoff TTL expired before this
    /// device polled again, or the approving device couldn't be identified. Another
    /// already-approved device must re-approve this one.
    WaitingForGroupKey,
    Ready {
        turso_token: String,
        turso_database_url: String,
    },
    /// The free plan's one computer / one phone are taken; `holders` are the devices
    /// holding that slot. Nothing was enrolled.
    DeviceLimit {
        kind: String,
        holders: Vec<LimitHolder>,
    },
    /// Too many sign-in attempts; transient.
    RateLimited,
    Error {
        message: String,
    },
}

/// A device holding a free-plan slot, as `409 device_limit` lists it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LimitHolder {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
}

impl std::fmt::Display for SyncStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncStatus::NotSignedIn => write!(f, "notSignedIn"),
            SyncStatus::SigningIn => write!(f, "signingIn"),
            SyncStatus::WaitingForApproval => write!(f, "waitingForApproval"),
            SyncStatus::WaitingForGroupKey => write!(f, "waitingForGroupKey"),
            SyncStatus::Ready { .. } => write!(f, "ready"),
            SyncStatus::DeviceLimit { kind, .. } => write!(f, "deviceLimit({kind})"),
            SyncStatus::RateLimited => write!(f, "rateLimited"),
            SyncStatus::Error { message } => write!(f, "error({message})"),
        }
    }
}

/// What happened, as the shell observed it; [`next_status`] folds it into the status.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum EnrollmentEvent {
    /// "Enable Sync" was pressed.
    SignInStarted,
    /// `POST /v1/auth/google` answered `pending`.
    AuthPending,
    /// `POST /v1/auth/google` answered `approved`; `group_key_held` is whether the
    /// shell now holds a group key after [`group_key_decision`] and the unwrap.
    AuthApproved {
        turso_token: String,
        turso_database_url: String,
        group_key_held: bool,
    },
    /// The user closed the sign-in window on purpose: back to the pre-sign-in state,
    /// not an error.
    SignInCancelled,
    /// `POST /v1/auth/google` answered `409 device_limit`.
    AuthDeviceLimit {
        kind: String,
        holders: Vec<LimitHolder>,
    },
    /// `POST /v1/auth/google` answered `429`.
    RateLimited,
    Failed {
        message: String,
    },
}

/// The enrollment state machine `SyncState` runs. Pure.
pub fn next_status(_current: &SyncStatus, event: &EnrollmentEvent) -> SyncStatus {
    match event {
        EnrollmentEvent::SignInStarted => SyncStatus::SigningIn,
        EnrollmentEvent::AuthPending => SyncStatus::WaitingForApproval,
        EnrollmentEvent::AuthApproved { turso_token, turso_database_url, group_key_held } => {
            if *group_key_held {
                SyncStatus::Ready { turso_token: turso_token.clone(), turso_database_url: turso_database_url.clone() }
            } else {
                SyncStatus::WaitingForGroupKey
            }
        }
        EnrollmentEvent::SignInCancelled => SyncStatus::NotSignedIn,
        EnrollmentEvent::AuthDeviceLimit { kind, holders } => SyncStatus::DeviceLimit { kind: kind.clone(), holders: holders.clone() },
        EnrollmentEvent::RateLimited => SyncStatus::RateLimited,
        EnrollmentEvent::Failed { message } => SyncStatus::Error { message: message.clone() },
    }
}

/// How to obtain this device's group key from an `approved` auth result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GroupKeyDecision {
    /// A wrapped key came back: unwrap it with each other approved device's public key.
    Unwrap,
    /// Routine re-auth: keep the key already held.
    Keep,
    /// This is the account's first device: generate the group key.
    Generate,
    /// An Nth device whose handoff TTL expired: store nothing and wait to be re-approved.
    WaitForHandoff,
}

/// Resolves the ambiguity of "approved, no wrapped key, no local key": generating a key
/// is only safe when no OTHER approved device exists (else keys would diverge).
pub fn group_key_decision(wrapped_key_present: bool, local_key_held: bool, another_approved_device_exists: bool) -> GroupKeyDecision {
    if wrapped_key_present {
        GroupKeyDecision::Unwrap
    } else if local_key_held {
        GroupKeyDecision::Keep
    } else if another_approved_device_exists {
        GroupKeyDecision::WaitForHandoff
    } else {
        GroupKeyDecision::Generate
    }
}

/// 401/403 are permanent for this device/account (bad token, email not allowed, device
/// revoked): polling should stop rather than hammer the Worker forever. 429, 503
/// `account_deleting` and 409 `reset_in_progress` are transient. The 403s the reset route
/// adds (`other_device_active`, `reset_requires_computer`) never come from auth.
pub fn is_permanent_failure(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Http { status: 401 | 403, .. })
}

/// The sync account was deleted from another device: the shell signs out of sync and drops the key.
pub fn is_account_deleted(error: &WorkerError) -> bool {
    matches!(error, WorkerError::Http { status: 403, body } if body.contains("account_deleted"))
}

/// The user-facing message for a Worker failure (the OAuth/Keychain messages stay in
/// the shell, whose error types they describe).
pub fn user_message(error: &WorkerError) -> String {
    user_message_in(error, "")
}

/// `user_message` in `lang` (a UI language tag; `""` is English), for a shell that renders
/// the message itself rather than the code. The device list is still joined with " or ".
pub fn user_message_in(error: &WorkerError, lang: &str) -> String {
    let (_, source, params) = error.classify();
    // `devices` is a list in `params`; English joins it with " or " (each shell uses its
    // own list formatter when it renders the code).
    let rendered: Vec<(&str, String)> = params
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| {
            let text = match v {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Array(a) => a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(" or "),
                other => other.to_string(),
            };
            (k.as_str(), text)
        })
        .collect();
    let pairs: Vec<(&str, &str)> = rendered.iter().map(|(k, v)| (*k, v.as_str())).collect();
    crate::l10n::text(lang, source, &pairs)
}

impl WorkerError {
    /// The stable code and params a shell localizes this failure from; `user_message`
    /// is the English rendering of the same code.
    pub fn user_code(&self) -> (&'static str, serde_json::Value) {
        let (code, _, params) = self.classify();
        (code, params)
    }

    fn classify(&self) -> (&'static str, &'static str, serde_json::Value) {
        use crate::l10n::keys;
        use serde_json::json;
        let none = json!({});
        match self {
            WorkerError::Http { status: 403, body } if body.contains("device revoked") => {
                ("device_revoked", keys::DEVICE_REVOKED, none)
            }
            WorkerError::Http { status: 403, .. } if is_account_deleted(self) => ("account_deleted", keys::ACCOUNT_DELETED, none),
            WorkerError::Http { status: 403, body } if body.contains("device not approved") => {
                ("device_not_approved", keys::DEVICE_NOT_APPROVED, none)
            }
            WorkerError::Http { status: 403, body } if body.contains("other_device_active") => {
                let names: Vec<String> = serde_json::from_str::<serde_json::Value>(body)
                    .ok()
                    .and_then(|v| v["devices"].as_array().map(|d| d.iter().filter_map(|d| d["name"].as_str().map(str::to_string)).collect()))
                    .unwrap_or_default();
                if names.is_empty() {
                    ("approve_on_other_device_unnamed", keys::APPROVE_ON_OTHER_DEVICE_UNNAMED, none)
                } else {
                    ("approve_on_other_device", keys::APPROVE_ON_OTHER_DEVICE, json!({ "devices": names }))
                }
            }
            WorkerError::Http { status: 403, body } if body.contains("reset_requires_computer") => {
                ("reset_requires_computer", keys::RESET_REQUIRES_COMPUTER, none)
            }
            WorkerError::Http { status: 403, .. } => ("account_not_allowed", keys::ACCOUNT_NOT_ALLOWED, none),
            WorkerError::Http { status: 401, .. } => ("signin_expired", keys::SIGNIN_EXPIRED, none),
            WorkerError::Http { status: 409, body } if body.contains("device_limit") => {
                ("device_limit", keys::DEVICE_LIMIT, none)
            }
            WorkerError::Http { status: 429, .. } => ("rate_limited", keys::RATE_LIMITED, none),
            WorkerError::Http { status: 409, body } if body.contains("reset_in_progress") => ("account_changing", keys::ACCOUNT_CHANGING, none),
            WorkerError::Http { status: 503, body } if body.contains("account_deleting") => ("account_changing", keys::ACCOUNT_CHANGING, none),
            WorkerError::Http { status: 400, body } if body.contains("swap_kind_mismatch") => {
                ("swap_kind_mismatch", keys::SWAP_KIND_MISMATCH, none)
            }
            WorkerError::Http { status: 400, body } if body.contains("wants_required") => {
                ("wants_required", keys::WANTS_REQUIRED, none)
            }
            WorkerError::Http { status: 400, body } if body.contains("reset_confirm_required") => {
                ("reset_confirm_required", keys::RESET_CONFIRM_REQUIRED, none)
            }
            WorkerError::Http { status: 404, body } if body.contains("device not found") => {
                ("device_not_found", keys::DEVICE_NOT_FOUND, none)
            }
            WorkerError::Http { status, .. } => ("server_error", keys::SERVER_ERROR, json!({ "status": status })),
            WorkerError::Network => ("network", keys::NETWORK, none),
            WorkerError::MalformedResponse => ("malformed_response", keys::MALFORMED_RESPONSE, none),
        }
    }
}

// ---- Worker client ----

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum WorkerError {
    Http { status: u16, body: String },
    Network,
    MalformedResponse,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "status", rename_all = "camelCase")]
pub enum GoogleAuthResult {
    Approved {
        turso_token: String,
        turso_database_url: String,
        wrapped_group_key: Option<String>,
    },
    Pending,
    /// `409 device_limit`: nothing was enrolled.
    DeviceLimit {
        kind: String,
        devices: Vec<LimitHolder>,
    },
}

/// `POST /v1/account/plan`: the account's plan and whether the Worker can sell one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AccountPlan {
    pub plan: String,
    pub until: Option<i64>,
    pub interval: Option<String>,
    /// False once a Cloud subscription is cancelled; None from a server that predates it.
    #[serde(default)]
    pub renews: Option<bool>,
    /// `"cloud"` or `"plus"` on a paid plan, None otherwise and from a server that predates it.
    #[serde(default)]
    pub plan_tier: Option<String>,
    /// True only when the Worker can sell Plus (its Plus price ids are set); false from an older Worker.
    #[serde(default)]
    pub plus_available: bool,
    pub billing: bool,
}

/// `POST /v1/ai/balance`: the Whimbrel AI credit left and the newest purchase, in micro-dollars
/// (1,000,000 = $1).
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AiBalance {
    pub balance_micros: i64,
    #[serde(default)]
    pub last_purchase_micros: Option<i64>,
    /// The Plus plan's monthly allowance left, in micro-dollars; 0 when there is none or it expired.
    #[serde(default)]
    pub allowance_micros: i64,
    /// When the allowance resets (ms since the epoch); only meaningful while `allowance_micros > 0`.
    #[serde(default)]
    pub allowance_expires_ms: Option<i64>,
    /// `"cloud"` or `"plus"` on a paid plan, None otherwise and from a server that predates it.
    #[serde(default)]
    pub plan_tier: Option<String>,
}

/// The `POST /v1/billing/checkout` body. `plan` is left out for Cloud: the Worker rejects an explicit null.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CheckoutRequest<'a> {
    id_token: &'a str,
    device_public_key: &'a str,
    interval: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    plan: Option<&'a str>,
}

impl AiBalance {
    /// What the next AI call can draw on: prepaid credit plus any unexpired allowance.
    pub fn spendable_micros(&self) -> i64 {
        self.balance_micros.saturating_add(self.allowance_micros)
    }

    /// Under 10% of the newest purchase is left (the Mac's `AIBalance.isLow`).
    pub fn is_low(&self) -> bool {
        self.last_purchase_micros.is_some_and(|last| last > 0 && self.balance_micros.saturating_mul(10) < last)
    }
}

/// One row of `POST /v1/devices`, with the Worker's own camelCase field names.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceRecord {
    pub id: String,
    pub account_id: String,
    pub public_key: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub platform: Option<String>,
    pub status: String,
    pub enrolled_at_unix_ms: i64,
    #[serde(default)]
    pub revoked_at_unix_ms: Option<i64>,
    /// When the device last made an authenticated call; absent from an older relay.
    #[serde(default)]
    pub last_seen_unix_ms: Option<i64>,
}

/// Typed client for the sync auth Worker's routes (`POST /v1/auth/google`,
/// `POST /v1/devices`, `POST /v1/devices/:id/approve`, `POST /v1/devices/:id/revoke`,
/// `POST /v1/devices/name`, `/v1/devices/swap`, `/v1/waitlist`, `/v1/account/reset`,
/// `/v1/account/delete`). Blocking (`ureq`); the shell calls it off its main
/// thread and never on the store queue.
pub struct WorkerClient {
    base_url: String,
    agent: ureq::Agent,
}

impl WorkerClient {
    pub fn new(base_url: &str) -> Self {
        WorkerClient {
            base_url: base_url.trim_end_matches('/').to_string(),
            agent: ureq::AgentBuilder::new().timeout(Duration::from_secs(30)).build(),
        }
    }

    fn post(&self, path: &str, body: serde_json::Value) -> Result<serde_json::Value, WorkerError> {
        match self.agent.post(&format!("{}/{path}", self.base_url)).send_json(body) {
            Ok(response) => response.into_json().map_err(|_| WorkerError::MalformedResponse),
            Err(ureq::Error::Status(status, response)) => Err(WorkerError::Http {
                status,
                body: response.into_string().unwrap_or_default(),
            }),
            Err(ureq::Error::Transport(_)) => Err(WorkerError::Network),
        }
    }

    /// Non-200 responses come back as [`WorkerError::Http`]; the caller interprets the
    /// status (403 covers both "email not allowed" and "device revoked").
    /// `platform` is `"mac"` or `"windows"`; the iPhone passes `None` (the Worker infers it
    /// from the Google audience).
    pub fn authenticate_google(&self, id_token: &str, device_public_key: &str, platform: Option<&str>) -> Result<GoogleAuthResult, WorkerError> {
        self.auth_google(id_token, device_public_key, platform, false, false)
    }

    /// The user turned sync on by hand: a computer that belonged to a deleted account may make a new one.
    /// Never for a silent renewal or a poll.
    pub fn authenticate_google_start_fresh(&self, id_token: &str, device_public_key: &str, platform: Option<&str>) -> Result<GoogleAuthResult, WorkerError> {
        self.auth_google(id_token, device_public_key, platform, true, false)
    }

    /// The user pressed "Ask to Join Again" on a device that was removed from sync (#1339): the Worker enrols its key
    /// again as a new device, pending until another device approves it. Never for a silent renewal or a poll.
    pub fn authenticate_google_request_again(&self, id_token: &str, device_public_key: &str, platform: Option<&str>) -> Result<GoogleAuthResult, WorkerError> {
        self.auth_google(id_token, device_public_key, platform, true, true)
    }

    fn auth_google(&self, id_token: &str, device_public_key: &str, platform: Option<&str>, start_fresh: bool, request_again: bool) -> Result<GoogleAuthResult, WorkerError> {
        let mut request = serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key });
        if let Some(platform) = platform {
            request["platform"] = platform.into();
        }
        if start_fresh {
            request["startFresh"] = true.into();
        }
        if request_again {
            request["requestAgain"] = true.into();
        }
        let body = match self.post("v1/auth/google", request) {
            Err(WorkerError::Http { status: 409, body }) if body.contains("device_limit") => {
                return serde_json::from_str::<serde_json::Value>(&body)
                    .ok()
                    .and_then(|v| {
                        Some(GoogleAuthResult::DeviceLimit { kind: v["kind"].as_str()?.to_string(), devices: serde_json::from_value(v["devices"].clone()).ok()? })
                    })
                    .ok_or(WorkerError::MalformedResponse);
            }
            other => other?,
        };
        parse_auth_body(&body)
    }

    /// "Use this computer instead": enrols this device as a pending swap for `replace_device_id`,
    /// which keeps syncing until something approves this one.
    pub fn swap_device(&self, id_token: &str, device_public_key: &str, platform: Option<&str>, replace_device_id: &str) -> Result<(), WorkerError> {
        let mut request = serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "replaceDeviceId": replace_device_id });
        if let Some(platform) = platform {
            request["platform"] = platform.into();
        }
        self.post("v1/devices/swap", request).map(|_| ())
    }

    /// `wants` are the Worker's exact strings (`more_devices`, `routines_while_closed`,
    /// `phone_notifications`, `backups`, `practice`).
    pub fn join_waitlist(&self, id_token: &str, device_public_key: &str, wants: &[String], platform: Option<&str>) -> Result<(), WorkerError> {
        let mut request = serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "wants": wants });
        if let Some(platform) = platform {
            request["platform"] = platform.into();
        }
        self.post("v1/waitlist", request).map(|_| ())
    }

    /// The fresh start, from a pending swap computer. Success is `Approved` with no wrapped key:
    /// the caller makes a new group key.
    pub fn reset_account(&self, id_token: &str, device_public_key: &str) -> Result<GoogleAuthResult, WorkerError> {
        let body = self.post("v1/account/reset", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "confirm": true }))?;
        parse_auth_body(&body)
    }

    /// Deletes the account and its sync database, from an approved device.
    pub fn delete_account(&self, id_token: &str, device_public_key: &str) -> Result<(), WorkerError> {
        self.post("v1/account/delete", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "confirm": true }))
            .map(|_| ())
    }

    pub fn account_plan(&self, id_token: &str, device_public_key: &str) -> Result<AccountPlan, WorkerError> {
        let body = self.post("v1/account/plan", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))?;
        serde_json::from_value(body).map_err(|_| WorkerError::MalformedResponse)
    }

    /// `interval` is `"month"` or `"year"`; `plan` is `Some("plus")` for Plus and None for Cloud
    /// (the key is then left out of the request); returns the Stripe Checkout URL.
    pub fn billing_checkout(&self, id_token: &str, device_public_key: &str, interval: &str, plan: Option<&str>) -> Result<String, WorkerError> {
        let request = CheckoutRequest { id_token, device_public_key, interval, plan };
        let body = self.post("v1/billing/checkout", serde_json::to_value(request).map_err(|_| WorkerError::MalformedResponse)?)?;
        body["url"].as_str().map(str::to_string).ok_or(WorkerError::MalformedResponse)
    }

    /// Returns the Stripe customer portal URL.
    pub fn billing_portal(&self, id_token: &str, device_public_key: &str) -> Result<String, WorkerError> {
        let body = self.post("v1/billing/portal", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))?;
        body["url"].as_str().map(str::to_string).ok_or(WorkerError::MalformedResponse)
    }

    /// Whimbrel AI: the credit balance (`/v1/ai/balance`).
    pub fn ai_balance(&self, id_token: &str, device_public_key: &str) -> Result<AiBalance, WorkerError> {
        let body = self.post("v1/ai/balance", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))?;
        serde_json::from_value(body).map_err(|_| WorkerError::MalformedResponse)
    }

    /// Whimbrel AI: Stripe Checkout for a credit `pack` (`"10"` or `"25"` dollars); returns the URL.
    /// The device must be approved.
    pub fn ai_checkout(&self, id_token: &str, device_public_key: &str, pack: &str) -> Result<String, WorkerError> {
        let body = self.post("v1/ai/checkout", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "pack": pack }))?;
        body["url"].as_str().map(str::to_string).ok_or(WorkerError::MalformedResponse)
    }

    /// Whimbrel AI: the models it offers (`/v1/ai/models`), newest first. Every id is one the
    /// server prices. A server that predates the route answers 404.
    pub fn ai_models(&self, id_token: &str, device_public_key: &str) -> Result<Vec<String>, WorkerError> {
        let body = self.post("v1/ai/models", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))?;
        let models = body["models"].as_array().ok_or(WorkerError::MalformedResponse)?;
        Ok(models.iter().filter_map(|m| m["id"].as_str()).filter(|id| !id.is_empty()).map(str::to_string).collect())
    }

    /// Requires the caller's own device to already be `approved` (enforced server-side).
    pub fn list_devices(&self, id_token: &str, device_public_key: &str) -> Result<Vec<DeviceRecord>, WorkerError> {
        let body = self.post("v1/devices", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))?;
        serde_json::from_value(body["devices"].clone()).map_err(|_| WorkerError::MalformedResponse)
    }

    pub fn approve_device(&self, id_token: &str, device_public_key: &str, target_device_id: &str, wrapped_group_key: &str) -> Result<(), WorkerError> {
        self.post(
            &format!("v1/devices/{target_device_id}/approve"),
            serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "wrappedGroupKey": wrapped_group_key }),
        )
        .map(|_| ())
    }

    /// Self-revocation is allowed, no special-casing.
    pub fn revoke_device(&self, id_token: &str, device_public_key: &str, target_device_id: &str) -> Result<(), WorkerError> {
        self.post(&format!("v1/devices/{target_device_id}/revoke"), serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key }))
            .map(|_| ())
    }

    /// `POST /v1/devices/runner`: an approved device registers a cloud runner. Only the
    /// SHA-256 hex of the runner token travels; the token and group key never do.
    /// Returns the new runner device id.
    pub fn register_runner_device(
        &self,
        id_token: &str,
        device_public_key: &str,
        runner_public_key: &str,
        name: &str,
        runner_token_hash: &str,
    ) -> Result<String, WorkerError> {
        let body = self.post(
            "v1/devices/runner",
            serde_json::json!({
                "idToken": id_token,
                "devicePublicKey": device_public_key,
                "runnerPublicKey": runner_public_key,
                "name": name,
                "runnerTokenHash": runner_token_hash,
            }),
        )?;
        body["deviceId"].as_str().map(str::to_string).ok_or(WorkerError::MalformedResponse)
    }

    /// `POST /v1/runner/auth`: the runner proves itself with its token (no Google sign-in)
    /// and gets a short-lived database token and URL: `(turso_token, turso_database_url)`.
    pub fn runner_auth(&self, device_public_key: &str, runner_token: &str) -> Result<(String, String), WorkerError> {
        let body = self.post("v1/runner/auth", serde_json::json!({ "devicePublicKey": device_public_key, "runnerToken": runner_token }))?;
        match (body["tursoToken"].as_str(), body["tursoDatabaseUrl"].as_str()) {
            (Some(token), Some(url)) => Ok((token.to_string(), url.to_string())),
            _ => Err(WorkerError::MalformedResponse),
        }
    }

    /// Always sets the calling device's own name (the route is self-only).
    pub fn set_device_name(&self, id_token: &str, device_public_key: &str, name: &str) -> Result<(), WorkerError> {
        self.post("v1/devices/name", serde_json::json!({ "idToken": id_token, "devicePublicKey": device_public_key, "name": name }))
            .map(|_| ())
    }
}

fn parse_auth_body(body: &serde_json::Value) -> Result<GoogleAuthResult, WorkerError> {
    match body["status"].as_str() {
        Some("pending") => Ok(GoogleAuthResult::Pending),
        Some("approved") => match (body["tursoToken"].as_str(), body["tursoDatabaseUrl"].as_str()) {
            (Some(token), Some(url)) => Ok(GoogleAuthResult::Approved {
                turso_token: token.to_string(),
                turso_database_url: url.to_string(),
                wrapped_group_key: body["wrappedGroupKey"].as_str().map(str::to_string),
            }),
            _ => Err(WorkerError::MalformedResponse),
        },
        _ => Err(WorkerError::MalformedResponse),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;

    /// A fake Worker answering one request with `status` and `body`; records the request.
    fn worker(status: u16, body: &str) -> (String, mpsc::Receiver<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = mpsc::channel();
        let body = body.to_string();
        std::thread::spawn(move || {
            let Ok((mut stream, _)) = listener.accept() else { return };
            let mut raw = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let n = stream.read(&mut chunk).unwrap_or(0);
                if n == 0 {
                    break;
                }
                raw.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&raw);
                if let Some(head_end) = text.find("\r\n\r\n") {
                    let len: usize = text
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: ").or_else(|| l.strip_prefix("content-length: ")))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if raw.len() >= head_end + 4 + len {
                        break;
                    }
                }
            }
            let _ = tx.send(String::from_utf8_lossy(&raw).into_owned());
            let _ = stream.write_all(format!("HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes());
        });
        (url, rx)
    }

    #[test]
    fn authenticate_google_parses_approved_pending_and_errors() {
        let (url, rx) = worker(200, r#"{"status":"approved","tursoToken":"tok","tursoDatabaseUrl":"libsql://x","wrappedGroupKey":"wgk"}"#);
        let result = WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap();
        assert_eq!(result, GoogleAuthResult::Approved { turso_token: "tok".into(), turso_database_url: "libsql://x".into(), wrapped_group_key: Some("wgk".into()) });
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/auth/google "), "{req}");
        assert!(req.contains(r#""idToken":"id""#) && req.contains(r#""devicePublicKey":"pk""#), "{req}");

        let (url, _) = worker(200, r#"{"status":"pending"}"#);
        assert_eq!(WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap(), GoogleAuthResult::Pending);

        let (url, _) = worker(200, r#"{"status":"approved"}"#);
        assert_eq!(WorkerClient::new(&url).authenticate_google("id", "pk", None), Err(WorkerError::MalformedResponse));

        let (url, _) = worker(403, "device revoked");
        let err = WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap_err();
        assert_eq!(err, WorkerError::Http { status: 403, body: "device revoked".into() });
        assert!(is_permanent_failure(&err));
        assert_eq!(user_message(&err), "This device's access was revoked. Sign in again from Settings to request access.");

        let err = WorkerClient::new("http://127.0.0.1:1").authenticate_google("id", "pk", None).unwrap_err();
        assert_eq!(err, WorkerError::Network);
        assert!(!is_permanent_failure(&err));
    }

    #[test]
    fn device_routes_send_the_expected_paths_and_bodies() {
        let (url, rx) = worker(200, r#"{"devices":[{"id":"d1","accountId":"a","publicKey":"pk1","name":null,"platform":null,"status":"approved","enrolledAtUnixMs":5,"revokedAtUnixMs":null}]}"#);
        let devices = WorkerClient::new(&url).list_devices("id", "pk").unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0].id.as_str(), devices[0].status.as_str(), devices[0].enrolled_at_unix_ms), ("d1", "approved", 5));
        assert_eq!(devices[0].last_seen_unix_ms, None, "an older relay sends no lastSeenUnixMs");
        assert!(rx.recv().unwrap().starts_with("POST /v1/devices "));

        let (url, _rx) = worker(200, r#"{"devices":[{"id":"d1","accountId":"a","publicKey":"pk1","status":"approved","enrolledAtUnixMs":5,"lastSeenUnixMs":9},{"id":"d2","accountId":"a","publicKey":"pk2","status":"approved","enrolledAtUnixMs":6,"lastSeenUnixMs":null}]}"#);
        let devices = WorkerClient::new(&url).list_devices("id", "pk").unwrap();
        assert_eq!((devices[0].last_seen_unix_ms, devices[1].last_seen_unix_ms), (Some(9), None));

        let (url, rx) = worker(200, "{}");
        WorkerClient::new(&format!("{url}/")).approve_device("id", "pk", "d1", "wrapped").unwrap();
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/devices/d1/approve "), "{req}");
        assert!(req.contains(r#""wrappedGroupKey":"wrapped""#));

        let (url, rx) = worker(200, "{}");
        WorkerClient::new(&url).revoke_device("id", "pk", "d2").unwrap();
        assert!(rx.recv().unwrap().starts_with("POST /v1/devices/d2/revoke "));

        let (url, rx) = worker(200, "{}");
        WorkerClient::new(&url).set_device_name("id", "pk", "Mac B").unwrap();
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/devices/name ") && req.contains(r#""name":"Mac B""#), "{req}");

        let (url, _) = worker(502, "bad gateway");
        assert_eq!(user_message(&WorkerClient::new(&url).list_devices("id", "pk").unwrap_err()), "Sync is temporarily unavailable (server error 502).");
    }

    #[test]
    fn status_machine_and_redacted_display() {
        let ready = next_status(&SyncStatus::SigningIn, &EnrollmentEvent::AuthApproved { turso_token: "SECRET".into(), turso_database_url: "libsql://secret".into(), group_key_held: true });
        assert!(matches!(ready, SyncStatus::Ready { .. }));
        assert_eq!(ready.to_string(), "ready", "never prints the token or URL");
        assert_eq!(next_status(&SyncStatus::SigningIn, &EnrollmentEvent::AuthApproved { turso_token: "t".into(), turso_database_url: "u".into(), group_key_held: false }), SyncStatus::WaitingForGroupKey);
        assert_eq!(next_status(&SyncStatus::NotSignedIn, &EnrollmentEvent::SignInStarted), SyncStatus::SigningIn);
        assert_eq!(next_status(&SyncStatus::SigningIn, &EnrollmentEvent::AuthPending), SyncStatus::WaitingForApproval);
        assert_eq!(next_status(&SyncStatus::SigningIn, &EnrollmentEvent::SignInCancelled), SyncStatus::NotSignedIn);
        assert_eq!(next_status(&SyncStatus::WaitingForApproval, &EnrollmentEvent::Failed { message: "m".into() }).to_string(), "error(m)");
        let json = serde_json::to_value(&SyncStatus::WaitingForGroupKey).unwrap();
        assert_eq!(json["status"], "waitingForGroupKey");
        let back: SyncStatus = serde_json::from_str(r#"{"status":"ready","turso_token":"t","turso_database_url":"u"}"#).unwrap();
        assert_eq!(back, SyncStatus::Ready { turso_token: "t".into(), turso_database_url: "u".into() });
    }

    #[test]
    fn device_limit_409_maps_to_device_limit_outcome() {
        let body = r#"{"error":"device_limit","kind":"computer","devices":[{"id":"d1","name":"Studio Mac","platform":"mac"}]}"#;
        let (url, _) = worker(409, body);
        let result = WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap();
        assert_eq!(
            result,
            GoogleAuthResult::DeviceLimit { kind: "computer".into(), devices: vec![LimitHolder { id: "d1".into(), name: Some("Studio Mac".into()), platform: Some("mac".into()) }] }
        );
        // Any other 409 stays an error.
        let (url, _) = worker(409, r#"{"error":"reset_in_progress"}"#);
        let err = WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap_err();
        assert!(!is_permanent_failure(&err));
        assert_eq!(user_message(&err), "Your sync account is being changed. Try again in a few minutes.");
        let json = serde_json::to_value(&result).unwrap();
        assert_eq!(json["status"], "deviceLimit");
    }

    #[test]
    fn rate_limited_429_is_not_permanent() {
        let (url, _) = worker(429, r#"{"error":"rate_limited"}"#);
        let err = WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap_err();
        assert!(!is_permanent_failure(&err));
        assert_eq!(user_message(&err), "Too many sign-in attempts. Try again in a few minutes.");
        let deleting = WorkerError::Http { status: 503, body: r#"{"error":"account_deleting"}"#.into() };
        assert!(!is_permanent_failure(&deleting));
        assert_eq!(user_message(&deleting), "Your sync account is being changed. Try again in a few minutes.");
        let limit = WorkerError::Http { status: 409, body: r#"{"error":"device_limit"}"#.into() };
        assert_eq!(user_message(&limit), "Your free sync plan includes one computer and one phone, and they're already in use.");
    }

    #[test]
    fn auth_body_includes_platform() {
        let (url, rx) = worker(200, r#"{"status":"pending"}"#);
        WorkerClient::new(&url).authenticate_google("id", "pk", Some("mac")).unwrap();
        assert!(rx.recv().unwrap().contains(r#""platform":"mac""#));
        // The iPhone sends none: the Worker infers it from the Google audience.
        let (url, rx) = worker(200, r#"{"status":"pending"}"#);
        WorkerClient::new(&url).authenticate_google("id", "pk", None).unwrap();
        assert!(!rx.recv().unwrap().contains("platform"));
    }

    #[test]
    fn limit_statuses_in_the_state_machine() {
        let holders = vec![LimitHolder { id: "d1".into(), name: None, platform: Some("mac".into()) }];
        let next = next_status(&SyncStatus::SigningIn, &EnrollmentEvent::AuthDeviceLimit { kind: "phone".into(), holders: holders.clone() });
        assert_eq!(next, SyncStatus::DeviceLimit { kind: "phone".into(), holders });
        assert_eq!(next_status(&SyncStatus::SigningIn, &EnrollmentEvent::RateLimited), SyncStatus::RateLimited);
        assert_eq!(SyncStatus::RateLimited.to_string(), "rateLimited");
    }

    #[test]
    fn billing_routes() {
        let (url, rx) = worker(200, r#"{"plan":"cloud","until":1790000000000,"interval":"year","billing":true}"#);
        let plan = WorkerClient::new(&url).account_plan("id", "pk").unwrap();
        assert_eq!(plan, AccountPlan { plan: "cloud".into(), until: Some(1790000000000), interval: Some("year".into()), renews: None, plan_tier: None, plus_available: false, billing: true });
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/account/plan "), "{req}");

        // A cancelled plan says it won't renew, and the field survives the trip back to JSON (the Mac reads it there).
        let (url, _rx) = worker(200, r#"{"plan":"cloud","until":1790000000000,"interval":"month","renews":false,"billing":true}"#);
        let plan = WorkerClient::new(&url).account_plan("id", "pk").unwrap();
        assert_eq!(plan.renews, Some(false));
        assert!(serde_json::to_string(&plan).unwrap().contains(r#""renews":false"#));

        let (url, rx) = worker(200, r#"{"url":"https://checkout.example/c"}"#);
        assert_eq!(WorkerClient::new(&url).billing_checkout("id", "pk", "month", None).unwrap(), "https://checkout.example/c");
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/billing/checkout ") && req.contains(r#""interval":"month""#), "{req}");

        let (url, rx) = worker(200, r#"{"url":"https://portal.example/p"}"#);
        assert_eq!(WorkerClient::new(&url).billing_portal("id", "pk").unwrap(), "https://portal.example/p");
        assert!(rx.recv().unwrap().starts_with("POST /v1/billing/portal "));

        let (url, _) = worker(409, r#"{"error":"no_subscription"}"#);
        assert!(matches!(WorkerClient::new(&url).billing_portal("id", "pk"), Err(WorkerError::Http { status: 409, .. })));

        let (url, _) = worker(200, "{}");
        assert_eq!(WorkerClient::new(&url).billing_checkout("id", "pk", "year", None), Err(WorkerError::MalformedResponse));
    }

    #[test]
    fn plus_fields_decode_and_old_responses_default() {
        let (url, _rx) = worker(200, r#"{"balance_micros":2000000,"last_purchase_micros":null,"allowance_micros":3500000,"allowance_expires_ms":1790000000000,"plan_tier":"plus"}"#);
        let b = WorkerClient::new(&url).ai_balance("id", "pk").unwrap();
        assert_eq!((b.allowance_micros, b.allowance_expires_ms, b.plan_tier.as_deref()), (3_500_000, Some(1_790_000_000_000), Some("plus")));
        assert_eq!(b.spendable_micros(), 5_500_000);
        assert!(!b.is_low());

        // An old Worker omits all three.
        let (url, _rx) = worker(200, r#"{"balance_micros":7420000,"last_purchase_micros":10000000}"#);
        let old = WorkerClient::new(&url).ai_balance("id", "pk").unwrap();
        assert_eq!((old.allowance_micros, old.allowance_expires_ms, old.plan_tier.clone()), (0, None, None));
        assert_eq!(old.spendable_micros(), 7_420_000);

        let (url, _rx) = worker(200, r#"{"plan":"cloud","until":1790000000000,"interval":"month","plan_tier":"plus","billing":true}"#);
        assert_eq!(WorkerClient::new(&url).account_plan("id", "pk").unwrap().plan_tier.as_deref(), Some("plus"));
        let (url, _rx) = worker(200, r#"{"plan":"free","until":null,"interval":null,"billing":true}"#);
        let free = WorkerClient::new(&url).account_plan("id", "pk").unwrap();
        assert_eq!((free.plan_tier, free.plus_available), (None, false));
        for (json, want) in [
            (r#"{"plan":"free","until":null,"interval":null,"plus_available":true,"billing":true}"#, true),
            (r#"{"plan":"free","until":null,"interval":null,"plus_available":false,"billing":true}"#, false),
        ] {
            let (url, _rx) = worker(200, json);
            let plan = WorkerClient::new(&url).account_plan("id", "pk").unwrap();
            assert_eq!(plan.plus_available, want);
            // The Mac reads the field from the core's re-serialised JSON.
            assert!(serde_json::to_string(&plan).unwrap().contains(&format!(r#""plus_available":{want}"#)));
        }
    }

    #[test]
    fn checkout_body_omits_plan_for_cloud_and_sends_plus() {
        let (url, rx) = worker(200, r#"{"url":"https://checkout.example/c"}"#);
        WorkerClient::new(&url).billing_checkout("id", "pk", "month", None).unwrap();
        let req = rx.recv().unwrap();
        assert!(req.contains(r#""interval":"month""#) && !req.contains(r#""plan""#), "{req}");

        let (url, rx) = worker(200, r#"{"url":"https://checkout.example/c"}"#);
        WorkerClient::new(&url).billing_checkout("id", "pk", "year", Some("plus")).unwrap();
        let req = rx.recv().unwrap();
        assert!(req.contains(r#""plan":"plus""#) && req.contains(r#""interval":"year""#), "{req}");
    }

    #[test]
    fn whimbrel_ai_balance_and_checkout_routes() {
        let (url, rx) = worker(200, r#"{"balance_micros":7420000,"last_purchase_micros":10000000}"#);
        let balance = WorkerClient::new(&url).ai_balance("id", "pk").unwrap();
        assert_eq!(balance, AiBalance { balance_micros: 7_420_000, last_purchase_micros: Some(10_000_000), allowance_micros: 0, allowance_expires_ms: None, plan_tier: None });
        assert!(!balance.is_low());
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/ai/balance ") && req.contains(r#""devicePublicKey":"pk""#), "{req}");

        // No purchase yet: never low.
        let (url, _) = worker(200, r#"{"balance_micros":0,"last_purchase_micros":null}"#);
        let empty = WorkerClient::new(&url).ai_balance("id", "pk").unwrap();
        assert_eq!(empty.last_purchase_micros, None);
        assert!(!empty.is_low());
        assert!(AiBalance { balance_micros: 999_999, last_purchase_micros: Some(10_000_000), ..Default::default() }.is_low());
        assert!(!AiBalance { balance_micros: 1_000_000, last_purchase_micros: Some(10_000_000), ..Default::default() }.is_low());

        let (url, rx) = worker(200, r#"{"url":"https://checkout.example/ai"}"#);
        assert_eq!(WorkerClient::new(&url).ai_checkout("id", "pk", "25").unwrap(), "https://checkout.example/ai");
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/ai/checkout ") && req.contains(r#""pack":"25""#), "{req}");

        let (url, _) = worker(503, r#"{"error":"billing_unavailable"}"#);
        assert!(matches!(WorkerClient::new(&url).ai_checkout("id", "pk", "10"), Err(WorkerError::Http { status: 503, .. })));
        let (url, _) = worker(200, "{}");
        assert_eq!(WorkerClient::new(&url).ai_balance("id", "pk"), Err(WorkerError::MalformedResponse));

        let (url, rx) = worker(200, r#"{"models":[{"id":"claude-opus-5-5","display_name":"Claude Opus 5.5"},{"id":"claude-sonnet-5-5"},{"id":""}]}"#);
        assert_eq!(WorkerClient::new(&url).ai_models("id", "pk").unwrap(), vec!["claude-opus-5-5", "claude-sonnet-5-5"]);
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/ai/models ") && req.contains(r#""devicePublicKey":"pk""#), "{req}");
        let (url, _) = worker(404, r#"{"error":"not_found"}"#);
        assert!(matches!(WorkerClient::new(&url).ai_models("id", "pk"), Err(WorkerError::Http { status: 404, .. })));
        let (url, _) = worker(200, "{}");
        assert_eq!(WorkerClient::new(&url).ai_models("id", "pk"), Err(WorkerError::MalformedResponse));
    }

    #[test]
    fn swap_waitlist_reset_and_delete_routes() {
        let (url, rx) = worker(200, r#"{"status":"pending"}"#);
        WorkerClient::new(&url).swap_device("id", "pk", Some("mac"), "d1").unwrap();
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/devices/swap "), "{req}");
        assert!(req.contains(r#""replaceDeviceId":"d1""#) && req.contains(r#""platform":"mac""#), "{req}");

        let (url, rx) = worker(200, r#"{"status":"ok"}"#);
        WorkerClient::new(&url).join_waitlist("id", "pk", &["backups".to_string()], Some("mac")).unwrap();
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/waitlist ") && req.contains(r#""wants":["backups"]"#), "{req}");

        let (url, rx) = worker(200, r#"{"status":"approved","tursoToken":"tok","tursoDatabaseUrl":"libsql://new","wrappedGroupKey":null}"#);
        let result = WorkerClient::new(&url).reset_account("id", "pk").unwrap();
        assert_eq!(result, GoogleAuthResult::Approved { turso_token: "tok".into(), turso_database_url: "libsql://new".into(), wrapped_group_key: None });
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/account/reset ") && req.contains(r#""confirm":true"#), "{req}");

        let (url, rx) = worker(200, r#"{"status":"deleted"}"#);
        WorkerClient::new(&url).delete_account("id", "pk").unwrap();
        let req = rx.recv().unwrap();
        assert!(req.starts_with("POST /v1/account/delete ") && req.contains(r#""confirm":true"#), "{req}");

        let (url, _) = worker(403, r#"{"error":"other_device_active","devices":[{"id":"d1","name":"Studio Mac","platform":"mac"}]}"#);
        let err = WorkerClient::new(&url).reset_account("id", "pk").unwrap_err();
        assert_eq!(user_message(&err), "Approve this computer on Studio Mac; it was active in the last week.");
        let unnamed = WorkerError::Http { status: 403, body: r#"{"error":"other_device_active","devices":[{"id":"d1","name":null,"platform":"ios"}]}"#.into() };
        assert_eq!(user_message(&unnamed), "Approve this computer on your other device; it was active in the last week.");
        let (url, _) = worker(404, r#"{"error":"device not found"}"#);
        assert_eq!(user_message(&WorkerClient::new(&url).swap_device("id", "pk", None, "gone").unwrap_err()), "That device is no longer on this account.");
        let other_404 = WorkerError::Http { status: 404, body: "Not Found".into() };
        assert_eq!(user_message(&other_404), "Sync is temporarily unavailable (server error 404).");
    }

    #[test]
    fn only_a_by_hand_sign_in_asks_to_start_fresh() {
        let ok = r#"{"status":"pending"}"#;
        let (url, rx) = worker(200, ok);
        WorkerClient::new(&url).authenticate_google("id", "pk", Some("mac")).unwrap();
        assert!(!rx.recv().unwrap().contains("startFresh"));
        let (url, rx) = worker(200, ok);
        WorkerClient::new(&url).authenticate_google_start_fresh("id", "pk", Some("mac")).unwrap();
        assert!(rx.recv().unwrap().contains(r#""startFresh":true"#));
    }

    #[test]
    fn only_the_ask_again_button_asks_to_join_again() {
        let (url, rx) = worker(200, r#"{"status":"pending"}"#);
        WorkerClient::new(&url).authenticate_google_start_fresh("id", "pk", Some("mac")).unwrap();
        assert!(!rx.recv().unwrap().contains("requestAgain"));
        let (url, rx) = worker(200, r#"{"status":"pending"}"#);
        WorkerClient::new(&url).authenticate_google_request_again("id", "pk", Some("mac")).unwrap();
        let sent = rx.recv().unwrap();
        assert!(sent.contains(r#""requestAgain":true"#) && sent.contains(r#""startFresh":true"#));
    }

    #[test]
    fn a_deleted_account_has_its_own_message() {
        let err = WorkerError::Http { status: 403, body: r#"{"error":"account_deleted"}"#.into() };
        assert!(is_account_deleted(&err) && is_permanent_failure(&err));
        assert_eq!(err.user_code().0, "account_deleted");
        assert_eq!(user_message(&err), "Your sync account was deleted from another device.");
        assert!(!is_account_deleted(&WorkerError::Http { status: 503, body: "account_deleting".into() }));
    }

    #[test]
    fn group_key_decision_table() {
        assert_eq!(group_key_decision(true, false, true), GroupKeyDecision::Unwrap);
        assert_eq!(group_key_decision(false, true, true), GroupKeyDecision::Keep);
        assert_eq!(group_key_decision(false, false, true), GroupKeyDecision::WaitForHandoff, "an Nth device whose TTL expired must not mint a divergent key");
        assert_eq!(group_key_decision(false, false, false), GroupKeyDecision::Generate, "the account's first device");
    }

    #[test]
    fn user_messages_for_worker_failures() {
        assert_eq!(user_message(&WorkerError::Http { status: 403, body: "device not approved".into() }), "This device isn't approved on this account yet.");
        assert_eq!(user_message(&WorkerError::Http { status: 403, body: "email not allowed".into() }), "This Google account isn't allowed to sign in to Whimbrel.");
        assert_eq!(user_message(&WorkerError::Http { status: 401, body: String::new() }), "Your Google sign-in expired. Try signing in again.");
        assert_eq!(user_message(&WorkerError::Network), "Couldn't reach the sync server. Check your connection and try again.");
        assert_eq!(user_message(&WorkerError::MalformedResponse), "The sync server returned an unexpected response. Try again.");
    }

    #[test]
    fn user_message_in_spanish_differs_and_english_is_unchanged() {
        let limit = WorkerError::Http { status: 409, body: r#"{"error":"device_limit"}"#.into() };
        assert_eq!(user_message_in(&limit, ""), user_message(&limit));
        assert_eq!(user_message(&limit), "Your free sync plan includes one computer and one phone, and they're already in use.");
        assert_ne!(user_message_in(&limit, "es-US"), user_message(&limit));
        // The device list is still joined with " or " in every language.
        let other = WorkerError::Http { status: 403, body: r#"{"error":"other_device_active","devices":[{"name":"Studio Mac"},{"name":"iPhone"}]}"#.into() };
        let spanish = user_message_in(&other, "es");
        assert_ne!(spanish, user_message(&other));
        assert!(spanish.contains("Studio Mac or iPhone"), "{spanish}");
    }

    #[test]
    fn enrollment_error_carries_code_and_params() {
        let http = |status: u16, body: &str| WorkerError::Http { status, body: body.into() };
        let limit = http(409, r#"{"error":"device_limit"}"#);
        assert_eq!(limit.user_code(), ("device_limit", serde_json::json!({})));
        assert_eq!(user_message(&limit), "Your free sync plan includes one computer and one phone, and they're already in use.");

        // Every arm: code, params, and today's English, byte for byte.
        let cases: Vec<(WorkerError, &str, serde_json::Value, &str)> = vec![
            (http(403, "device revoked"), "device_revoked", serde_json::json!({}), "This device's access was revoked. Sign in again from Settings to request access."),
            (http(403, "device not approved"), "device_not_approved", serde_json::json!({}), "This device isn't approved on this account yet."),
            (
                http(403, r#"{"error":"other_device_active","devices":[{"name":"Studio Mac"},{"name":"iPhone"}]}"#),
                "approve_on_other_device",
                serde_json::json!({"devices": ["Studio Mac", "iPhone"]}),
                "Approve this computer on Studio Mac or iPhone; it was active in the last week.",
            ),
            (
                http(403, r#"{"error":"other_device_active","devices":[{"name":null}]}"#),
                "approve_on_other_device_unnamed",
                serde_json::json!({}),
                "Approve this computer on your other device; it was active in the last week.",
            ),
            (http(403, r#"{"error":"reset_requires_computer"}"#), "reset_requires_computer", serde_json::json!({}), "Starting fresh has to be done from a computer."),
            (http(403, "email not allowed"), "account_not_allowed", serde_json::json!({}), "This Google account isn't allowed to sign in to Whimbrel."),
            (http(401, ""), "signin_expired", serde_json::json!({}), "Your Google sign-in expired. Try signing in again."),
            (http(429, ""), "rate_limited", serde_json::json!({}), "Too many sign-in attempts. Try again in a few minutes."),
            (http(409, r#"{"error":"reset_in_progress"}"#), "account_changing", serde_json::json!({}), "Your sync account is being changed. Try again in a few minutes."),
            (http(503, r#"{"error":"account_deleting"}"#), "account_changing", serde_json::json!({}), "Your sync account is being changed. Try again in a few minutes."),
            (http(400, r#"{"error":"swap_kind_mismatch"}"#), "swap_kind_mismatch", serde_json::json!({}), "That device can't take the place of this one."),
            (http(400, r#"{"error":"wants_required"}"#), "wants_required", serde_json::json!({}), "Pick at least one option to join the waitlist."),
            (http(400, r#"{"error":"reset_confirm_required"}"#), "reset_confirm_required", serde_json::json!({}), "Confirm that you want to start fresh to continue."),
            (http(404, r#"{"error":"device not found"}"#), "device_not_found", serde_json::json!({}), "That device is no longer on this account."),
            (http(502, ""), "server_error", serde_json::json!({"status": 502}), "Sync is temporarily unavailable (server error 502)."),
            (WorkerError::Network, "network", serde_json::json!({}), "Couldn't reach the sync server. Check your connection and try again."),
            (WorkerError::MalformedResponse, "malformed_response", serde_json::json!({}), "The sync server returned an unexpected response. Try again."),
        ];
        for (error, code, params, message) in cases {
            assert_eq!(error.user_code(), (code, params), "{error:?}");
            assert_eq!(user_message(&error), message, "{error:?}");
        }
    }
}
