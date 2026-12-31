//! Tests for the remote front door (Task 7). They drive the router with `oneshot`; nothing binds.

use super::*;
use crate::remote::Clock;
use memory::mcp_oauth::NewOauthToken;
use serde_json::Value;
use std::time::Instant;
use tower::ServiceExt;

const HOST: &str = "abcdefghij23.mcp.whimbrelapp.com";
const NOW: i64 = 1_800_000_000_000;
const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

struct FixedClock(Instant);

impl Clock for FixedClock {
    fn now(&self) -> Instant {
        self.0
    }
    fn unix_ms(&self) -> i64 {
        NOW
    }
}

struct NoopLlm;

impl llm::LlmClient for NoopLlm {
    fn complete(&self, _prompt: &str) -> Result<llm::Completion, llm::LlmError> {
        Err(llm::LlmError::NotImplemented("not called in these tests"))
    }
}

struct Door {
    router: axum::Router,
    store: Arc<Mutex<Store>>,
    log: RemoteCallLog,
}

fn door_on(store: Store) -> Door {
    let store = Arc::new(Mutex::new(store));
    let pairing = Arc::new(Pairing::new(Arc::clone(&store), Arc::new(FixedClock(Instant::now()))));
    let log = RemoteCallLog::new();
    let router = build_remote_router(
        Arc::clone(&store),
        Arc::clone(&store),
        Arc::new(NoopLlm),
        pairing,
        HOST.to_string(),
        log.clone(),
    );
    Door { router, store, log }
}

fn door() -> Door {
    door_on(Store::open_in_memory().unwrap())
}

/// An approved remote client with `scopes` and a live access token, through the memory API.
/// Returns its id and `Bearer <token>`.
fn remote_client(store: &Mutex<Store>, name: &str, scopes: &[&str], expires_at_unix_ms: i64) -> (i64, String) {
    let store = store.lock().unwrap();
    let (id, _) = store
        .insert_remote_client(name, &["https://claude.ai/api/mcp/auth_callback".to_string()], "none")
        .unwrap();
    let scopes: Vec<String> = scopes.iter().map(|s| s.to_string()).collect();
    store.approve_remote_client(id, &scopes, NOW - 1_000).unwrap();
    let token = format!("access-{id}-{}", crate::auth::generate_token().plaintext_secret);
    store
        .put_oauth_token(&NewOauthToken {
            token_hash: hash_oauth_secret(&token),
            client_id: id,
            kind: "access".into(),
            family: format!("family-{id}"),
            expires_at_unix_ms,
        })
        .unwrap();
    (id, format!("Bearer {token}"))
}

fn live_client(store: &Mutex<Store>, scopes: &[&str]) -> String {
    remote_client(store, "Claude", scopes, NOW + 3_600_000).1
}

fn post(path: &str) -> http::request::Builder {
    Request::builder()
        .method("POST")
        .uri(path)
        .header(header::HOST, HOST)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
}

fn get(path: &str) -> http::request::Builder {
    Request::builder().method("GET").uri(path).header(header::HOST, HOST)
}

async fn send(router: &axum::Router, req: Request<Body>) -> Response<Body> {
    router.clone().oneshot(req).await.unwrap()
}

async fn json_of(res: Response<Body>) -> Value {
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
    serde_json::from_slice(&bytes).unwrap_or_else(|_| panic!("not JSON: {}", String::from_utf8_lossy(&bytes)))
}

/// The first JSON-RPC response (a message with an `id`) in an SSE body.
async fn sse_json(res: Response<Body>) -> Value {
    use futures::StreamExt;
    let mut stream = res.into_body().into_data_stream();
    let mut buf = String::new();
    while let Some(chunk) = stream.next().await {
        buf.push_str(&String::from_utf8_lossy(&chunk.unwrap()));
        for line in buf.lines() {
            if let Some(data) = line.strip_prefix("data:") {
                if let Ok(v) = serde_json::from_str::<Value>(data.trim()) {
                    if v.get("id").is_some() {
                        return v;
                    }
                }
            }
        }
    }
    panic!("no JSON-RPC response in the stream: {buf}");
}

/// Initializes an MCP session over the remote router; returns its session id.
async fn session(router: &axum::Router, bearer: &str) -> String {
    let res = send(router, post("/mcp").header(header::AUTHORIZATION, bearer).body(Body::from(INIT)).unwrap()).await;
    assert_eq!(res.status(), StatusCode::OK);
    let sid = res.headers().get("mcp-session-id").expect("a session id").to_str().unwrap().to_string();
    let init = sse_json(res).await;
    assert!(init.get("result").is_some(), "{init}");
    let res = send(
        router,
        post("/mcp")
            .header(header::AUTHORIZATION, bearer)
            .header("mcp-session-id", &sid)
            .header("mcp-protocol-version", "2025-06-18")
            .body(Body::from(INITIALIZED))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::ACCEPTED);
    sid
}

async fn call_tool(router: &axum::Router, bearer: &str, sid: &str, tool: &str, arguments: Value) -> Value {
    let body = serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": tool, "arguments": arguments}});
    let res = send(
        router,
        post("/mcp")
            .header(header::AUTHORIZATION, bearer)
            .header("mcp-session-id", sid)
            .header("mcp-protocol-version", "2025-06-18")
            .body(Body::from(body.to_string()))
            .unwrap(),
    )
    .await;
    assert_eq!(res.status(), StatusCode::OK);
    sse_json(res).await
}

fn capture(store: &Mutex<Store>, text: &str, i: i64) {
    store
        .lock()
        .unwrap()
        .insert_capture_item(&memory::NewCaptureItem {
            device_id: "d".into(),
            ts_unix_ms: chrono::Utc::now().timestamp_millis() - 1_000 + i,
            app_bundle_id: "com.apple.Notes".into(),
            window_title: "Notes".into(),
            url: None,
            text: text.into(),
            hash: i,
            source: "ax".into(),
        })
        .unwrap();
}

fn result_text(v: &Value) -> String {
    v.get("result").unwrap_or_else(|| panic!("not a result: {v}")).to_string()
}

// ---- Host ----

#[tokio::test]
async fn a_wrong_host_is_refused() {
    let d = door();
    let bearer = live_client(&d.store, &["read"]);
    for path in ["/mcp", "/token", "/register", "/.well-known/oauth-protected-resource", "/authorize", "/nowhere"] {
        for host in ["other.mcp.whimbrelapp.com", "127.0.0.1:4319", "localhost", "abcdefghij23.mcp.whimbrelapp.com:8443", "abcdefghij23.mcp.whimbrelapp.com.evil.example"] {
            let req = post(path).header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap();
            let mut req = req;
            req.headers_mut().insert(header::HOST, HeaderValue::from_str(host).unwrap());
            let res = send(&d.router, req).await;
            assert_eq!(res.status(), StatusCode::MISDIRECTED_REQUEST, "{path} {host}");
            let v = json_of(res).await;
            assert_eq!(v["jsonrpc"], "2.0", "a JSON-RPC envelope: {v}");
            assert!(v["error"]["message"].is_string(), "{v}");
        }
    }
    // HTTP/2 carries the host in the URI's authority, with no Host header.
    let req = Request::builder().method("POST").uri("https://other.mcp.whimbrelapp.com/mcp").body(Body::from(INIT)).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::MISDIRECTED_REQUEST);
    // A Host and an authority that disagree.
    let req = post(&format!("https://other.mcp.whimbrelapp.com/mcp")).body(Body::from(INIT)).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::MISDIRECTED_REQUEST);
    // Neither.
    let req = Request::builder().method("POST").uri("/mcp").body(Body::from(INIT)).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::MISDIRECTED_REQUEST);

    // This host passes, in any case and with :443; the token check runs next.
    for host in [HOST.to_string(), HOST.to_uppercase(), format!("{HOST}:443")] {
        let mut req = post("/mcp").body(Body::from(INIT)).unwrap();
        req.headers_mut().insert(header::HOST, HeaderValue::from_str(&host).unwrap());
        assert_eq!(send(&d.router, req).await.status(), StatusCode::UNAUTHORIZED, "{host}");
    }
    let req = Request::builder()
        .method("POST")
        .uri(format!("https://{HOST}/mcp"))
        .header(header::AUTHORIZATION, bearer.as_str())
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::ACCEPT, "application/json, text/event-stream")
        .body(Body::from(INIT))
        .unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::OK, "HTTP/2 style, this host");
}

#[tokio::test]
async fn a_wrong_host_never_touches_the_store() {
    let d = door();
    let poison = Arc::clone(&d.store);
    let _ = std::thread::spawn(move || {
        let _guard = poison.lock().unwrap();
        panic!("poisoning the store for this test");
    })
    .join();
    let mut req = post("/mcp").header(header::AUTHORIZATION, "Bearer anything").body(Body::from(INIT)).unwrap();
    req.headers_mut().insert(header::HOST, HeaderValue::from_static("other.mcp.whimbrelapp.com"));
    assert_eq!(send(&d.router, req).await.status(), StatusCode::MISDIRECTED_REQUEST, "421, not the 500 a store read gives");
}

// ---- Origin ----

#[tokio::test]
async fn an_origin_on_mcp_is_refused_unless_allowed() {
    let d = door();
    let bearer = live_client(&d.store, &["read"]);
    for origin in ["https://claude.ai", "https://evil.example", "null", &format!("https://{HOST}")] {
        let req = post("/mcp").header(header::ORIGIN, origin).header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap();
        let res = send(&d.router, req).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{origin}");
        let v = json_of(res).await;
        assert_eq!(v["jsonrpc"], "2.0");
        assert!(v["error"]["message"].as_str().unwrap().contains("web page"), "{v}");
        assert!(!v.to_string().contains("only accepts local apps"), "not the local copy: {v}");
    }
    for path in ["/.well-known/oauth-protected-resource", "/.well-known/oauth-authorization-server", "/.well-known/oauth-protected-resource/mcp"] {
        let res = send(&d.router, get(path).header(header::ORIGIN, "https://evil.example").body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
        let res = send(&d.router, get(path).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), StatusCode::OK, "{path} with no Origin");
    }
    // The browser-opened sign-in pages take navigation requests: an Origin changes nothing there
    // (with no pairing window open, `/authorize` itself answers 403 either way).
    for path in ["/authorize", "/authorize/status?id=1", "/authorize/poll.js"] {
        let bare = send(&d.router, get(path).body(Body::empty()).unwrap()).await;
        let res = send(&d.router, get(path).header(header::ORIGIN, format!("https://{HOST}")).body(Body::empty()).unwrap()).await;
        assert_eq!(res.status(), bare.status(), "{path}");
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("web page"), "{path}: not the front door's refusal");
    }
}

#[tokio::test]
async fn an_origin_on_token_gets_rfc6749_json() {
    let d = door();
    for path in ["/token", "/register"] {
        let req = post(path)
            .header(header::ORIGIN, "https://evil.example")
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(Body::from("grant_type=authorization_code"))
            .unwrap();
        let res = send(&d.router, req).await;
        assert_eq!(res.status(), StatusCode::FORBIDDEN, "{path}");
        assert_eq!(res.headers()[header::CONTENT_TYPE], "application/json");
        let v = json_of(res).await;
        assert_eq!(v["error"], "invalid_request", "{path}: {v}");
        assert!(v.get("jsonrpc").is_none(), "not a JSON-RPC envelope: {v}");
        assert!(!v.to_string().contains("local apps"), "not the local copy: {v}");
    }
}

// ---- tokens ----

#[tokio::test]
async fn a_401_points_at_the_resource_metadata() {
    let d = door();
    let (_, expired) = remote_client(&d.store, "Old", &["read"], NOW - 1);
    let expected = format!("Bearer resource_metadata=\"https://{HOST}/.well-known/oauth-protected-resource\"");
    for auth in [None, Some("Bearer not-a-token"), Some("Basic abc"), Some(expired.as_str()), Some("Bearer ")] {
        let mut req = post("/mcp");
        if let Some(a) = auth {
            req = req.header(header::AUTHORIZATION, a);
        }
        let res = send(&d.router, req.body(Body::from(INIT)).unwrap()).await;
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{auth:?}");
        assert_eq!(res.headers()[header::WWW_AUTHENTICATE], expected.as_str(), "{auth:?}");
        let v = json_of(res).await;
        assert_eq!(v["jsonrpc"], "2.0");
        assert!(!v.to_string().contains("MCP Clients"), "not the local hint: {v}");
    }
    // The metadata it points at is served at this address.
    let v = json_of(send(&d.router, get("/.well-known/oauth-protected-resource").body(Body::empty()).unwrap()).await).await;
    assert_eq!(v["resource"], format!("https://{HOST}/mcp"));
    assert_eq!(v["authorization_servers"][0], format!("https://{HOST}"));
}

#[tokio::test]
async fn a_local_kmcp_token_does_not_work_remotely() {
    let d = door();
    let bearer = {
        let store = d.store.lock().unwrap();
        let generated = crate::auth::generate_token();
        let id = store
            .insert_mcp_client_token(&memory::NewMcpClientToken {
                name: "Claude Code".into(),
                token_hash: generated.hash,
                token_salt: generated.salt,
                scopes: vec!["memory".into(), "meetings".into(), "transcripts".into()],
            })
            .unwrap();
        format!("Bearer kmcp_{id}.{}", generated.plaintext_secret)
    };
    let res = send(&d.router, post("/mcp").header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap()).await;
    assert_eq!(res.status(), StatusCode::UNAUTHORIZED);
    assert!(res.headers().contains_key(header::WWW_AUTHENTICATE));
    // The same token still works locally.
    let local = crate::build_router(Arc::clone(&d.store), Arc::new(NoopLlm));
    let req = post("/mcp").header(header::HOST, "127.0.0.1:4319").header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap();
    let mut req = req;
    req.headers_mut().insert(header::HOST, HeaderValue::from_static("127.0.0.1:4319"));
    assert_eq!(send(&local, req).await.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_remote_access_token_does_not_work_locally() {
    let d = door();
    let (id, bearer) = remote_client(&d.store, "Claude", &["read"], NOW + 3_600_000);
    let token = bearer.strip_prefix("Bearer ").unwrap();
    // It works remotely...
    assert_eq!(send(&d.router, post("/mcp").header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap()).await.status(), StatusCode::OK);
    // ...and not at the local door: neither as sent, nor dressed as a kmcp_ token of its client.
    let local = crate::build_router(Arc::clone(&d.store), Arc::new(NoopLlm));
    for attempt in [bearer.clone(), format!("Bearer kmcp_{id}.{token}")] {
        let mut req = post("/mcp").header(header::AUTHORIZATION, attempt.as_str()).body(Body::from(INIT)).unwrap();
        req.headers_mut().insert(header::HOST, HeaderValue::from_static("127.0.0.1:4319"));
        assert_eq!(send(&local, req).await.status(), StatusCode::UNAUTHORIZED, "{attempt}");
    }
}

// ---- tools ----

#[tokio::test]
async fn a_remote_client_can_search_memory_with_read_scope() {
    let d = door();
    capture(&d.store, "giraffe pricing notes", 0);
    let bearer = live_client(&d.store, &["read"]);
    let sid = session(&d.router, &bearer).await;
    let out = call_tool(&d.router, &bearer, &sid, "search_memory", serde_json::json!({"query": "pricing"})).await;
    assert!(result_text(&out).contains("giraffe"), "{out}");
    // A client with no stored scope reaches no tool.
    let none = live_client(&d.store, &[]);
    let sid = session(&d.router, &none).await;
    let out = call_tool(&d.router, &none, &sid, "search_memory", serde_json::json!({"query": "pricing"})).await;
    assert!(out.get("error").is_some(), "{out}");
    assert!(out.to_string().contains("not authorized for scope"), "{out}");
}

/// The relay serves the local door's tools: the note ones exist only while the switch is on (run with
/// `WHIMBREL_NOTES=1` for that side), under the `read` scope.
#[tokio::test]
async fn a_remote_client_reads_notes_only_while_the_switch_is_on() {
    let d = door();
    d.store.lock().unwrap().create_note("Walrus list\nwalrus pricing ideas", "d", 1_000).unwrap();
    let bearer = live_client(&d.store, &["read"]);
    let sid = session(&d.router, &bearer).await;
    let listed = call_tool(&d.router, &bearer, &sid, "list_notes", serde_json::json!({})).await;
    let found = call_tool(&d.router, &bearer, &sid, "search_memory", serde_json::json!({"query": "walrus"})).await;
    if memory::notes::notes_enabled() {
        assert!(result_text(&listed).contains("Walrus list"), "{listed}");
        assert!(result_text(&found).contains("walrus pricing ideas"), "{found}");
    } else {
        assert!(listed.get("error").is_some(), "{listed}");
        assert!(!found.to_string().contains("walrus pricing ideas"), "{found}");
    }
}

#[tokio::test]
async fn an_excluded_client_is_excluded_remotely_too() {
    let d = door();
    {
        let store = d.store.lock().unwrap();
        let acme = store.create_seed_topic("Acme", &[], None).unwrap();
        store
            .set_client_control(&acme.key, &memory::topics::client_controls::ClientControl { exclude_hosted: true, keep_months: None })
            .unwrap();
    }
    capture(&d.store, "Notes on the Acme pricing renewal", 0);
    capture(&d.store, "giraffe pricing notes", 1);
    let bearer = live_client(&d.store, &["read"]);
    let sid = session(&d.router, &bearer).await;
    let out = call_tool(&d.router, &bearer, &sid, "search_memory", serde_json::json!({"query": "pricing"})).await;
    let text = result_text(&out);
    assert!(text.contains("giraffe"), "{out}");
    assert!(!text.to_lowercase().contains("acme"), "an excluded client's material: {out}");
}

#[tokio::test]
async fn the_body_and_in_flight_limits_apply() {
    let d = door();
    let reader = live_client(&d.store, &["read"]);
    // A declared body over 16 MiB: 413 before the token is read.
    let req = post("/mcp").header(header::CONTENT_LENGTH, (crate::origin::MAX_REQUEST_BODY_BYTES + 1).to_string()).body(Body::empty()).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // A read client's streamed 5 MiB tools/call: held to 4 MiB.
    let big = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"search_memory","arguments":{{"query":"{}"}}}}}}"#,
        "x".repeat(5 * 1024 * 1024)
    );
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = big.into_bytes().chunks(64 * 1024).map(|c| Ok(c.to_vec())).collect();
    let req = post("/mcp").header(header::AUTHORIZATION, reader.as_str()).body(Body::from_stream(futures::stream::iter(chunks))).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::PAYLOAD_TOO_LARGE);
    // A stored `write` scope grants nothing remotely in phase 1, so the write token limits never
    // apply: such a client is a read client, held to 4 MiB and never to the in-flight places.
    let stored_writer = live_client(&d.store, &["read", "write"]);
    let chunks: Vec<Result<Vec<u8>, std::io::Error>> = format!(
        r#"{{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{{"name":"add_items","arguments":{{"items":"{}"}}}}}}"#,
        "x".repeat(5 * 1024 * 1024)
    )
    .into_bytes()
    .chunks(64 * 1024)
    .map(|c| Ok(c.to_vec()))
    .collect();
    let req = post("/mcp").header(header::AUTHORIZATION, stored_writer.as_str()).body(Body::from_stream(futures::stream::iter(chunks))).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::PAYLOAD_TOO_LARGE, "a stored write scope does not lift the 4 MiB cap");
    let init = || post("/mcp").header(header::AUTHORIZATION, stored_writer.as_str()).body(Body::from(INIT)).unwrap();
    let held: Vec<Response<Body>> = futures::future::join_all((0..crate::limits::IN_FLIGHT_PER_WRITE_TOKEN + 1).map(|_| send(&d.router, init()))).await;
    assert!(held.iter().all(|r| r.status() == StatusCode::OK), "no in-flight limit for a client with no write tool scope");
    drop(held);
}

#[tokio::test]
async fn remote_calls_are_logged_without_arguments() {
    let d = door();
    capture(&d.store, "giraffe pricing notes", 0);
    let bearer = live_client(&d.store, &["read"]);
    let sid = session(&d.router, &bearer).await;
    assert!(d.log.recent().is_empty(), "initialize is not a tool call");
    let out = call_tool(&d.router, &bearer, &sid, "search_memory", serde_json::json!({"query": "pricing quokkasecret"})).await;
    assert!(out.get("result").is_some(), "{out}");
    // A failed call is not logged.
    let out = call_tool(&d.router, &bearer, &sid, "no_such_tool", serde_json::json!({"query": "quokkasecret"})).await;
    assert!(out.get("error").is_some(), "{out}");
    let recent = d.log.recent();
    assert_eq!(recent.len(), 1, "{recent:?}");
    assert_eq!(recent[0].client_name, "Claude");
    assert_eq!(recent[0].tool, "search_memory");
    assert!(recent[0].at_unix_ms > 0);
    assert!(!format!("{recent:?}").contains("quokkasecret"), "no arguments kept: {recent:?}");
}

#[test]
fn read_grants_the_read_tools_and_never_google_data() {
    assert_eq!(tool_scopes(&["read".into()]), vec!["memory", "meetings", "transcripts"]);
    assert_eq!(tool_scopes(&["read".into(), "write".into(), "read".into()]), vec!["memory", "meetings", "transcripts"]);
    assert!(tool_scopes(&["google_data".into(), "memory".into(), "admin".into()]).is_empty());
}

#[test]
fn write_is_not_granted_remotely() {
    assert!(tool_scopes(&["write".into()]).is_empty(), "a stored write scope grants nothing remotely in phase 1");
    assert!(!tool_scopes(&["read".into(), "write".into()]).iter().any(|s| s == "write"));
}

#[tokio::test]
async fn a_second_host_header_gets_400() {
    let d = door();
    let bearer = live_client(&d.store, &["read"]);
    for second in [HOST, "evil.example"] {
        let mut req = post("/mcp").header(header::AUTHORIZATION, bearer.as_str()).body(Body::from(INIT)).unwrap();
        req.headers_mut().append(header::HOST, HeaderValue::from_str(second).unwrap());
        assert_eq!(req.headers().get_all(header::HOST).iter().count(), 2);
        assert_eq!(send(&d.router, req).await.status(), StatusCode::BAD_REQUEST, "second Host {second}");
    }
    let req = get("/.well-known/oauth-protected-resource").header(header::HOST, HOST).body(Body::empty()).unwrap();
    assert_eq!(send(&d.router, req).await.status(), StatusCode::BAD_REQUEST);
}
