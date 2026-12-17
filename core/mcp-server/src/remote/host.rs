//! The remote front door: the router each decrypted stream from the tunnel is handed to. It
//! serves the same MCP service, store, filter store and tools as the local server, plus the
//! sign-in endpoints ([`super::oauth_router`]), behind its own checks. The local front door
//! (`origin.rs`, `auth.rs`) is not changed.
//!
//! In order, before anything else runs:
//! 1. **Host.** More than one `Host` header gets 400. The `Host` header (and on HTTP/2 the `:authority`) must be this computer's own
//!    label name, ignoring case, with an optional `:443`. Anything else gets 421 and a JSON-RPC
//!    error envelope; the store is never touched.
//! 2. **Origin.** Cloud MCP clients call from their servers and send no `Origin` (Task 0 saw none
//!    from claude.ai or Claude in Outlook), so there is no allowed origin: any `Origin` gets 403.
//!    `/token` and `/register` answer in RFC 6749 JSON, every other path with a JSON-RPC envelope.
//!    Only the `/authorize` pages, which the user's browser opens, take no `Origin` check.
//! 3. **Body size.** A declared body over [`crate::origin::MAX_REQUEST_BODY_BYTES`] gets 413, as
//!    locally.
//!
//! Then `/mcp` needs `Authorization: Bearer <access token>` from `/token`. The token resolves
//! through `find_access_token` into the same [`AuthContext`] a local token gives, so the tool
//! scope checks, the client exclusions and the limits in `limits.rs` apply unchanged. A local
//! `kmcp_` token is refused here; a remote access token cannot match the local path either (the
//! remote client's row holds a random hash no `kmcp_` secret matches). A 401 carries
//! `WWW-Authenticate: Bearer resource_metadata=...`, which sends a client such as claude.ai to
//! sign in.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};

use axum::body::Body;
use http::{header, HeaderValue, Request, Response, StatusCode};
use memory::mcp_oauth::hash_oauth_secret;
use memory::Store;
use rmcp::transport::streamable_http_server::StreamableHttpServerConfig;
use tower::{Layer, Service};

use super::calls::RemoteCallLog;
use super::pairing::Pairing;
use crate::auth::AuthContext;
use crate::origin::{declares_too_large, refusal, too_large_refusal};

const WEB_PAGE_MESSAGE: &str = "requests from a web page are not accepted";

/// The router for one computer's public address. `host` is the bare label name, such as
/// `abcdefghij23.mcp.whimbrelapp.com`; the issuer is `https://<host>`. Each successful tool call
/// is recorded in `call_log`. Nothing here binds a socket.
pub fn build_remote_router(
    store: Arc<Mutex<Store>>,
    filter_store: Arc<Mutex<Store>>,
    llm_client: Arc<dyn llm::LlmClient + Send + Sync>,
    pairing: Arc<Pairing>,
    host: String,
    call_log: RemoteCallLog,
) -> axum::Router {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let issuer = format!("https://{host}");
    let config = StreamableHttpServerConfig::default().with_allowed_hosts([host.clone()]);
    let service = crate::mcp_service(Arc::clone(&store), filter_store, llm_client, config, Some(call_log));
    let mcp = axum::Router::new()
        .nest_service("/mcp", service)
        // As locally: who is asking decides the body cap and the in-flight limit.
        .layer(crate::limits::LimitLayer::default())
        .layer(RemoteAuthLayer {
            store: Arc::clone(&store),
            pairing: Arc::clone(&pairing),
            resource_metadata: format!("{issuer}/.well-known/oauth-protected-resource"),
        });
    axum::Router::new()
        .merge(mcp)
        .merge(super::oauth_router(store, pairing, issuer))
        .fallback(not_found)
        .layer(FrontDoorLayer { host: Arc::from(host) })
}

async fn not_found() -> Response<Body> {
    refusal(StatusCode::NOT_FOUND, rmcp::ErrorData::invalid_request("not found", None))
}

// ---- the front door: Host, Origin, declared body size ----

/// Whether `value` names `host`: equal ignoring ASCII case, with an optional `:443`.
fn names_host(value: &str, host: &str) -> bool {
    let value = value.strip_suffix(":443").unwrap_or(value);
    value.eq_ignore_ascii_case(host)
}

/// Whether the request is for `host`. The `Host` header and the URI's authority (HTTP/2's
/// `:authority`) must each name it when present, and at least one must be.
fn for_this_host(req: &Request<Body>, host: &str) -> bool {
    let header = match req.headers().get(header::HOST) {
        Some(v) => match v.to_str() {
            Ok(v) => Some(v),
            Err(_) => return false,
        },
        None => None,
    };
    let authority = req.uri().authority().map(|a| a.as_str());
    if header.is_none() && authority.is_none() {
        return false;
    }
    header.is_none_or(|h| names_host(h, host)) && authority.is_none_or(|a| names_host(a, host))
}

fn two_hosts() -> Response<Body> {
    refusal(StatusCode::BAD_REQUEST, rmcp::ErrorData::invalid_request("more than one Host header", None))
}

fn misdirected() -> Response<Body> {
    refusal(
        StatusCode::MISDIRECTED_REQUEST,
        rmcp::ErrorData::invalid_request("this address is not served here", None),
    )
}

/// The `/authorize` pages, opened by the user's browser: the only paths that take an `Origin`.
fn is_browser_path(path: &str) -> bool {
    path == "/authorize" || path.starts_with("/authorize/")
}

/// An `Origin` refusal on `/token` or `/register`: RFC 6749 section 5.2 JSON.
fn oauth_web_page_refusal() -> Response<Body> {
    let body = serde_json::json!({ "error": "invalid_request", "error_description": WEB_PAGE_MESSAGE });
    let mut response = Response::new(Body::from(body.to_string()));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/json"));
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

/// An `Origin` refusal on `/mcp` and the discovery documents.
fn web_page_refusal() -> Response<Body> {
    refusal(
        StatusCode::FORBIDDEN,
        rmcp::ErrorData::invalid_request(
            WEB_PAGE_MESSAGE,
            Some(serde_json::json!({ "hint": "Cloud apps connect to this address from their own servers, not from a browser." })),
        ),
    )
}

#[derive(Clone)]
struct FrontDoorLayer {
    host: Arc<str>,
}

impl<S> Layer<S> for FrontDoorLayer {
    type Service = FrontDoor<S>;

    fn layer(&self, inner: S) -> Self::Service {
        FrontDoor { inner, host: Arc::clone(&self.host) }
    }
}

#[derive(Clone)]
struct FrontDoor<S> {
    inner: S,
    host: Arc<str>,
}

impl<S> Service<Request<Body>> for FrontDoor<S>
where
    S: Service<Request<Body>, Response = Response<Body>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = Response<Body>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: Request<Body>) -> Self::Future {
        // Two Host headers could each be read differently by different layers: refuse them.
        if req.headers().get_all(header::HOST).iter().nth(1).is_some() {
            return Box::pin(async { Ok(two_hosts()) });
        }
        if !for_this_host(&req, &self.host) {
            return Box::pin(async { Ok(misdirected()) });
        }
        let path = req.uri().path();
        if req.headers().contains_key(header::ORIGIN) && !is_browser_path(path) {
            let refusal = if path == "/token" || path == "/register" { oauth_web_page_refusal() } else { web_page_refusal() };
            return Box::pin(async { Ok(refusal) });
        }
        if declares_too_large(&req) {
            return Box::pin(async { Ok(too_large_refusal()) });
        }
        // As in `auth.rs`: keep the service `poll_ready` readied for this call.
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        Box::pin(async move { inner.call(req).await })
    }
}

// ---- the access token on /mcp ----

/// The tool scopes a remote client's stored scopes grant. `read` is every read tool's scope
/// (`memory`, `meetings`, `transcripts`), as a local client with every box ticked but Gmail and
/// Google Calendar; `google_data` is never granted remotely. In phase 1 nothing else grants
/// anything, `write` included: a stored `write` scope gives no write tool and no write limits.
fn tool_scopes(stored: &[String]) -> Vec<String> {
    let mut scopes = Vec::new();
    for s in stored {
        let granted: &[&str] = match s.as_str() {
            "read" => &["memory", "meetings", "transcripts"],
            _ => &[],
        };
        for g in granted {
            if !scopes.iter().any(|have| have == g) {
                scopes.push((*g).to_string());
            }
        }
    }
    scopes
}

enum Rejection {
    NoValidToken,
    StoreUnavailable,
}

/// Resolves `Authorization: Bearer <access token>` into the client's [`AuthContext`].
fn authenticate_remote(store: &Mutex<Store>, headers: &http::HeaderMap, now_ms: i64) -> Result<AuthContext, Rejection> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .filter(|t| !t.is_empty() && !t.starts_with("kmcp_"))
        .ok_or(Rejection::NoValidToken)?;
    let store = store.lock().map_err(|_| Rejection::StoreUnavailable)?;
    let client_id = match store.find_access_token(&hash_oauth_secret(token), now_ms) {
        Ok(Some(id)) => id,
        Ok(None) => return Err(Rejection::NoValidToken),
        Err(_) => return Err(Rejection::StoreUnavailable),
    };
    let row = match store.get_mcp_client_token(client_id) {
        Ok(Some(row)) if row.revoked_at_unix_ms.is_none() => row,
        Ok(_) => return Err(Rejection::NoValidToken),
        Err(_) => return Err(Rejection::StoreUnavailable),
    };
    Ok(AuthContext { client_id: row.id, client_name: row.name, scopes: tool_scopes(&row.scopes) })
}

fn unauthorized(resource_metadata: &str) -> Response<Body> {
    let mut response = refusal(
        StatusCode::UNAUTHORIZED,
        rmcp::ErrorData::invalid_request(
            "a valid access token is required",
            Some(serde_json::json!({ "hint": "Connect again from the app you are using to sign in." })),
        ),
    );
    if let Ok(v) = HeaderValue::from_str(&format!("Bearer resource_metadata=\"{resource_metadata}\"")) {
        response.headers_mut().insert(header::WWW_AUTHENTICATE, v);
    }
    response
}

fn store_unavailable() -> Response<Body> {
    refusal(StatusCode::INTERNAL_SERVER_ERROR, rmcp::ErrorData::internal_error("token store unavailable", None))
}

#[derive(Clone)]
struct RemoteAuthLayer {
    store: Arc<Mutex<Store>>,
    pairing: Arc<Pairing>,
    resource_metadata: String,
}

impl<S> Layer<S> for RemoteAuthLayer {
    type Service = RemoteAuth<S>;

    fn layer(&self, inner: S) -> Self::Service {
        RemoteAuth { inner, state: self.clone() }
    }
}

#[derive(Clone)]
struct RemoteAuth<S> {
    inner: S,
    state: RemoteAuthLayer,
}

impl<S> Service<Request<Body>> for RemoteAuth<S>
where
    S: Service<Request<Body>, Response = Response<Body>> + Clone + Send + 'static,
    S::Future: Send + 'static,
    S::Error: Send + 'static,
{
    type Response = Response<Body>;
    type Error = S::Error;
    type Future = Pin<Box<dyn Future<Output = Result<Self::Response, Self::Error>> + Send>>;

    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, mut req: Request<Body>) -> Self::Future {
        let clone = self.inner.clone();
        let mut inner = std::mem::replace(&mut self.inner, clone);
        let state = self.state.clone();
        Box::pin(async move {
            let now = state.pairing.clock().unix_ms();
            match authenticate_remote(&state.store, req.headers(), now) {
                Ok(auth) => {
                    req.extensions_mut().insert(auth);
                    inner.call(req).await
                }
                Err(Rejection::NoValidToken) => Ok(unauthorized(&state.resource_metadata)),
                Err(Rejection::StoreUnavailable) => Ok(store_unavailable()),
            }
        })
    }
}

#[cfg(test)]
#[path = "host_tests.rs"]
mod tests;
