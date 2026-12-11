//! Real logic for the `mcp-host` subsystem (docs/04-architecture.md): spawns
//! a stdio MCP server, lists its tools, and calls one. Wraps the official
//! Rust MCP SDK, `rmcp`. `rmcp` is async (built on `tokio`); every function
//! here is a synchronous, blocking call over one lazily-initialized, global
//! `tokio::runtime::Runtime` (one per process, not one per call — a spawned
//! child process's stdio I/O runs as background async tasks that must keep
//! running between calls, so a fresh runtime per call would break that) —
//! the same "own the async, expose sync at the boundary" pattern `core/ffi`
//! already uses elsewhere.
//!
//! This crate never touches the Keychain or OAuth internals — every
//! function receives an already-valid credential (e.g. an access token) as
//! a plain string argument where a connector needs one, exactly like every
//! other FFI-adjacent function in this workspace receives already-resolved
//! inputs (a device public key, a whisper model path) rather than reaching
//! into platform-specific storage itself.
//!
//! Token refresh note: a connector's credentials (e.g. an OAuth access
//! token) are injected via `env` at `connect()` time and cannot be
//! updated on an already-running child process. If a call fails because
//! a token expired mid-session, the caller must `disconnect()` and
//! `connect()` again with a fresh token — retrying `call_tool` alone on
//! the same connector id will keep using the stale token.
//!
//! A connector that advertises the `whimbrel/perCallToken` experimental capability (see
//! `has_capability`) instead takes a token with each call, in the request's `_meta`
//! (`call_tool_timeout_with_meta`), so one child can serve several accounts. The meta is
//! sent on the child's stdin only, never on its command line, and nothing here logs it.

use std::collections::HashMap;
use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use rmcp::model::{CallToolRequestParams, RequestMetaObject};
use rmcp::service::{RoleClient, RunningService};
use rmcp::transport::TokioChildProcess;
use rmcp::ServiceExt;
use tokio::process::Command;
use tokio::runtime::Runtime;

pub type ConnectorId = u64;

#[derive(Debug)]
pub enum McpHostError {
    Spawn(String),
    ProtocolError(String),
    ToolError(String),
    UnknownConnector,
    MalformedArguments(String),
    MalformedToolResult(String),
    /// A bounded call did not finish in time. The connector may be hung: drop it with `kill`.
    TimedOut(String),
}

impl fmt::Display for McpHostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            McpHostError::Spawn(msg) => write!(f, "failed to spawn MCP server: {msg}"),
            McpHostError::ProtocolError(msg) => write!(f, "MCP protocol error: {msg}"),
            McpHostError::ToolError(msg) => write!(f, "tool call failed: {msg}"),
            McpHostError::UnknownConnector => write!(f, "unknown connector id"),
            McpHostError::MalformedArguments(msg) => {
                write!(f, "malformed tool arguments JSON: {msg}")
            }
            McpHostError::MalformedToolResult(msg) => write!(f, "malformed tool result: {msg}"),
            McpHostError::TimedOut(what) => write!(f, "timed out: {what}"),
        }
    }
}

impl std::error::Error for McpHostError {}

pub struct ToolInfo {
    pub name: String,
    pub description: Option<String>,
}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("failed to create tokio runtime"))
}

/// A registry of live MCP connectors. `core/ffi` holds one instance of this
/// behind an opaque handle, the same shape as `memory::StoreHandle`.
pub struct McpHost {
    connectors: Mutex<HashMap<ConnectorId, RunningService<RoleClient, ()>>>,
    next_id: AtomicU64,
    on_spawn: Option<SpawnHook>,
}

/// Called with each connector child's process id as soon as it is spawned, before the handshake.
/// The Windows app puts the child in a kill-on-close job here, so a connector can't outlive the
/// app that started it, even when the app crashes or is killed.
pub type SpawnHook = Box<dyn Fn(u32) + Send + Sync>;

impl Default for McpHost {
    fn default() -> Self {
        Self::new()
    }
}

/// Windows only: keep a connector's console window from flashing. Every connector is a
/// Node script, and a GUI shell spawning one without this shows a console for each call —
/// several times a minute once calendar and mail polling run (M3.3 Task 7).
#[cfg(windows)]
fn hide_console(cmd: &mut Command) {
    /// `CREATE_NO_WINDOW`, from `windows-sys`' `Win32::System::Threading`. Spelled out
    /// rather than pulled in as a dependency for one constant.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    cmd.creation_flags(CREATE_NO_WINDOW);
}

#[cfg(not(windows))]
fn hide_console(_cmd: &mut Command) {}


/// One tool call on a connector's peer: arguments in, the first text content out.
async fn call_on_peer(
    peer: &rmcp::service::Peer<RoleClient>,
    tool_name: &str,
    arguments: serde_json::Map<String, serde_json::Value>,
    meta: Option<RequestMetaObject>,
) -> Result<String, McpHostError> {
    let mut params = CallToolRequestParams::new(tool_name.to_string()).with_arguments(arguments);
    if let Some(meta) = meta {
        params.meta = Some(meta);
    }
    let result = peer
        .call_tool(params)
        .await
        .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;

    if result.is_error == Some(true) {
        let message = result
            .content
            .iter()
            .find_map(|c| c.as_text().map(|t| t.text.clone()))
            .unwrap_or_else(|| "tool returned an error with no text content".to_string());
        return Err(McpHostError::ToolError(message));
    }

    result
        .content
        .iter()
        .find_map(|c| c.as_text().map(|t| t.text.clone()))
        .ok_or_else(|| McpHostError::MalformedToolResult("tool result had no text content".to_string()))
}

impl McpHost {
    pub fn new() -> Self {
        McpHost {
            connectors: Mutex::new(HashMap::new()),
            next_id: AtomicU64::new(1),
            on_spawn: None,
        }
    }

    /// A host that calls `hook` with each child's process id right after spawning it.
    pub fn with_spawn_hook(hook: SpawnHook) -> Self {
        McpHost { on_spawn: Some(hook), ..Self::new() }
    }

    fn spawned(&self, transport: &TokioChildProcess) {
        if let (Some(hook), Some(pid)) = (&self.on_spawn, transport.id()) {
            hook(pid);
        }
    }

    /// Spawns `command` with `args` and `env`, performs the MCP `initialize`
    /// handshake over stdio, and returns an id for later `list_tools`/
    /// `call_tool`/`disconnect` calls.
    pub fn connect(
        &self,
        command: &str,
        args: &[String],
        env: &[(String, String)],
    ) -> Result<ConnectorId, McpHostError> {
        runtime().block_on(async {
            let mut cmd = Command::new(command);
            cmd.args(args);
            for (key, value) in env {
                cmd.env(key, value);
            }
            hide_console(&mut cmd);
            let transport =
                TokioChildProcess::new(cmd).map_err(|e| McpHostError::Spawn(e.to_string()))?;
            self.spawned(&transport);
            let service =
                ().serve(transport)
                    .await
                    .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;

            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            self.connectors.lock().unwrap().insert(id, service);
            Ok(id)
        })
    }

    /// Lists the tools the connector at `id` exposes.
    pub fn list_tools(&self, id: ConnectorId) -> Result<Vec<ToolInfo>, McpHostError> {
        let peer = {
            let connectors = self.connectors.lock().unwrap();
            let service = connectors.get(&id).ok_or(McpHostError::UnknownConnector)?;
            service.peer().clone()
        };
        runtime().block_on(async {
            let result = peer
                .list_tools(None)
                .await
                .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;
            Ok(result
                .tools
                .into_iter()
                .map(|t| ToolInfo {
                    name: t.name.to_string(),
                    description: t.description.map(|d| d.to_string()),
                })
                .collect())
        })
    }

    /// Calls `tool_name` on the connector at `id` with `arguments_json` (a
    /// JSON object string), returning the tool's text content as a JSON
    /// string. Returns `Err` both for transport/protocol failures and for a
    /// tool-level failure (`CallToolResult.is_error == Some(true)`) — the
    /// underlying MCP protocol distinguishes these, but this crate's public
    /// API deliberately does not, matching `core/ffi`'s existing
    /// null-on-any-failure convention one layer up.
    pub fn call_tool(
        &self,
        id: ConnectorId,
        tool_name: &str,
        arguments_json: &str,
    ) -> Result<String, McpHostError> {
        let arguments: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(arguments_json)
                .map_err(|e| McpHostError::MalformedArguments(e.to_string()))?;

        let peer = {
            let connectors = self.connectors.lock().unwrap();
            let service = connectors.get(&id).ok_or(McpHostError::UnknownConnector)?;
            service.peer().clone()
        };

        runtime().block_on(call_on_peer(&peer, tool_name, arguments, None))
    }

    /// Like `connect` then `list_tools`, but bounded: the spawn, the handshake and the tool list
    /// together must finish within `timeout`, or the child is killed and `TimedOut` returned. For a
    /// connector kept running between calls, where a child that never answers must not wedge the caller.
    pub fn connect_checked(
        &self,
        command: &str,
        args: &[String],
        env: &[(String, String)],
        timeout: Duration,
    ) -> Result<(ConnectorId, Vec<String>), McpHostError> {
        runtime().block_on(async {
            let started = async {
                let mut cmd = Command::new(command);
                cmd.args(args);
                for (key, value) in env {
                    cmd.env(key, value);
                }
                hide_console(&mut cmd);
                let transport =
                    TokioChildProcess::new(cmd).map_err(|e| McpHostError::Spawn(e.to_string()))?;
                self.spawned(&transport);
                let service =
                    ().serve(transport)
                        .await
                        .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;
                let tools = service
                    .peer()
                    .list_tools(None)
                    .await
                    .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;
                Ok::<_, McpHostError>((service, tools.tools.into_iter().map(|t| t.name.to_string()).collect::<Vec<_>>()))
            };
            // On timeout the future (and the child it owns) is dropped, which kills the process.
            let (service, names) = tokio::time::timeout(timeout, started)
                .await
                .map_err(|_| McpHostError::TimedOut("the connector did not start in time".to_string()))??;
            let id = self.next_id.fetch_add(1, Ordering::SeqCst);
            self.connectors.lock().unwrap().insert(id, service);
            Ok((id, names))
        })
    }

    /// `call_tool`, but giving up after `timeout` with `TimedOut`. The call is abandoned, not
    /// cancelled in the child: the caller should `kill` the connector, since it may be hung.
    pub fn call_tool_timeout(
        &self,
        id: ConnectorId,
        tool_name: &str,
        arguments_json: &str,
        timeout: Duration,
    ) -> Result<String, McpHostError> {
        let arguments: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(arguments_json)
                .map_err(|e| McpHostError::MalformedArguments(e.to_string()))?;
        let peer = {
            let connectors = self.connectors.lock().unwrap();
            let service = connectors.get(&id).ok_or(McpHostError::UnknownConnector)?;
            service.peer().clone()
        };
        runtime().block_on(async {
            tokio::time::timeout(timeout, call_on_peer(&peer, tool_name, arguments, None))
                .await
                .map_err(|_| McpHostError::TimedOut(format!("{tool_name} did not answer in time")))?
        })
    }

    /// `call_tool_timeout` with request `_meta` (a JSON object), for a connector that takes its
    /// credential per call. Several calls may be in flight on one connector at once: requests are
    /// matched to answers by id.
    pub fn call_tool_timeout_with_meta(
        &self,
        id: ConnectorId,
        tool_name: &str,
        arguments_json: &str,
        meta: serde_json::Map<String, serde_json::Value>,
        timeout: Duration,
    ) -> Result<String, McpHostError> {
        let arguments: serde_json::Map<String, serde_json::Value> =
            serde_json::from_str(arguments_json)
                .map_err(|e| McpHostError::MalformedArguments(e.to_string()))?;
        // The meta carries a credential: a failure to read it never quotes it.
        let meta: RequestMetaObject = serde_json::from_value(serde_json::Value::Object(meta))
            .map_err(|_| McpHostError::MalformedArguments("request meta is not an object".to_string()))?;
        let peer = {
            let connectors = self.connectors.lock().unwrap();
            let service = connectors.get(&id).ok_or(McpHostError::UnknownConnector)?;
            service.peer().clone()
        };
        runtime().block_on(async {
            tokio::time::timeout(timeout, call_on_peer(&peer, tool_name, arguments, Some(meta)))
                .await
                .map_err(|_| McpHostError::TimedOut(format!("{tool_name} did not answer in time")))?
        })
    }

    /// Whether the connector at `id` advertised `name` among its experimental capabilities when it
    /// started (false for an unknown id).
    pub fn has_capability(&self, id: ConnectorId, name: &str) -> bool {
        let connectors = self.connectors.lock().unwrap();
        connectors
            .get(&id)
            .and_then(|service| service.peer().peer_info())
            .and_then(|info| info.capabilities.experimental.as_ref().map(|e| e.contains_key(name)))
            .unwrap_or(false)
    }

    /// Drops the connector at `id` without waiting for it to say goodbye; dropping the service
    /// cancels it and kills the child process. For a connector that is hung or already dead.
    pub fn kill(&self, id: ConnectorId) {
        let service = self.connectors.lock().unwrap().remove(&id);
        drop(service);
    }

    /// Disconnects every connector, each bounded by `per_connector`, killing any that does not
    /// close in time. For exit.
    pub fn disconnect_all(&self, per_connector: Duration) {
        let all: Vec<_> = self.connectors.lock().unwrap().drain().map(|(_, s)| s).collect();
        runtime().block_on(async {
            for service in all {
                let _ = tokio::time::timeout(per_connector, service.cancel()).await;
            }
        });
    }

    /// Disconnects the connector at `id`, killing its child process.
    pub fn disconnect(&self, id: ConnectorId) -> Result<(), McpHostError> {
        let service = self
            .connectors
            .lock()
            .unwrap()
            .remove(&id)
            .ok_or(McpHostError::UnknownConnector)?;
        runtime().block_on(async {
            service
                .cancel()
                .await
                .map_err(|e| McpHostError::ProtocolError(e.to_string()))?;
            Ok(())
        })
    }
}
