//! Sign-in for cloud apps such as claude.ai, which reach this computer through the blind relay.
//! TLS and OAuth 2.1 both end here, on the user's computer.
//!
//! A new client can register and ask to sign in only while the user has opened a pairing window
//! in the app ([`Pairing`]), and the sign-in completes only after the user clicks Allow in the app
//! ([`Pairing::decide`]). Clients the user already approved refresh their tokens at any time.
//!
//! Nothing here listens on a socket: [`build_remote_router`] mounts [`oauth_router`] and the MCP
//! service behind the remote front door, and the caller hands it each stream from the tunnel.

mod calls;
mod host;
mod oauth;
mod pairing;
mod tokens;

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub use calls::{RemoteCall, RemoteCallLog, RECENT_CALLS};
pub use host::build_remote_router;
pub use oauth::oauth_router;
pub use pairing::{Answer, Pairing, PairingError, PendingAuth};
#[cfg(test)]
pub(crate) use pairing::NewRequest;

/// Redirect hosts the app can name without a warning. claude.ai and Claude in Outlook both use
/// `https://claude.ai/api/mcp/auth_callback` (Outlook reuses the Claude account's connector).
pub const KNOWN_REDIRECT_HOSTS: &[&str] = &["claude.ai"];

/// How long a pairing window stays open.
pub const PAIRING_WINDOW: Duration = Duration::from_secs(10 * 60);
/// The most sign-in requests one pairing window accepts.
pub const MAX_PENDING_PER_WINDOW: usize = 3;
/// The most client registrations one pairing window accepts.
pub const MAX_REGISTRATIONS_PER_WINDOW: usize = 10;
/// How long a sign-in request waits for Allow or Deny in the app.
pub const AUTH_REQUEST_LIFETIME: Duration = Duration::from_secs(5 * 60);
/// How long an authorization code can be exchanged at `/token`.
pub const AUTH_CODE_LIFETIME: Duration = Duration::from_secs(60);
/// Access token lifetime (seconds, as `/token` reports it).
pub const ACCESS_TOKEN_SECONDS: i64 = 3600;
/// Refresh token lifetime.
pub const REFRESH_TOKEN_LIFETIME: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The only scope phase 1 grants.
pub const GRANTED_SCOPE: &str = "read";
/// Wrong codes the Allow prompt takes for one sign-in request; the last one denies it.
pub const MAX_CODE_ATTEMPTS: u32 = 3;

/// The time source for pairing and token expiry, so tests can move time on.
pub trait Clock: Send + Sync {
    fn now(&self) -> Instant;
    fn unix_ms(&self) -> i64;
}

/// The real clock.
pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> Instant {
        Instant::now()
    }

    fn unix_ms(&self) -> i64 {
        SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
    }
}
