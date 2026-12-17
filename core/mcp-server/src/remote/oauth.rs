//! The OAuth 2.1 endpoints a cloud MCP client uses to sign in (MCP authorization spec):
//! discovery, dynamic client registration, `/authorize` (a page that waits for Allow in the app)
//! and `/token`.
//!
//! Browsers: `/register`, `/token` and the discovery documents are server-to-server calls, so any
//! `Origin` header there gets 403, as at the local front door ([`crate::origin::OriginLayer`]).
//! `/authorize`, its status poll and its script are opened by the user's browser and take no
//! `Origin` check; no route requires an `Origin`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::body::{Body, Bytes};
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::Router;
use http::{header, HeaderValue, StatusCode};
use memory::mcp_oauth::{hash_oauth_secret, RefreshUse, RemoteClient};
use super::pairing::with_query;
use memory::Store;
use serde_json::{json, Value};

use super::pairing::{lock_store, Begun, CompleteRefusal, NewRequest, Pairing, Status, WindowRefusal};
use super::tokens::{is_pkce_shaped, issue, random_secret, s256_challenge};
use super::{ACCESS_TOKEN_SECONDS, GRANTED_SCOPE, KNOWN_REDIRECT_HOSTS};
use crate::origin::OriginLayer;

const MAX_REDIRECT_URIS: usize = 5;
const MAX_URI_LEN: usize = 2048;
const MAX_CLIENT_NAME_CHARS: usize = 100;

/// Unicode general category Cf (format characters, Unicode 16): the bidi embeddings, overrides and
/// isolates (U+202A to U+202E, U+2066 to U+2069) that can make a client name read as another, the
/// zero-width space, joiners and word joiner, the byte order mark, the soft hyphen and the tag
/// characters. None of them belongs in a name shown on the consent page.
fn is_format_char(c: char) -> bool {
    matches!(
        c as u32,
        0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}
const SCOPES_THE_PROMPT_CAN_SHOW: &[&str] = &["read", "write"];

const PAGE_CSP: &str = "default-src 'none'; script-src 'self'; connect-src 'self'; style-src 'unsafe-inline'";

const POLL_JS: &str = r#"(function () {
  var box = document.getElementById("sign-in");
  var note = document.getElementById("note");
  var id = box && box.getAttribute("data-id");
  if (!id) { return; }
  function poll() {
    fetch("/authorize/status?id=" + encodeURIComponent(id), { cache: "no-store", credentials: "omit" })
      .then(function (r) { return r.json(); })
      .then(function (s) {
        if ((s.state === "allowed" || s.state === "denied") && s.next) {
          window.location.replace(s.next);
          return;
        }
        if (s.state === "expired") {
          note.textContent = "This request has expired. Go back to the app you came from and try again.";
          return;
        }
        setTimeout(poll, 2000);
      })
      .catch(function () { setTimeout(poll, 4000); });
  }
  poll();
})();
"#;

#[derive(Clone)]
struct AppState {
    store: Arc<Mutex<Store>>,
    pairing: Arc<Pairing>,
    issuer: String,
    resource: String,
}

/// The sign-in endpoints. `issuer` is this computer's public address,
/// `https://<label>.mcp.whimbrelapp.com`; the MCP endpoint is `<issuer>/mcp`.
pub fn oauth_router(store: Arc<Mutex<Store>>, pairing: Arc<Pairing>, issuer: String) -> Router {
    let issuer = issuer.trim_end_matches('/').to_string();
    let resource = format!("{issuer}/mcp");
    let state = AppState { store, pairing, issuer, resource };
    let server_to_server = Router::new()
        .route("/.well-known/oauth-protected-resource", get(protected_resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(protected_resource))
        .route("/.well-known/oauth-authorization-server", get(authorization_server))
        .route("/register", post(register))
        .route("/token", post(token))
        .layer(OriginLayer);
    let browser = Router::new()
        .route("/authorize", get(authorize))
        .route("/authorize/status", get(authorize_status))
        .route("/authorize/complete", get(authorize_complete))
        .route("/authorize/poll.js", get(poll_js));
    server_to_server.merge(browser).with_state(state)
}

// ---- responses ----

fn json_response(status: StatusCode, body: Value) -> Response {
    let mut r = (status, axum::Json(body)).into_response();
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

/// An RFC 6749 section 5.2 (or RFC 7591 section 3.2.2) error.
fn oauth_error(status: StatusCode, error: &str, description: &str) -> Response {
    json_response(status, json!({ "error": error, "error_description": description }))
}

/// "123456" as "123 456", as the browser page shows it; anything else as it came.
fn grouped_code(code: &str) -> String {
    if code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit()) {
        format!("{} {}", &code[..3], &code[3..])
    } else {
        code.to_string()
    }
}

fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// A small, self-contained page. `body` is trusted HTML built here; dynamic text is escaped by
/// the caller.
fn page(status: StatusCode, title: &str, body: &str, with_script: bool) -> Response {
    let script = if with_script { r#"<script src="/authorize/poll.js"></script>"# } else { "" };
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\
         <title>{title}</title>\
         <style>body{{font-family:-apple-system,system-ui,sans-serif;max-width:32rem;margin:4rem auto;\
         padding:0 1rem;line-height:1.5;color:#222}}.code{{font-size:2rem;letter-spacing:.3rem;\
         font-weight:600}}</style></head><body>{body}{script}</body></html>",
        title = escape_html(title),
    );
    let mut r = (status, html).into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(PAGE_CSP));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    r
}

fn error_page(status: StatusCode, message: &str) -> Response {
    page(
        status,
        "Whimbrel sign-in",
        &format!("<h1>This sign-in can't continue</h1><p>{}</p>", escape_html(message)),
        false,
    )
}

/// The one page for every client `/authorize` won't serve: an unknown or revoked id, a return
/// address the client didn't register, or an approved public client. Byte for byte the same in
/// every case, so the page never tells which ids exist or which clients are approved.
const CLIENT_REFUSED: &str = "Whimbrel can't sign in this app. In Whimbrel Settings, revoke the app if it's in the \
     list, choose Add a cloud app, then connect the app again.";

/// A parameter error from a client not yet approved, shown on the page and never redirected.
const BAD_REQUEST_FROM_APP: &str =
    "The app's sign-in request is missing something Whimbrel needs. Go back to the app you came from and try again.";

fn client_refused() -> Response {
    error_page(StatusCode::BAD_REQUEST, CLIENT_REFUSED)
}

fn redirect(to: &str) -> Response {
    let mut r = Response::new(Body::empty());
    *r.status_mut() = StatusCode::FOUND;
    if let Ok(v) = HeaderValue::from_str(to) {
        r.headers_mut().insert(header::LOCATION, v);
    }
    r.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

// ---- parsing helpers ----

/// Form or query pairs; a parameter given twice is refused (RFC 6749 section 3.1).
fn parse_pairs(s: &[u8]) -> Result<HashMap<String, String>, String> {
    let mut map = HashMap::new();
    for (k, v) in url::form_urlencoded::parse(s) {
        if map.insert(k.to_string(), v.to_string()).is_some() {
            return Err(format!("{k} is given more than once"));
        }
    }
    Ok(map)
}

/// An `https` URI with a host, no user info and no fragment.
fn https_host(uri: &str) -> Option<String> {
    if uri.len() > MAX_URI_LEN {
        return None;
    }
    let u = url::Url::parse(uri).ok()?;
    if u.scheme() != "https" || u.fragment().is_some() || !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    u.host_str().map(|h| h.to_ascii_lowercase())
}

/// Logs an internal failure; responses carry only a generic message.
fn log_failure(what: &str, e: &dyn std::fmt::Display) {
    eprintln!("[mcp-server] sign-in: {what} failed: {e}");
}

const INTERNAL: &str = "Whimbrel ran into a problem. Try again.";

fn server_error() -> Response {
    oauth_error(StatusCode::INTERNAL_SERVER_ERROR, "server_error", INTERNAL)
}

/// `Err(())` means a database failure, already logged.
fn find_client(store: &Store, client_id: &str) -> Result<Option<RemoteClient>, ()> {
    let Ok(id) = client_id.parse::<i64>() else { return Ok(None) };
    match store.list_remote_clients(false) {
        Ok(v) => Ok(v.into_iter().find(|c| c.id == id)),
        Err(e) => {
            log_failure("list clients", &e);
            Err(())
        }
    }
}

const COOKIE_PREFIX: &str = "whimbrel_auth_";

/// The value of cookie `name` from the request's `Cookie` headers.
fn cookie(headers: &http::HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .filter_map(|kv| kv.trim().split_once('='))
        .find(|(k, _)| *k == name)
        .map(|(_, v)| v.to_string())
}

fn now_secs(pairing: &Pairing) -> i64 {
    pairing.clock().unix_ms() / 1000
}

// ---- discovery ----

async fn protected_resource(State(s): State<AppState>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "resource": s.resource,
            "authorization_servers": [s.issuer],
            "scopes_supported": [GRANTED_SCOPE],
            "bearer_methods_supported": ["header"],
        }),
    )
}

async fn authorization_server(State(s): State<AppState>) -> Response {
    json_response(
        StatusCode::OK,
        json!({
            "issuer": s.issuer,
            "authorization_endpoint": format!("{}/authorize", s.issuer),
            "token_endpoint": format!("{}/token", s.issuer),
            "registration_endpoint": format!("{}/register", s.issuer),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": ["none", "client_secret_post"],
            "scopes_supported": [GRANTED_SCOPE],
        }),
    )
}

// ---- registration (RFC 7591) ----

fn bad_metadata(description: &str) -> Response {
    oauth_error(StatusCode::BAD_REQUEST, "invalid_client_metadata", description)
}

async fn register(State(s): State<AppState>, body: Bytes) -> Response {
    // The window first: outside it, nothing about the request matters.
    if !s.pairing.is_open(s.pairing.clock().now()) {
        return json_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }));
    }
    let Ok(Value::Object(m)) = serde_json::from_slice::<Value>(&body) else {
        return bad_metadata("the body must be a JSON object");
    };
    let Some(Value::Array(raw_uris)) = m.get("redirect_uris") else {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris is required");
    };
    if raw_uris.is_empty() || raw_uris.len() > MAX_REDIRECT_URIS {
        return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "give 1 to 5 redirect_uris");
    }
    let mut uris = Vec::new();
    let mut first_host = None;
    for u in raw_uris {
        let Some(u) = u.as_str() else {
            return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris must be strings");
        };
        let Some(host) = https_host(u) else {
            return oauth_error(StatusCode::BAD_REQUEST, "invalid_redirect_uri", "redirect_uris must be https");
        };
        first_host.get_or_insert(host);
        uris.push(u.to_string());
    }
    let method = match m.get("token_endpoint_auth_method") {
        None | Some(Value::Null) => "none",
        Some(Value::String(v)) if v == "none" || v == "client_secret_post" => v.as_str(),
        Some(_) => return bad_metadata("token_endpoint_auth_method must be none or client_secret_post"),
    };
    // Values beyond these are ignored: the client gets only what this server supports.
    if let Some(g) = m.get("grant_types") {
        if !g.as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some("authorization_code"))) {
            return bad_metadata("grant_types must include authorization_code");
        }
    }
    if let Some(r) = m.get("response_types") {
        if !r.as_array().is_some_and(|a| a.iter().any(|v| v.as_str() == Some("code"))) {
            return bad_metadata("response_types must include code");
        }
    }
    let name: String = m
        .get("client_name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .chars()
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_CLIENT_NAME_CHARS)
        .collect();
    let name = if name.is_empty() { first_host.unwrap_or_default() } else { name };

    let store = s.store.clone();
    let inserted = s.pairing.register(|| lock_store(&store).insert_remote_client(&name, &uris, method));
    let (id, secret) = match inserted {
        Err(WindowRefusal::Closed) => {
            return json_response(StatusCode::FORBIDDEN, json!({ "error": "access_denied" }))
        }
        Err(WindowRefusal::Full) => {
            return oauth_error(StatusCode::TOO_MANY_REQUESTS, "access_denied", "too many registrations")
        }
        Ok(Err(e)) => {
            log_failure("register client", &e);
            return server_error();
        }
        Ok(Ok(v)) => v,
    };
    let mut out = json!({
        "client_id": id.to_string(),
        "client_id_issued_at": now_secs(&s.pairing),
        "client_name": name,
        "redirect_uris": uris,
        "grant_types": ["authorization_code", "refresh_token"],
        "response_types": ["code"],
        "token_endpoint_auth_method": method,
        "scope": GRANTED_SCOPE,
    });
    if let Some(secret) = secret {
        out["client_secret"] = json!(secret);
        out["client_secret_expires_at"] = json!(0);
    }
    json_response(StatusCode::CREATED, out)
}

// ---- authorize ----

async fn authorize(State(s): State<AppState>, RawQuery(q): RawQuery) -> Response {
    // Outside the window: refuse before anything else, and add no prompt.
    if !s.pairing.is_open(s.pairing.clock().now()) {
        return error_page(
            StatusCode::FORBIDDEN,
            "Whimbrel isn't accepting new cloud apps right now. In Whimbrel, choose Add a cloud app, then try again.",
        );
    }
    let p = match parse_pairs(q.as_deref().unwrap_or("").as_bytes()) {
        Ok(p) => p,
        Err(e) => return error_page(StatusCode::BAD_REQUEST, &e),
    };
    // Until the redirect URI is known good, errors are shown here, never redirected.
    let Some(client_id) = p.get("client_id") else {
        return error_page(StatusCode::BAD_REQUEST, "The request names no app.");
    };
    let client = {
        let store = lock_store(&s.store);
        match find_client(&store, client_id) {
            Ok(c) => c,
            Err(()) => return error_page(StatusCode::INTERNAL_SERVER_ERROR, INTERNAL),
        }
    };
    let Some(client) = client.filter(|c| c.revoked_at_unix_ms.is_none()) else {
        return client_refused();
    };
    let approved = client.approved_at_unix_ms.is_some();
    // An approved public client signs in once. It has no secret, so a code issued to its id again
    // could be redeemed by anyone who started the flow: a stranger could take over the existing
    // row behind a prompt that shows the app's real name and adds nothing new to Settings. Such a
    // client registers again instead, which shows up as a new app. A client_secret_post client
    // (claude.ai) may sign in again with its id, since only the holder of its secret can redeem
    // the code.
    if approved && client.token_endpoint_auth_method != "client_secret_post" {
        return client_refused();
    }
    let Some(redirect_uri) = p.get("redirect_uri").filter(|u| client.redirect_uris.iter().any(|r| r == *u)) else {
        return client_refused();
    };
    let Some(redirect_host) = https_host(redirect_uri) else {
        return client_refused();
    };
    let state = p.get("state").cloned();
    // Errors go back to the client (RFC 6749 section 4.1.2.1) only for a client the user has
    // approved. Anyone can register an unapproved one with any https redirect URI while a window
    // is open, so redirecting for it would make this host an open redirect (RFC 9700 section
    // 4.11.2). Its errors are shown here, in plain words.
    let fail = |error: &str, description: &str| {
        if !approved {
            return error_page(StatusCode::BAD_REQUEST, BAD_REQUEST_FROM_APP);
        }
        redirect(&with_query(
            redirect_uri,
            &[("error", Some(error)), ("error_description", Some(description)), ("state", state.as_deref())],
        ))
    };
    if p.get("response_type").map(String::as_str) != Some("code") {
        return fail("unsupported_response_type", "response_type must be code");
    }
    if p.get("code_challenge_method").map(String::as_str) != Some("S256") {
        return fail("invalid_request", "code_challenge_method must be S256");
    }
    let Some(challenge) = p.get("code_challenge").filter(|c| c.len() == 43 && is_pkce_shaped(c)) else {
        return fail("invalid_request", "a S256 code_challenge is required");
    };
    if let Some(r) = p.get("resource") {
        if *r != s.resource {
            return fail("invalid_target", "resource must be this server's /mcp address");
        }
    }
    let asked: Vec<&str> = p.get("scope").map(|v| v.split_whitespace().collect()).unwrap_or_default();
    let mut scopes: Vec<String> =
        SCOPES_THE_PROMPT_CAN_SHOW.iter().filter(|x| asked.contains(x)).map(|x| x.to_string()).collect();
    if scopes.is_empty() {
        scopes.push(GRANTED_SCOPE.to_string());
    }
    let known_host = KNOWN_REDIRECT_HOSTS.contains(&redirect_host.as_str());
    // Binds the request to this browser: only it can collect the answer at /authorize/complete.
    let browser_secret = random_secret();
    let begun = s.pairing.begin(NewRequest {
        client_id: client.id,
        client_name: client.name.clone(),
        redirect_uri: redirect_uri.clone(),
        redirect_host,
        known_host,
        scopes,
        state: state.clone(),
        code_challenge: challenge.clone(),
        cookie_hash: hash_oauth_secret(&browser_secret),
    });
    let Begun { auth, match_code } = match begun {
        Ok(b) => b,
        Err(WindowRefusal::Closed) => {
            return error_page(
                StatusCode::FORBIDDEN,
                "Whimbrel isn't accepting new cloud apps right now. In Whimbrel, choose Add a cloud app, then try again.",
            )
        }
        Err(WindowRefusal::Full) => {
            return error_page(
                StatusCode::TOO_MANY_REQUESTS,
                "Too many sign-in requests. In Whimbrel, choose Add a cloud app again, then try again.",
            )
        }
    };
    let mut r = page(
        StatusCode::OK,
        "Approve in Whimbrel",
        &format!(
            "<main id=\"sign-in\" data-id=\"{id}\"><h1>Approve in Whimbrel</h1>\
             <p>Open Whimbrel on the computer you're connecting and type this code:</p>\
             <p class=\"code\">{code}</p><p id=\"note\">Waiting for your answer in Whimbrel.</p></main>",
            id = auth.id,
            code = escape_html(&grouped_code(&match_code)),
        ),
        true,
    );
    let set = format!(
        "{COOKIE_PREFIX}{id}={browser_secret}; HttpOnly; Secure; SameSite=Lax; Path=/authorize; Max-Age=900",
        id = auth.id
    );
    if let Ok(v) = HeaderValue::from_str(&set) {
        r.headers_mut().insert(header::SET_COOKIE, v);
    }
    r
}

async fn authorize_status(State(s): State<AppState>, RawQuery(q): RawQuery) -> Response {
    let id = parse_pairs(q.as_deref().unwrap_or("").as_bytes())
        .ok()
        .and_then(|p| p.get("id").and_then(|v| v.parse::<u64>().ok()));
    // Never the code or the redirect: only where to go next, which needs this browser's cookie.
    let next = |id: u64| format!("/authorize/complete?id={id}");
    match id.and_then(|i| s.pairing.status(i).map(|st| (i, st))) {
        None => json_response(StatusCode::NOT_FOUND, json!({ "state": "expired" })),
        Some((_, Status::Waiting)) => json_response(StatusCode::OK, json!({ "state": "waiting" })),
        Some((_, Status::Expired)) => json_response(StatusCode::OK, json!({ "state": "expired" })),
        Some((i, Status::Allowed)) => json_response(StatusCode::OK, json!({ "state": "allowed", "next": next(i) })),
        Some((i, Status::Denied)) => json_response(StatusCode::OK, json!({ "state": "denied", "next": next(i) })),
    }
}

/// Hands the answer to the browser that started the flow (it holds the cookie), once, as a
/// redirect to the registered redirect URI.
async fn authorize_complete(State(s): State<AppState>, headers: http::HeaderMap, RawQuery(q): RawQuery) -> Response {
    let id = parse_pairs(q.as_deref().unwrap_or("").as_bytes())
        .ok()
        .and_then(|p| p.get("id").and_then(|v| v.parse::<u64>().ok()));
    let Some(id) = id else {
        return error_page(StatusCode::BAD_REQUEST, "This sign-in link isn't valid.");
    };
    let name = format!("{COOKIE_PREFIX}{id}");
    match s.pairing.complete(id, cookie(&headers, &name).as_deref()) {
        Ok(to) => {
            let mut r = redirect(&to);
            let clear = format!("{name}=; HttpOnly; Secure; SameSite=Lax; Path=/authorize; Max-Age=0");
            if let Ok(v) = HeaderValue::from_str(&clear) {
                r.headers_mut().insert(header::SET_COOKIE, v);
            }
            r
        }
        Err(CompleteRefusal::NotReady) => error_page(
            StatusCode::CONFLICT,
            "This sign-in has no answer yet, or it has expired. Go back to the app you came from and try again.",
        ),
        Err(CompleteRefusal::NotYours) => error_page(
            StatusCode::FORBIDDEN,
            "This sign-in was started in another browser, or it was already used. Go back to the app you came from and try again.",
        ),
    }
}

async fn poll_js() -> Response {
    let mut r = POLL_JS.into_response();
    let h = r.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/javascript; charset=utf-8"));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    r
}

// ---- token ----

fn invalid_client() -> Response {
    oauth_error(StatusCode::UNAUTHORIZED, "invalid_client", "client authentication failed")
}

fn invalid_grant(description: &str) -> Response {
    oauth_error(StatusCode::BAD_REQUEST, "invalid_grant", description)
}

/// The client behind the form, live, with its secret checked when it has one. The secret is
/// taken from the form body only.
fn authenticate(store: &Store, p: &HashMap<String, String>) -> Result<RemoteClient, Response> {
    let Some(client_id) = p.get("client_id") else { return Err(invalid_client()) };
    let client = match find_client(store, client_id) {
        Ok(Some(c)) => c,
        Ok(None) => return Err(invalid_client()),
        Err(()) => return Err(server_error()),
    };
    if client.revoked_at_unix_ms.is_some() {
        return Err(invalid_client());
    }
    if client.token_endpoint_auth_method == "client_secret_post" {
        let Some(secret) = p.get("client_secret") else { return Err(invalid_client()) };
        match store.check_client_secret(client.id, secret) {
            Ok(true) => {}
            Ok(false) => return Err(invalid_client()),
            Err(e) => {
                log_failure("check client secret", &e);
                return Err(server_error());
            }
        }
    }
    Ok(client)
}

fn tokens_response(access_token: String, refresh_token: String) -> Response {
    let mut r = json_response(
        StatusCode::OK,
        json!({
            "access_token": access_token,
            "token_type": "Bearer",
            "expires_in": ACCESS_TOKEN_SECONDS,
            "refresh_token": refresh_token,
            "scope": GRANTED_SCOPE,
        }),
    );
    r.headers_mut().insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
    r
}

async fn token(State(s): State<AppState>, body: Bytes) -> Response {
    let p = match parse_pairs(&body) {
        Ok(p) => p,
        Err(e) => return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", &e),
    };
    let now_ms = s.pairing.clock().unix_ms();
    match p.get("grant_type").map(String::as_str) {
        Some("authorization_code") => {
            let (Some(code), Some(redirect_uri), Some(verifier)) =
                (p.get("code"), p.get("redirect_uri"), p.get("code_verifier"))
            else {
                return oauth_error(
                    StatusCode::BAD_REQUEST,
                    "invalid_request",
                    "code, redirect_uri and code_verifier are required",
                );
            };
            if let Some(r) = p.get("resource") {
                if *r != s.resource {
                    return oauth_error(StatusCode::BAD_REQUEST, "invalid_target", "unknown resource");
                }
            }
            let store = lock_store(&s.store);
            let client = match authenticate(&store, &p) {
                Ok(c) => c,
                Err(r) => return r,
            };
            // Only this client's code is taken; it is spent from here on, whatever happens next.
            let found = match store.take_oauth_code(&hash_oauth_secret(code), client.id, now_ms) {
                Ok(f) => f,
                Err(e) => {
                    log_failure("take code", &e);
                    return server_error();
                }
            };
            let Some(found) = found else { return invalid_grant("the code is not valid") };
            if found.client_id != client.id {
                return invalid_grant("the code is not valid");
            }
            if &found.redirect_uri != redirect_uri {
                return invalid_grant("redirect_uri does not match");
            }
            if !is_pkce_shaped(verifier) || s256_challenge(verifier) != found.code_challenge {
                return invalid_grant("code_verifier does not match");
            }
            if client.approved_at_unix_ms.is_none() {
                return invalid_grant("the app is not approved");
            }
            // A new refresh token family for each sign-in.
            match issue(&store, client.id, &random_secret(), now_ms) {
                Ok(t) => tokens_response(t.access_token, t.refresh_token),
                Err(e) => {
                    log_failure("issue tokens", &e);
                    server_error()
                }
            }
        }
        Some("refresh_token") => {
            let Some(refresh) = p.get("refresh_token") else {
                return oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "refresh_token is required");
            };
            // No window check: approved clients refresh at any time.
            let store = lock_store(&s.store);
            let client = match authenticate(&store, &p) {
                Ok(c) => c,
                Err(r) => return r,
            };
            // Only this client's token is looked at: another client's is neither spent nor revoked.
            let used = match store.use_refresh_token(&hash_oauth_secret(refresh), client.id, now_ms) {
                Ok(u) => u,
                Err(e) => {
                    log_failure("use refresh token", &e);
                    return server_error();
                }
            };
            match used {
                RefreshUse::Ok { client_id, family } if client_id == client.id => {
                    match issue(&store, client_id, &family, now_ms) {
                        Ok(t) => tokens_response(t.access_token, t.refresh_token),
                        Err(e) => {
                            log_failure("issue tokens", &e);
                            server_error()
                        }
                    }
                }
                // Reuse has revoked the client in the store.
                RefreshUse::Ok { .. } | RefreshUse::Reused { .. } | RefreshUse::Unknown => {
                    invalid_grant("the refresh token is not valid")
                }
            }
        }
        Some(_) => oauth_error(StatusCode::BAD_REQUEST, "unsupported_grant_type", "unsupported grant_type"),
        None => oauth_error(StatusCode::BAD_REQUEST, "invalid_request", "grant_type is required"),
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Answer, Clock, PairingError, AUTH_REQUEST_LIFETIME, MAX_CODE_ATTEMPTS, PAIRING_WINDOW};
    use super::*;
    use std::time::{Duration, Instant};
    use tower::ServiceExt;

    const ISSUER: &str = "https://abc123.mcp.whimbrelapp.com";
    const CALLBACK: &str = "https://claude.ai/api/mcp/auth_callback";
    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    /// claude.ai's `/register` body, rebuilt from the Task 0 live test findings (research file 958
    /// records the fields and values as a table; no raw capture of the body was kept).
    const CLAUDE_REGISTRATION: &str = r#"{"redirect_uris":["https://claude.ai/api/mcp/auth_callback"],"token_endpoint_auth_method":"client_secret_post","grant_types":["authorization_code","refresh_token"],"client_name":"Claude","scope":"read"}"#;

    struct TestClock {
        base: Instant,
        base_ms: i64,
        offset: Mutex<Duration>,
    }

    impl Clock for TestClock {
        fn now(&self) -> Instant {
            self.base + *self.offset.lock().unwrap()
        }
        fn unix_ms(&self) -> i64 {
            self.base_ms + self.offset.lock().unwrap().as_millis() as i64
        }
    }

    struct H {
        store: Arc<Mutex<Store>>,
        pairing: Arc<Pairing>,
        clock: Arc<TestClock>,
        router: Router,
        /// The cookie `/authorize` set for each request id.
        cookies: Mutex<HashMap<u64, String>>,
    }

    impl H {
        fn new() -> Self {
            let store = Arc::new(Mutex::new(Store::open_in_memory().unwrap()));
            let clock =
                Arc::new(TestClock { base: Instant::now(), base_ms: 1_800_000_000_000, offset: Mutex::new(Duration::ZERO) });
            let pairing = Arc::new(Pairing::new(store.clone(), clock.clone()));
            let router = oauth_router(store.clone(), pairing.clone(), ISSUER.to_string());
            Self { store, pairing, clock, router, cookies: Mutex::new(HashMap::new()) }
        }

        fn open(&self) {
            self.pairing.open(self.clock.now());
        }

        fn advance(&self, d: Duration) {
            *self.clock.offset.lock().unwrap() += d;
        }

        async fn send(&self, req: http::Request<Body>) -> Response {
            self.router.clone().oneshot(req).await.unwrap()
        }

        async fn get(&self, uri: &str) -> Response {
            self.send(http::Request::get(uri).body(Body::empty()).unwrap()).await
        }

        async fn register_body(&self, body: &str) -> Response {
            self.send(
                http::Request::post("/register")
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(body.to_string()))
                    .unwrap(),
            )
            .await
        }

        /// Registers a client; returns its id and secret.
        async fn register(&self, method: &str, redirect: &str) -> (String, Option<String>) {
            let body = json!({ "redirect_uris": [redirect], "token_endpoint_auth_method": method, "client_name": "Claude" });
            let r = self.register_body(&body.to_string()).await;
            assert_eq!(r.status(), StatusCode::CREATED);
            let v = body_json(r).await;
            (v["client_id"].as_str().unwrap().to_string(), v["client_secret"].as_str().map(String::from))
        }

        async fn authorize_with(&self, pairs: &[(&str, &str)]) -> Response {
            let q = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish();
            self.get(&format!("/authorize?{q}")).await
        }

        async fn authorize(&self, client_id: &str) -> Response {
            self.authorize_with(&[
                ("client_id", client_id),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
                ("state", "st-1"),
                ("scope", "read"),
                ("resource", &format!("{ISSUER}/mcp")),
            ])
            .await
        }

        /// The pending id from the authorize page; its cookie is remembered.
        async fn begin(&self, client_id: &str) -> u64 {
            let r = self.authorize(client_id).await;
            assert_eq!(r.status(), StatusCode::OK);
            self.keep_cookie(r).await
        }

        async fn keep_cookie(&self, r: Response) -> u64 {
            let set = r.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
            let id = page_id(r).await;
            let (pair, attrs) = set.split_once(';').unwrap();
            assert_eq!(attrs.trim(), "HttpOnly; Secure; SameSite=Lax; Path=/authorize; Max-Age=900");
            let (name, value) = pair.split_once('=').unwrap();
            assert_eq!(name, format!("{COOKIE_PREFIX}{id}"));
            self.cookies.lock().unwrap().insert(id, value.to_string());
            id
        }

        fn cookie_of(&self, id: u64) -> String {
            self.cookies.lock().unwrap()[&id].clone()
        }

        /// `/authorize/complete` with the given cookie value (or none).
        async fn complete(&self, id: u64, cookie: Option<&str>) -> Response {
            let mut req = http::Request::get(format!("/authorize/complete?id={id}"));
            if let Some(c) = cookie {
                req = req.header(header::COOKIE, format!("other=1; {COOKIE_PREFIX}{id}={c}"));
            }
            self.send(req.body(Body::empty()).unwrap()).await
        }

        /// After an Allow: the code, collected the way the browser would.
        async fn code_for(&self, id: u64) -> String {
            let st = self.status(id).await;
            assert_eq!(st, json!({ "state": "allowed", "next": format!("/authorize/complete?id={id}") }));
            let r = self.complete(id, Some(&self.cookie_of(id))).await;
            assert_eq!(r.status(), StatusCode::FOUND);
            location_param(&r, "code").unwrap()
        }

        async fn status(&self, id: u64) -> Value {
            body_json(self.get(&format!("/authorize/status?id={id}")).await).await
        }

        async fn token(&self, pairs: &[(&str, &str)]) -> (StatusCode, Value) {
            let body = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(pairs).finish();
            let r = self
                .send(
                    http::Request::post("/token")
                        .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                        .body(Body::from(body))
                        .unwrap(),
                )
                .await;
            let status = r.status();
            (status, body_json(r).await)
        }

        /// Runs register, authorize, allow and the code exchange; returns the client id, secret
        /// and the token response.
        async fn sign_in(&self) -> (String, Option<String>, Value) {
            self.open();
            let (cid, secret) = self.register("client_secret_post", CALLBACK).await;
            let id = self.begin(&cid).await;
            self.pairing.decide(id, self.pairing.right_code(id), vec!["read".into()]).unwrap();
            let code = self.code_for(id).await;
            let (st, v) = self.exchange(&cid, secret.as_deref(), &code, VERIFIER).await;
            assert_eq!(st, StatusCode::OK, "{v}");
            (cid, secret, v)
        }

        async fn exchange(&self, cid: &str, secret: Option<&str>, code: &str, verifier: &str) -> (StatusCode, Value) {
            let mut pairs = vec![
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", CALLBACK),
                ("code_verifier", verifier),
                ("client_id", cid),
            ];
            if let Some(s) = secret {
                pairs.push(("client_secret", s));
            }
            self.token(&pairs).await
        }

        async fn refresh(&self, cid: &str, secret: Option<&str>, refresh: &str) -> (StatusCode, Value) {
            let mut pairs = vec![("grant_type", "refresh_token"), ("refresh_token", refresh), ("client_id", cid)];
            if let Some(s) = secret {
                pairs.push(("client_secret", s));
            }
            self.token(&pairs).await
        }

        fn access_live(&self, token: &str) -> bool {
            lock_store(&self.store).find_access_token(&hash_oauth_secret(token), self.clock.unix_ms()).unwrap().is_some()
        }

        fn client_count(&self) -> usize {
            lock_store(&self.store).list_remote_clients(false).unwrap().len()
        }
    }

    async fn body_bytes(r: Response) -> Vec<u8> {
        axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap().to_vec()
    }

    async fn body_json(r: Response) -> Value {
        serde_json::from_slice(&body_bytes(r).await).unwrap()
    }

    async fn body_text(r: Response) -> String {
        String::from_utf8(body_bytes(r).await).unwrap()
    }

    async fn page_id(r: Response) -> u64 {
        let html = body_text(r).await;
        let start = html.find("data-id=\"").expect("the page carries the request id") + 9;
        let end = start + html[start..].find('"').unwrap();
        html[start..end].parse().unwrap()
    }

    fn location_param(r: &Response, name: &str) -> Option<String> {
        let loc = r.headers().get(header::LOCATION)?.to_str().ok()?;
        let u = url::Url::parse(loc).ok()?;
        u.query_pairs().find(|(k, _)| k == name).map(|(_, v)| v.to_string())
    }

    #[tokio::test]
    async fn register_outside_the_window_is_403() {
        let h = H::new();
        let r = h.register_body(CLAUDE_REGISTRATION).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert_eq!(body_json(r).await, json!({ "error": "access_denied" }));
        assert_eq!(h.client_count(), 0);
        // After the window times out, the same.
        h.open();
        h.advance(PAIRING_WINDOW);
        assert_eq!(h.register_body(CLAUDE_REGISTRATION).await.status(), StatusCode::FORBIDDEN);
        assert_eq!(h.client_count(), 0);
    }

    #[tokio::test]
    async fn authorize_outside_the_window_is_403_and_adds_no_prompt() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        h.advance(PAIRING_WINDOW + Duration::from_secs(1));
        let r = h.authorize(&cid).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        assert!(r.headers().get(header::LOCATION).is_none());
        assert!(h.pairing.pending().is_empty());
        // The window closing deleted the unapproved client.
        assert_eq!(h.client_count(), 0);
        // Cancel closes it too.
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        h.pairing.cancel();
        assert_eq!(h.authorize(&cid).await.status(), StatusCode::FORBIDDEN);
        assert!(h.pairing.pending().is_empty());
        assert!(!h.pairing.is_open(h.clock.now()));
    }

    #[tokio::test]
    async fn the_fourth_pending_request_in_a_window_is_refused() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        for _ in 0..3 {
            h.begin(&cid).await;
        }
        let r = h.authorize(&cid).await;
        assert_eq!(r.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(h.pairing.pending().len(), 3);
        // Ids differ and match codes are 6 digits.
        let p = h.pairing.pending();
        assert!(p[0].id != p[1].id && p[1].id != p[2].id && p[0].id != p[2].id);
        assert!(p.iter().all(|a| {
            let c = h.pairing.code_of(a.id);
            c.len() == 6 && c.bytes().all(|b| b.is_ascii_digit())
        }));
    }

    #[tokio::test]
    async fn allow_completes_the_flow_and_closes_the_window() {
        let h = H::new();
        h.open();
        let (cid, secret) = h.register("client_secret_post", CALLBACK).await;
        let (other, _) = h.register("none", CALLBACK).await;
        let r = h.authorize(&cid).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert_eq!(r.headers()[header::CONTENT_SECURITY_POLICY], PAGE_CSP);
        assert_eq!(r.headers()[header::X_FRAME_OPTIONS], "DENY");
        let set = r.headers()[header::SET_COOKIE].to_str().unwrap().to_string();
        let html = body_text(r).await;
        assert!(html.contains(r#"<script src="/authorize/poll.js"></script>"#));
        let pending = h.pairing.pending();
        assert_eq!(pending.len(), 1);
        let p = &pending[0];
        assert!(!p.others_pending);
        let code = h.pairing.code_of(p.id);
        // The page shows the code as "123 456", with the new wording; the app is never given it.
        assert!(html.contains(&format!("<p class=\"code\">{} {}</p>", &code[..3], &code[3..])), "{html}");
        assert!(html.contains("Open Whimbrel on the computer you're connecting and type this code:"), "{html}");
        assert!(html.contains("Waiting for your answer in Whimbrel."), "{html}");
        assert!(!format!("{p:?}").contains(&code), "the pending request never carries the code");
        let start = html.find("data-id=\"").unwrap() + 9;
        let page_id: u64 = html[start..start + html[start..].find('"').unwrap()].parse().unwrap();
        assert_eq!(page_id, p.id);
        assert_eq!(p.client_name, "Claude");
        assert_eq!(p.redirect_host, "claude.ai");
        assert!(p.known_host);
        assert_eq!(p.scopes, vec!["read"]);
        assert_eq!(h.status(p.id).await, json!({ "state": "waiting" }));

        let cookie = set.split(';').next().unwrap().split_once('=').unwrap().1.to_string();
        h.cookies.lock().unwrap().insert(p.id, cookie);
        h.pairing.decide(p.id, h.pairing.right_code(p.id), vec!["read".into()]).unwrap();
        let st = h.status(p.id).await;
        assert_eq!(st["state"], "allowed");
        let r = h.complete(p.id, Some(&h.cookie_of(p.id))).await;
        assert_eq!(r.status(), StatusCode::FOUND);
        assert!(r.headers()[header::LOCATION].to_str().unwrap().starts_with(CALLBACK));
        assert_eq!(location_param(&r, "state").as_deref(), Some("st-1"));
        let code = location_param(&r, "code").unwrap();
        assert!(!h.pairing.is_open(h.clock.now()));
        assert!(h.pairing.pending().is_empty());
        // The other, unapproved client went when the window closed.
        let left = lock_store(&h.store).list_remote_clients(false).unwrap();
        assert_eq!(left.iter().map(|c| c.id.to_string()).collect::<Vec<_>>(), vec![cid.clone()]);
        assert!(!left.iter().any(|c| c.id.to_string() == other));
        assert_eq!(h.register_body(CLAUDE_REGISTRATION).await.status(), StatusCode::FORBIDDEN);

        let (st, v) = h.exchange(&cid, secret.as_deref(), &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        assert_eq!(v["token_type"], "Bearer");
        assert_eq!(v["expires_in"], 3600);
        assert_eq!(v["scope"], "read");
        let access = v["access_token"].as_str().unwrap();
        assert_eq!(access.len(), 43);
        assert!(v["refresh_token"].as_str().unwrap().len() == 43);
        assert!(h.access_live(access));
        // A code works once.
        let (st, v) = h.exchange(&cid, secret.as_deref(), &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
    }

    #[tokio::test]
    async fn deny_redirects_with_access_denied() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.pairing.decide(id, Answer::Deny, vec![]).unwrap();
        let st = h.status(id).await;
        assert_eq!(st, json!({ "state": "denied", "next": format!("/authorize/complete?id={id}") }));
        let r = h.complete(id, Some(&h.cookie_of(id))).await;
        assert_eq!(r.status(), StatusCode::FOUND);
        assert_eq!(location_param(&r, "error").as_deref(), Some("access_denied"));
        assert_eq!(location_param(&r, "state").as_deref(), Some("st-1"));
        assert!(location_param(&r, "code").is_none());
        // Once only.
        assert!(h.complete(id, Some(&h.cookie_of(id))).await.headers().get(header::LOCATION).is_none());
        assert_eq!(h.pairing.decide(id, h.pairing.right_code(id), vec![]), Err(PairingError::NotWaiting));
        // A deny does not close the window, and the client stays unapproved.
        assert!(h.pairing.is_open(h.clock.now()));
        assert!(lock_store(&h.store).list_remote_clients(true).unwrap().is_empty());
    }

    /// A code that is not request `id`'s: the right one with its last digit changed.
    fn wrong_code(h: &H, id: u64) -> Answer {
        let mut c = h.pairing.code_of(id).into_bytes();
        c[5] = if c[5] == b'9' { b'0' } else { c[5] + 1 };
        Answer::Allow { code: String::from_utf8(c).unwrap() }
    }

    #[tokio::test]
    async fn the_typed_code_allows_with_or_without_the_space() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        let code = h.pairing.code_of(id);
        let spaced = format!("{} {}", &code[..3], &code[3..]);
        h.pairing.decide(id, Answer::Allow { code: spaced }, vec![]).unwrap();
        assert_eq!(h.status(id).await["state"], "allowed");
        assert_eq!(lock_store(&h.store).list_remote_clients(true).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_wrong_code_is_refused_and_counted() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        assert_eq!(h.pairing.decide(id, wrong_code(&h, id), vec![]), Err(PairingError::WrongCode { attempts_left: 2 }));
        // Nothing was allowed: still waiting, the client unapproved, the window open.
        assert_eq!(h.status(id).await, json!({ "state": "waiting" }));
        assert!(lock_store(&h.store).list_remote_clients(true).unwrap().is_empty());
        assert!(h.pairing.is_open(h.clock.now()));
        assert_eq!(h.pairing.pending().len(), 1);
        // No code at all, and a code of the wrong shape, count too.
        assert_eq!(
            h.pairing.decide(id, Answer::Allow { code: String::new() }, vec![]),
            Err(PairingError::WrongCode { attempts_left: 1 })
        );
        // The right code still works after wrong ones.
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        assert_eq!(h.status(id).await["state"], "allowed");
    }

    #[tokio::test]
    async fn the_third_wrong_code_denies_and_the_browser_gets_access_denied() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        assert_eq!(MAX_CODE_ATTEMPTS, 3);
        assert_eq!(h.pairing.decide(id, wrong_code(&h, id), vec![]), Err(PairingError::WrongCode { attempts_left: 2 }));
        assert_eq!(h.pairing.decide(id, wrong_code(&h, id), vec![]), Err(PairingError::WrongCode { attempts_left: 1 }));
        assert_eq!(h.pairing.decide(id, wrong_code(&h, id), vec![]), Err(PairingError::TooManyTries));
        // Denied, as Deny would: the right code no longer helps.
        assert_eq!(h.pairing.decide(id, h.pairing.right_code(id), vec![]), Err(PairingError::NotWaiting));
        assert!(h.pairing.pending().is_empty());
        assert_eq!(h.status(id).await, json!({ "state": "denied", "next": format!("/authorize/complete?id={id}") }));
        let r = h.complete(id, Some(&h.cookie_of(id))).await;
        assert_eq!(r.status(), StatusCode::FOUND);
        assert_eq!(location_param(&r, "error").as_deref(), Some("access_denied"));
        assert!(location_param(&r, "code").is_none());
        assert!(lock_store(&h.store).list_remote_clients(true).unwrap().is_empty());
    }

    #[tokio::test]
    async fn wrong_codes_count_per_request() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let a = h.begin(&cid).await;
        let b = h.begin(&cid).await;
        assert_eq!(h.pairing.decide(a, wrong_code(&h, a), vec![]), Err(PairingError::WrongCode { attempts_left: 2 }));
        assert_eq!(h.pairing.decide(a, wrong_code(&h, a), vec![]), Err(PairingError::WrongCode { attempts_left: 1 }));
        // Another request's code is a wrong code here, and b keeps its own count.
        assert_eq!(h.pairing.decide(b, wrong_code(&h, b), vec![]), Err(PairingError::WrongCode { attempts_left: 2 }));
        assert_eq!(h.pairing.decide(a, h.pairing.right_code(b), vec![]), Err(PairingError::TooManyTries));
        h.pairing.decide(b, h.pairing.right_code(b), vec![]).unwrap();
        assert_eq!(h.status(b).await["state"], "allowed");
    }

    #[test]
    fn the_code_is_compared_in_constant_time() {
        assert!(super::super::pairing::code_matches_for_test("123456", "123456"));
        assert!(super::super::pairing::code_matches_for_test("123 456", "123456"));
        assert!(!super::super::pairing::code_matches_for_test("123457", "123456"));
        assert!(!super::super::pairing::code_matches_for_test("12345", "123456"));
        assert!(!super::super::pairing::code_matches_for_test("", "123456"));
        // The comparison is subtle's ct_eq, never ==.
        let src = include_str!("pairing.rs").replace("\r\n", "\n");
        let f = &src[src.find("fn code_matches(").unwrap()..];
        let f = &f[..f.find("\n}\n").unwrap()];
        assert!(f.contains(".ct_eq("), "{f}");
        assert!(!f.contains("=="), "{f}");
    }

    #[tokio::test]
    async fn a_request_expires_after_5_minutes_or_when_the_window_closes() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.advance(AUTH_REQUEST_LIFETIME - Duration::from_secs(1));
        assert_eq!(h.status(id).await["state"], "waiting");
        h.advance(Duration::from_secs(1));
        assert_eq!(h.status(id).await["state"], "expired");
        assert!(h.pairing.pending().is_empty());
        assert_eq!(h.pairing.decide(id, h.pairing.right_code(id), vec![]), Err(PairingError::Expired));

        let id2 = h.begin(&cid).await;
        assert_eq!(h.pairing.pending().len(), 1);
        h.pairing.cancel();
        assert_eq!(h.status(id2).await["state"], "expired");
        assert!(h.pairing.pending().is_empty());
        assert_eq!(h.pairing.decide(id2, h.pairing.right_code(id2), vec![]), Err(PairingError::Expired));
        // An id nobody was given is unknown.
        assert_eq!(h.pairing.decide(id2 ^ 1, h.pairing.right_code(id2 ^ 1), vec![]), Err(PairingError::UnknownRequest));
        let r = h.get(&format!("/authorize/status?id={}", id2 ^ 1)).await;
        assert_eq!(r.status(), StatusCode::NOT_FOUND);
        assert_eq!(body_json(r).await, json!({ "state": "expired" }));
    }

    #[tokio::test]
    async fn a_wrong_pkce_verifier_is_refused() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec!["read".into()]).unwrap();
        let code = h.code_for(id).await;
        let wrong = "x".repeat(43);
        let (st, v) = h.exchange(&cid, None, &code, &wrong).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
        // The code is spent by the failed try.
        let (st, v) = h.exchange(&cid, None, &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
    }

    #[tokio::test]
    async fn plain_pkce_is_refused() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        for method in [Some("plain"), None] {
            let mut pairs = vec![
                ("client_id", cid.as_str()),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge", VERIFIER),
                ("state", "s"),
            ];
            if let Some(m) = method {
                pairs.push(("code_challenge_method", m));
            }
            let r = h.authorize_with(&pairs).await;
            // The client isn't approved yet, so the error is shown here, not redirected.
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
            assert!(r.headers().get(header::LOCATION).is_none());
            assert!(r.headers().get(header::SET_COOKIE).is_none());
        }
        // No challenge at all.
        let r = h
            .authorize_with(&[
                ("client_id", cid.as_str()),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge_method", "S256"),
            ])
            .await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(r.headers().get(header::LOCATION).is_none());
        assert!(h.pairing.pending().is_empty());
    }

    #[tokio::test]
    async fn a_redirect_uri_not_registered_is_refused() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        for uri in ["https://evil.example/cb", "https://claude.ai/api/mcp/auth_callback/x", ""] {
            let r = h
                .authorize_with(&[
                    ("client_id", cid.as_str()),
                    ("redirect_uri", uri),
                    ("response_type", "code"),
                    ("code_challenge", CHALLENGE),
                    ("code_challenge_method", "S256"),
                ])
                .await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST);
            assert!(r.headers().get(header::LOCATION).is_none(), "never redirect to an unchecked URI");
            assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        }
        // An unknown client is an error page too.
        let r = h.authorize("999999").await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(r.headers().get(header::LOCATION).is_none());
        assert!(h.pairing.pending().is_empty());
        // Registration takes only https redirect URIs.
        for bad in ["http://claude.ai/cb", "claude.ai/cb", "https://u:p@claude.ai/cb", "https://claude.ai/cb#f"] {
            let body = json!({ "redirect_uris": [bad], "client_name": "x" }).to_string();
            let r = h.register_body(&body).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
            assert_eq!(body_json(r).await["error"], "invalid_redirect_uri");
        }
    }

    #[tokio::test]
    async fn an_unknown_redirect_host_is_marked_not_known() {
        let h = H::new();
        h.open();
        let evil = "https://claude.ai.evil.example/cb";
        let body = json!({ "redirect_uris": [evil], "token_endpoint_auth_method": "none" }).to_string();
        let r = h.register_body(&body).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        let v = body_json(r).await;
        // No client_name: the redirect host stands in.
        assert_eq!(v["client_name"], "claude.ai.evil.example");
        let cid = v["client_id"].as_str().unwrap().to_string();
        let r = h
            .authorize_with(&[
                ("client_id", cid.as_str()),
                ("redirect_uri", evil),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        let p = h.pairing.pending();
        assert_eq!(p[0].redirect_host, "claude.ai.evil.example");
        assert!(!p[0].known_host);
        // A long name is cut to 100 characters.
        let long = "A".repeat(300);
        let body = json!({ "redirect_uris": [CALLBACK], "client_name": long }).to_string();
        let v = body_json(h.register_body(&body).await).await;
        assert_eq!(v["client_name"].as_str().unwrap().chars().count(), 100);
    }

    #[tokio::test]
    async fn client_name_drops_bidi_and_zero_width_characters() {
        let h = H::new();
        h.open();
        // Bidi embeddings, overrides and isolates, zero-width spaces and joiners, the word joiner,
        // the byte order mark, a soft hyphen and a tag character: all general category Cf.
        let name = "Cl\u{202E}a\u{2066}u\u{2069}d\u{200B}e\u{200C}\u{200D}\u{200E}\u{200F}\u{202A}\u{202B}\u{202C}\u{202D}\
                    \u{2060}\u{2067}\u{2068}\u{FEFF}\u{00AD}\u{061C}\u{E0041} App";
        let body = json!({ "redirect_uris": [CALLBACK], "client_name": name }).to_string();
        let v = body_json(h.register_body(&body).await).await;
        assert_eq!(v["client_name"], "Claude App");
        // A name of nothing but format characters falls back to the redirect host.
        let body = json!({ "redirect_uris": [CALLBACK], "client_name": "\u{202E}\u{200B}" }).to_string();
        let v = body_json(h.register_body(&body).await).await;
        assert_eq!(v["client_name"], "claude.ai");
    }

    #[tokio::test]
    async fn refresh_rotates_and_reuse_revokes() {
        let h = H::new();
        let (cid, secret, v) = h.sign_in().await;
        let r1 = v["refresh_token"].as_str().unwrap().to_string();
        let (st, v2) = h.refresh(&cid, secret.as_deref(), &r1).await;
        assert_eq!(st, StatusCode::OK, "{v2}");
        let r2 = v2["refresh_token"].as_str().unwrap().to_string();
        let a2 = v2["access_token"].as_str().unwrap().to_string();
        assert_ne!(r1, r2);
        assert!(h.access_live(&a2));
        assert_eq!(v2["scope"], "read");
        // Using r1 again revokes the client.
        let (st, v3) = h.refresh(&cid, secret.as_deref(), &r1).await;
        assert_eq!((st, v3["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
        assert!(!h.access_live(&a2));
        let (st, _) = h.refresh(&cid, secret.as_deref(), &r2).await;
        assert_ne!(st, StatusCode::OK);
        let c = lock_store(&h.store).list_remote_clients(false).unwrap();
        assert!(c[0].revoked_at_unix_ms.is_some());
    }

    #[tokio::test]
    async fn revoked_client_refresh_fails() {
        let h = H::new();
        let (cid, secret, v) = h.sign_in().await;
        let refresh = v["refresh_token"].as_str().unwrap();
        let access = v["access_token"].as_str().unwrap();
        lock_store(&h.store).revoke_mcp_client_token(cid.parse().unwrap()).unwrap();
        assert!(!h.access_live(access));
        let (st, _) = h.refresh(&cid, secret.as_deref(), refresh).await;
        assert_ne!(st, StatusCode::OK);
    }

    #[tokio::test]
    async fn approved_clients_refresh_outside_the_window() {
        let h = H::new();
        let (cid, secret, v) = h.sign_in().await;
        assert!(!h.pairing.is_open(h.clock.now()));
        h.advance(Duration::from_secs(2 * 3600));
        assert!(!h.access_live(v["access_token"].as_str().unwrap()), "access tokens last an hour");
        let (st, v2) = h.refresh(&cid, secret.as_deref(), v["refresh_token"].as_str().unwrap()).await;
        assert_eq!(st, StatusCode::OK, "{v2}");
        assert!(h.access_live(v2["access_token"].as_str().unwrap()));
        // Past 30 days a refresh token is dead.
        h.advance(Duration::from_secs(31 * 24 * 3600));
        let (st, v3) = h.refresh(&cid, secret.as_deref(), v2["refresh_token"].as_str().unwrap()).await;
        assert_eq!((st, v3["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
    }

    #[tokio::test]
    async fn write_scope_is_never_granted_in_phase_1() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let r = h
            .authorize_with(&[
                ("client_id", cid.as_str()),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
                ("scope", "write read admin write"),
            ])
            .await;
        assert_eq!(r.status(), StatusCode::OK);
        h.keep_cookie(r).await;
        let p = h.pairing.pending();
        // The prompt shows what was asked for (known scopes only).
        assert_eq!(p[0].scopes, vec!["read", "write"]);
        h.pairing.decide(p[0].id, h.pairing.right_code(p[0].id), vec!["read".into(), "write".into(), "admin".into()]).unwrap();
        let clients = lock_store(&h.store).list_remote_clients(true).unwrap();
        assert_eq!(clients[0].scopes, vec!["read"]);
        let code = h.code_for(p[0].id).await;
        let (st, v) = h.exchange(&cid, None, &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(v["scope"], "read");
    }

    #[tokio::test]
    async fn client_secret_post_clients_must_send_their_secret_at_token() {
        let h = H::new();
        h.open();
        let (cid, secret) = h.register("client_secret_post", CALLBACK).await;
        let secret = secret.expect("client_secret_post gets a secret");
        assert_eq!(secret.len(), 43, "32 random bytes, base64url");
        let id = h.begin(&cid).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let code = h.code_for(id).await;
        // Missing, wrong, or only in a Basic header: refused, and the code is not spent.
        let (st, v) = h.exchange(&cid, None, &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("invalid_client")));
        let (st, v) = h.exchange(&cid, Some("wrong"), &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("invalid_client")));
        let form = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("grant_type", "authorization_code"),
                ("code", code.as_str()),
                ("redirect_uri", CALLBACK),
                ("code_verifier", VERIFIER),
                ("client_id", cid.as_str()),
            ])
            .finish();
        use base64::Engine;
        let basic = base64::engine::general_purpose::STANDARD.encode(format!("{cid}:{secret}"));
        let r = h
            .send(
                http::Request::post("/token")
                    .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
                    .header(header::AUTHORIZATION, format!("Basic {basic}"))
                    .body(Body::from(form))
                    .unwrap(),
            )
            .await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
        let (st, v) = h.exchange(&cid, Some(&secret), &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        // The refresh needs the secret too.
        let (st, _) = h.refresh(&cid, None, v["refresh_token"].as_str().unwrap()).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn a_resource_other_than_this_servers_mcp_url_is_refused() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        for bad in [
            "https://other.mcp.whimbrelapp.com/mcp",
            "https://abc123.mcp.whimbrelapp.com",
            "https://abc123.mcp.whimbrelapp.com/mcp/",
            "x",
        ] {
            let r = h
                .authorize_with(&[
                    ("client_id", cid.as_str()),
                    ("redirect_uri", CALLBACK),
                    ("response_type", "code"),
                    ("code_challenge", CHALLENGE),
                    ("code_challenge_method", "S256"),
                    ("resource", bad),
                ])
                .await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
            assert!(r.headers().get(header::LOCATION).is_none(), "{bad}");
        }
        assert!(h.pairing.pending().is_empty());
        // The right one, and none at all, are fine.
        h.begin(&cid).await;
        let r = h
            .authorize_with(&[
                ("client_id", cid.as_str()),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .await;
        assert_eq!(r.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn claudes_real_registration_body_is_accepted() {
        let h = H::new();
        h.open();
        let r = h.register_body(CLAUDE_REGISTRATION).await;
        assert_eq!(r.status(), StatusCode::CREATED);
        let v = body_json(r).await;
        assert_eq!(v["client_name"], "Claude");
        assert_eq!(v["token_endpoint_auth_method"], "client_secret_post");
        assert_eq!(v["redirect_uris"], json!([CALLBACK]));
        assert!(v["client_secret"].as_str().is_some_and(|s| s.len() == 43));
        assert!(v["client_id"].as_str().is_some());
    }

    #[tokio::test]
    async fn discovery_documents_name_this_server() {
        let h = H::new();
        for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-protected-resource/mcp"] {
            let v = body_json(h.get(path).await).await;
            assert_eq!(v["resource"], format!("{ISSUER}/mcp"));
            assert_eq!(v["authorization_servers"], json!([ISSUER]));
        }
        let v = body_json(h.get("/.well-known/oauth-authorization-server").await).await;
        assert_eq!(v["issuer"], ISSUER);
        assert_eq!(v["authorization_endpoint"], format!("{ISSUER}/authorize"));
        assert_eq!(v["token_endpoint"], format!("{ISSUER}/token"));
        assert_eq!(v["registration_endpoint"], format!("{ISSUER}/register"));
        assert_eq!(v["code_challenge_methods_supported"], json!(["S256"]));
        assert_eq!(v["token_endpoint_auth_methods_supported"], json!(["none", "client_secret_post"]));
        assert_eq!(v["grant_types_supported"], json!(["authorization_code", "refresh_token"]));
        assert_eq!(v["scopes_supported"], json!(["read"]));
    }

    #[tokio::test]
    async fn an_origin_header_is_refused_except_on_the_browser_pages() {
        let h = H::new();
        h.open();
        let with_origin = |method: &str, uri: &str, body: &str| {
            http::Request::builder()
                .method(method)
                .uri(uri)
                .header(header::ORIGIN, "https://claude.ai")
                .body(Body::from(body.to_string()))
                .unwrap()
        };
        for (m, uri, body) in [
            ("GET", "/.well-known/oauth-protected-resource", ""),
            ("GET", "/.well-known/oauth-protected-resource/mcp", ""),
            ("GET", "/.well-known/oauth-authorization-server", ""),
            ("POST", "/register", CLAUDE_REGISTRATION),
            ("POST", "/token", "grant_type=refresh_token&refresh_token=x&client_id=1"),
        ] {
            assert_eq!(h.send(with_origin(m, uri, body)).await.status(), StatusCode::FORBIDDEN, "{uri}");
        }
        assert_eq!(h.client_count(), 0);
        let (cid, _) = h.register("none", CALLBACK).await;
        let q = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs([
                ("client_id", cid.as_str()),
                ("redirect_uri", CALLBACK),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
            ])
            .finish();
        let r = h.send(with_origin("GET", &format!("/authorize?{q}"), "")).await;
        assert_eq!(r.status(), StatusCode::OK);
        let id = h.keep_cookie(r).await;
        let r = h.send(with_origin("GET", &format!("/authorize/status?id={id}"), "")).await;
        assert_eq!(r.status(), StatusCode::OK);
        let r = h.send(with_origin("GET", "/authorize/poll.js", "")).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/javascript"));
    }

    #[tokio::test]
    async fn token_errors_follow_rfc_6749() {
        let h = H::new();
        let (st, v) = h.token(&[("grant_type", "password")]).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("unsupported_grant_type")));
        let (st, v) = h.token(&[]).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_request")));
        let (st, v) = h.token(&[("grant_type", "authorization_code"), ("code", "x")]).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_request")));
        let (st, v) = h.refresh("424242", None, "nope").await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::UNAUTHORIZED, Some("invalid_client")));
        // A code for another (approved, live) client is refused.
        h.open();
        let (a, _) = h.register("none", CALLBACK).await;
        let (b, _) = h.register("none", CALLBACK).await;
        lock_store(&h.store).approve_remote_client(b.parse().unwrap(), &["read".into()], 0).unwrap();
        let id = h.begin(&a).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let code = h.code_for(id).await;
        let (st, v) = h.exchange(&b, None, &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
        // A doubled parameter is refused.
        let (st, v) = h.token(&[("grant_type", "refresh_token"), ("grant_type", "refresh_token")]).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_request")));
    }

    #[tokio::test]
    async fn registration_needs_authorization_code_and_code_but_ignores_extras() {
        let h = H::new();
        h.open();
        let extra = json!({
            "redirect_uris": [CALLBACK],
            "grant_types": ["authorization_code", "refresh_token", "urn:ietf:params:oauth:grant-type:device_code"],
            "response_types": ["code", "token"],
        });
        assert_eq!(h.register_body(&extra.to_string()).await.status(), StatusCode::CREATED);
        for bad in [
            json!({ "redirect_uris": [CALLBACK], "grant_types": ["refresh_token"] }),
            json!({ "redirect_uris": [CALLBACK], "grant_types": [] }),
            json!({ "redirect_uris": [CALLBACK], "response_types": [] }),
            json!({ "redirect_uris": [CALLBACK], "response_types": ["token"] }),
        ] {
            let r = h.register_body(&bad.to_string()).await;
            assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{bad}");
            assert_eq!(body_json(r).await["error"], "invalid_client_metadata");
        }
    }

    #[tokio::test]
    async fn reopening_the_window_closes_the_old_one_first() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let mut ids = Vec::new();
        for _ in 0..3 {
            ids.push(h.begin(&cid).await);
        }
        h.open();
        for id in &ids {
            assert_eq!(h.status(*id).await["state"], "expired");
        }
        assert!(h.pairing.pending().is_empty());
        // The old window's unapproved client went with it.
        assert_eq!(h.client_count(), 0);
        let (cid, _) = h.register("none", CALLBACK).await;
        for _ in 0..3 {
            h.begin(&cid).await;
        }
        assert_eq!(h.pairing.pending().len(), 3);
        assert_eq!(h.authorize(&cid).await.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn the_code_is_never_in_status_json() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let raw = body_text(h.get(&format!("/authorize/status?id={id}")).await).await;
        let code = h.code_for(id).await;
        assert!(!raw.contains(&code));
        assert!(!raw.contains("code="));
        assert!(!raw.contains(CALLBACK) && !raw.contains("claude.ai"));
        let v: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v, json!({ "state": "allowed", "next": format!("/authorize/complete?id={id}") }));
        // After it was collected, still no code anywhere.
        let raw = body_text(h.get(&format!("/authorize/status?id={id}")).await).await;
        assert!(!raw.contains(&code));
    }

    #[tokio::test]
    async fn complete_needs_the_cookie_from_authorize() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        let other = h.begin(&cid).await;
        // Before an answer: nothing to collect, even with the cookie.
        let r = h.complete(id, Some(&h.cookie_of(id))).await;
        assert!(r.headers().get(header::LOCATION).is_none());
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let wrong = h.cookie_of(other);
        for c in [None, Some("nope"), Some(wrong.as_str()), Some("")] {
            let r = h.complete(id, c).await;
            assert_eq!(r.status(), StatusCode::FORBIDDEN, "{c:?}");
            assert!(r.headers().get(header::LOCATION).is_none());
            assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        }
        // The right cookie sent under another request's name does not count either.
        let r = h
            .send(
                http::Request::get(format!("/authorize/complete?id={id}"))
                    .header(header::COOKIE, format!("{COOKIE_PREFIX}{other}={}", h.cookie_of(id)))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await;
        assert!(r.headers().get(header::LOCATION).is_none());
        // The browser that started it gets the code.
        let r = h.complete(id, Some(&h.cookie_of(id))).await;
        assert_eq!(r.status(), StatusCode::FOUND);
        assert!(location_param(&r, "code").is_some());
        assert!(r.headers()[header::SET_COOKIE].to_str().unwrap().contains("Max-Age=0"));
    }

    #[tokio::test]
    async fn complete_redirects_only_once() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let first = h.complete(id, Some(&h.cookie_of(id))).await;
        assert_eq!(first.status(), StatusCode::FOUND);
        let again = h.complete(id, Some(&h.cookie_of(id))).await;
        assert_ne!(again.status(), StatusCode::FOUND);
        assert!(again.headers().get(header::LOCATION).is_none());
        let html = body_text(again).await;
        assert!(!html.contains("code="));
    }

    #[tokio::test]
    async fn a_second_pending_request_is_flagged() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let a = h.begin(&cid).await;
        assert_eq!(h.pairing.pending().iter().map(|p| p.others_pending).collect::<Vec<_>>(), vec![false]);
        h.begin(&cid).await;
        let p = h.pairing.pending();
        assert_eq!(p.len(), 2);
        assert!(p.iter().all(|x| x.others_pending));
        // Back to one waiting: no flag.
        h.pairing.decide(a, Answer::Deny, vec![]).unwrap();
        assert_eq!(h.pairing.pending().iter().map(|p| p.others_pending).collect::<Vec<_>>(), vec![false]);
    }

    #[tokio::test]
    async fn another_clients_code_is_refused_and_not_spent() {
        let h = H::new();
        h.open();
        let (a, _) = h.register("none", CALLBACK).await;
        let (b, _) = h.register("none", CALLBACK).await;
        lock_store(&h.store).approve_remote_client(b.parse().unwrap(), &["read".into()], 0).unwrap();
        let id = h.begin(&a).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec![]).unwrap();
        let code = h.code_for(id).await;
        let (st, v) = h.exchange(&b, None, &code, VERIFIER).await;
        assert_eq!((st, v["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
        // Still good for its own client.
        let (st, v) = h.exchange(&a, None, &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK, "{v}");
    }

    #[tokio::test]
    async fn another_clients_refresh_token_is_refused_and_not_spent() {
        let h = H::new();
        let (cid, secret, v) = h.sign_in().await;
        let refresh = v["refresh_token"].as_str().unwrap().to_string();
        // Another approved client presents it.
        let (other, _) = lock_store(&h.store).insert_remote_client("x", &[CALLBACK.to_string()], "none").unwrap();
        lock_store(&h.store).approve_remote_client(other, &["read".into()], 0).unwrap();
        let (st, v2) = h.refresh(&other.to_string(), None, &refresh).await;
        assert_eq!((st, v2["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid_grant")));
        // Not spent, and the owner is not revoked.
        let (st, v3) = h.refresh(&cid, secret.as_deref(), &refresh).await;
        assert_eq!(st, StatusCode::OK, "{v3}");
    }

    /// Status, headers and body of a refused `/authorize`, for byte comparison.
    async fn snapshot(r: Response) -> (StatusCode, Vec<(String, Vec<u8>)>, Vec<u8>) {
        let status = r.status();
        let mut headers: Vec<(String, Vec<u8>)> =
            r.headers().iter().map(|(k, v)| (k.as_str().to_string(), v.as_bytes().to_vec())).collect();
        headers.sort();
        (status, headers, body_bytes(r).await)
    }

    fn bad_response_type(cid: &str, redirect: &str) -> Vec<(String, String)> {
        [
            ("client_id", cid),
            ("redirect_uri", redirect),
            ("response_type", "token"),
            ("code_challenge", CHALLENGE),
            ("code_challenge_method", "S256"),
            ("state", "st-9"),
        ]
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect()
    }

    async fn authorize_owned(h: &H, pairs: &[(String, String)]) -> Response {
        let borrowed: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        h.authorize_with(&borrowed).await
    }

    #[tokio::test]
    async fn parameter_errors_redirect_only_for_an_approved_client() {
        let h = H::new();
        // claude.ai signs in, so its row is approved.
        let (claude, _, _) = h.sign_in().await;
        h.open();
        // A stranger registers any https redirect URI while the window is open.
        let evil = "https://evil.example/x";
        let (stranger, _) = h.register("none", evil).await;
        let r = authorize_owned(&h, &bad_response_type(&stranger, evil)).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(r.headers().get(header::LOCATION).is_none(), "never redirect for a client not approved");
        assert!(r.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("text/html"));
        assert!(r.headers().get(header::SET_COOKIE).is_none());
        let html = body_text(r).await;
        assert!(!html.contains("evil.example"));
        // The approved client still gets the standard error redirect, to its registered URI.
        let r = authorize_owned(&h, &bad_response_type(&claude, CALLBACK)).await;
        assert_eq!(r.status(), StatusCode::FOUND);
        assert!(r.headers()[header::LOCATION].to_str().unwrap().starts_with(CALLBACK));
        assert_eq!(location_param(&r, "error").as_deref(), Some("unsupported_response_type"));
        assert_eq!(location_param(&r, "state").as_deref(), Some("st-9"));
        assert!(h.pairing.pending().is_empty());
    }

    #[tokio::test]
    async fn an_approved_public_client_cannot_sign_in_again() {
        let h = H::new();
        h.open();
        let (cid, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&cid).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec!["read".into()]).unwrap();
        let code = h.code_for(id).await;
        let (st, v) = h.exchange(&cid, None, &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK, "{v}");
        // In a new window, the approved public client's id is refused: no prompt, no cookie, no code.
        h.open();
        let r = h.authorize(&cid).await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        assert!(r.headers().get(header::LOCATION).is_none());
        assert!(r.headers().get(header::SET_COOKIE).is_none());
        assert!(body_text(r).await.contains(&escape_html(CLIENT_REFUSED)));
        assert!(h.pairing.pending().is_empty(), "nothing reaches the app's prompt");
        // Its existing grant is untouched: the refresh still works.
        let (st, v2) = h.refresh(&cid, None, v["refresh_token"].as_str().unwrap()).await;
        assert_eq!(st, StatusCode::OK, "{v2}");
        // The same app can still connect again as a new client, which shows in Settings.
        let (fresh, _) = h.register("none", CALLBACK).await;
        assert_ne!(fresh, cid);
        h.begin(&fresh).await;
        assert_eq!(h.pairing.pending().len(), 1);
    }

    #[tokio::test]
    async fn claude_signs_in_again_with_its_id_after_its_refresh_token_expires() {
        let h = H::new();
        let (cid, secret, v) = h.sign_in().await;
        let secret = secret.unwrap();
        h.advance(Duration::from_secs(31 * 24 * 3600));
        let (st, _) = h.refresh(&cid, Some(&secret), v["refresh_token"].as_str().unwrap()).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "the refresh token has expired");
        // claude.ai runs /authorize again with the id it already has, in a new window.
        h.open();
        let id = h.begin(&cid).await;
        let p = h.pairing.pending();
        assert_eq!((p.len(), p[0].client_name.as_str()), (1, "Claude"));
        h.pairing.decide(id, h.pairing.right_code(id), vec!["read".into()]).unwrap();
        let code = h.code_for(id).await;
        // Only the holder of the secret can redeem the code.
        let (st, _) = h.exchange(&cid, None, &code, VERIFIER).await;
        assert_eq!(st, StatusCode::UNAUTHORIZED);
        let (st, v2) = h.exchange(&cid, Some(&secret), &code, VERIFIER).await;
        assert_eq!(st, StatusCode::OK, "{v2}");
        assert!(h.access_live(v2["access_token"].as_str().unwrap()));
        assert_eq!(h.client_count(), 1, "no new row");
    }

    #[tokio::test]
    async fn every_client_refusal_page_is_byte_identical() {
        let h = H::new();
        // An approved public client, and a revoked one.
        h.open();
        let (approved_public, _) = h.register("none", CALLBACK).await;
        let id = h.begin(&approved_public).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec!["read".into()]).unwrap();
        h.open();
        let (revoked, _) = h.register("client_secret_post", CALLBACK).await;
        let id = h.begin(&revoked).await;
        h.pairing.decide(id, h.pairing.right_code(id), vec!["read".into()]).unwrap();
        lock_store(&h.store).revoke_mcp_client_token(revoked.parse().unwrap()).unwrap();
        // A pending client in the open window, asked with a wrong return address.
        h.open();
        let (pending, _) = h.register("client_secret_post", CALLBACK).await;
        let wrong_redirect = h
            .authorize_with(&[
                ("client_id", pending.as_str()),
                ("redirect_uri", "https://evil.example/cb"),
                ("response_type", "code"),
                ("code_challenge", CHALLENGE),
                ("code_challenge_method", "S256"),
                ("state", "st-1"),
                ("scope", "read"),
                ("resource", &format!("{ISSUER}/mcp")),
            ])
            .await;
        let unknown = snapshot(h.authorize("999999").await).await;
        let cases = [
            ("wrong redirect", snapshot(wrong_redirect).await),
            ("not a number", snapshot(h.authorize("abc").await).await),
            ("revoked", snapshot(h.authorize(&revoked).await).await),
            ("approved public", snapshot(h.authorize(&approved_public).await).await),
        ];
        assert_eq!(unknown.0, StatusCode::BAD_REQUEST);
        assert!(unknown.1.iter().all(|(k, _)| k != "location" && k != "set-cookie"));
        for (what, got) in cases {
            assert_eq!(got, unknown, "{what} must look exactly like an unknown id");
        }
        assert!(h.pairing.pending().is_empty());
    }
}
