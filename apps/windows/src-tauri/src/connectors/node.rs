//! Finding Node and the connector scripts (M3.3 Decision 8, M3.4 Task 6).
//!
//! An installed Whimbrel carries its own `node\node.exe` and `connectors\<name>\` beside
//! its executable, so connecting Calendar or Gmail needs nothing else on the PC. Those are
//! used first. A development build has neither, and falls back to the `node` on `PATH` and
//! the scripts `prepare-connectors.ps1` stages under `%LOCALAPPDATA%\Whimbrel\data\connectors\`.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use mcp_host::{ConnectorId, McpHost, McpHostError};

use crate::error::CommandError;
use crate::l10n::tr;

use super::pool::{Backend, CallError, Config, Pool, PoolError};

/// The connector's directory name and the environment variable it reads its token from.
pub const GOOGLE_CALENDAR: (&str, &str) = ("google-calendar", "GOOGLE_CALENDAR_ACCESS_TOKEN");
/// Gmail's connector directory and the variable it reads its token from (the plan names the same pair).
pub const GMAIL: (&str, &str) = ("gmail", "GMAIL_ACCESS_TOKEN");

/// Why a connector can't run, in words the Settings card can show.
pub fn missing_node() -> CommandError {
    CommandError::not_configured(tr("Node.js wasn't found, so the Google connectors can't run (calendar syncing, sending approved emails). Whimbrel ships with it, so reinstall Whimbrel; if you build it from source, install Node LTS and restart.", &[]))
}

/// The script that stages the connectors in a source build (named in the "not installed" lines).
pub const PREPARE_SCRIPT: &str = "apps\\windows\\scripts\\prepare-connectors.ps1";

fn missing_script(path: &Path) -> CommandError {
    CommandError::not_configured(tr(
        "The connector isn't installed at {path}. Reinstall Whimbrel, or if you build it from source run {script}.",
        &[("path", &path.display().to_string()), ("script", PREPARE_SCRIPT)],
    ))
}

/// The folder Whimbrel's executable is in, where an install puts `node\` and `connectors\`.
fn app_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(Path::to_path_buf)
}

/// The Node that ships with Whimbrel, if this is an install that has it.
pub fn bundled_node(app_dir: &Path) -> Option<PathBuf> {
    let path = app_dir.join("node").join("node.exe");
    path.is_file().then_some(path)
}

/// Which `node.exe` to run: the one beside the app first, then (development) the one on `PATH`.
/// `on_path` is only asked when the bundled copy is absent.
pub fn resolve_node(app_dir: Option<&Path>, on_path: impl FnOnce() -> Option<PathBuf>) -> Option<PathBuf> {
    app_dir.and_then(bundled_node).or_else(on_path)
}

fn node_on_path() -> Option<PathBuf> {
    let output = std::process::Command::new("where").arg("node.exe").output().ok()?;
    let first = String::from_utf8_lossy(&output.stdout).lines().next()?.trim().to_string();
    let path = PathBuf::from(first);
    path.is_file().then_some(path)
}

/// The Node to run, cached: the `PATH` lookup runs a process, and polling asks often.
pub fn node_path() -> Option<&'static Path> {
    static NODE: OnceLock<Option<PathBuf>> = OnceLock::new();
    NODE.get_or_init(|| resolve_node(app_dir().as_deref(), node_on_path)).as_deref()
}

/// Where the staged (development) connectors live.
pub fn connectors_dir(root: &Path) -> PathBuf {
    root.join("connectors")
}

fn entry(dir: &Path, connector: &str) -> PathBuf {
    dir.join(connector).join("dist").join("index.js")
}

/// The script to run for a connector: the copy beside the app first, then the one the
/// development script staged under `root`. Or why neither exists.
pub fn resolve_script(app_dir: Option<&Path>, root: &Path, connector: &str) -> Result<PathBuf, CommandError> {
    if let Some(app_dir) = app_dir {
        let bundled = entry(&app_dir.join("connectors"), connector);
        if bundled.is_file() {
            return Ok(bundled);
        }
    }
    let staged = entry(&connectors_dir(root), connector);
    if staged.is_file() {
        return Ok(staged);
    }
    Err(missing_script(&staged))
}

/// The script to run for a connector, or why it can't be run.
pub fn script(root: &Path, connector: &str) -> Result<PathBuf, CommandError> {
    resolve_script(app_dir().as_deref(), root, connector)
}

/// Whether a connector can run at all right now (Node present, script staged).
pub fn ready(root: &Path, connector: &str) -> Result<(), CommandError> {
    node_path().ok_or_else(missing_node)?;
    script(root, connector).map(|_| ())
}

/// How long a child gets to start and answer `tools/list`, and to answer one call. A child that
/// takes longer is hung: it is killed and the next poll starts a new one.
const START_WITHIN: Duration = Duration::from_secs(30);
const CALL_WITHIN: Duration = Duration::from_secs(120);

/// The connector's capability for taking each call's token in the request's `_meta`
/// (`mcp-servers/*/src/token.ts`), and the key the token goes under.
const PER_CALL_TOKEN_CAPABILITY: &str = "whimbrel/perCallToken";
const TOKEN_META_KEY: &str = "whimbrel/accessToken";

/// The request `_meta` that carries one call's token. Sent on the child's stdin only, never on its
/// command line or in the tool's arguments, and never logged.
fn token_meta(token: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut meta = serde_json::Map::new();
    meta.insert(TOKEN_META_KEY.to_string(), serde_json::Value::String(token.to_string()));
    meta
}

/// The real children: one `node <script>` per connector, shared by every account, through
/// `core/mcp-host`. Each call carries its account's token.
struct NodeBackend {
    host: McpHost,
    root: OnceLock<PathBuf>,
}

impl Backend for NodeBackend {
    type Id = ConnectorId;

    fn connect(&self, connector: &str) -> Result<(ConnectorId, Vec<String>), String> {
        [GOOGLE_CALENDAR, GMAIL].into_iter().find(|(name, _)| *name == connector).ok_or("unknown connector")?;
        let node = node_path().ok_or_else(|| missing_node().to_string())?;
        let root = self.root.get().ok_or("connector folder unknown")?;
        let script = script(root, connector).map_err(|e| e.to_string())?;
        // No token in the environment: the child serves every account, each call bringing its own.
        let (id, tools) = self
            .host
            .connect_checked(&node.to_string_lossy(), &[script.to_string_lossy().into_owned()], &[], START_WITHIN)
            .map_err(|e| e.to_string())?;
        if !self.host.has_capability(id, PER_CALL_TOKEN_CAPABILITY) {
            // A connector staged before this change (development builds only: an install ships both).
            self.host.kill(id);
            return Err(format!("it is out of date (no per-call token); run {PREPARE_SCRIPT}"));
        }
        tracing::info!(connector, "started a connector process for every account (kept for the next polls)");
        Ok((id, tools))
    }

    fn call(&self, id: ConnectorId, tool: &str, args_json: &str, token: &str) -> Result<String, CallError> {
        self.host.call_tool_timeout_with_meta(id, tool, args_json, token_meta(token), CALL_WITHIN).map_err(|e| match e {
            // The connector answered, with an error or something unusable: the child itself is fine.
            e @ (McpHostError::ToolError(_) | McpHostError::MalformedArguments(_) | McpHostError::MalformedToolResult(_)) => CallError::Tool(e.to_string()),
            // Dead pipe, protocol failure, no answer in time: the child goes.
            other => CallError::Transport(other.to_string()),
        })
    }

    fn kill(&self, id: ConnectorId) {
        self.host.kill(id);
    }

    fn kill_all(&self) {
        self.host.disconnect_all(Duration::from_secs(2));
    }
}

static POOL: OnceLock<Pool<NodeBackend>> = OnceLock::new();

/// The connectors' host. Each child goes into a kill-on-close job as soon as it is spawned, so it
/// ends with this process however this process ends. Without it, a child of a Whimbrel that
/// crashed or was killed kept running and held the bundled node.exe, and the next update failed
/// with "Error opening file for writing" (0.9.95). The job lives as long as the process: its
/// only handle closes when the process ends, and Windows then stops every child in it.
fn host() -> McpHost {
    let job = match crate::job::KillOnCloseJob::new() {
        Ok(job) => job,
        Err(e) => {
            tracing::warn!(error = %e, "could not create the connectors' job; a connector may outlive the app");
            return McpHost::new();
        }
    };
    McpHost::with_spawn_hook(Box::new(move |pid| {
        if let Err(e) = job.assign_pid(pid) {
            tracing::warn!(pid, error = %e, "could not put a connector in the app's job");
        }
    }))
}

fn pool(root: &Path) -> &'static Pool<NodeBackend> {
    let pool = POOL.get_or_init(|| {
        // Stops children nobody has polled for a while (the PC was locked or asleep, no accounts), so
        // an idle Whimbrel holds no node.exe.
        let spawned = std::thread::Builder::new().name("whimbrel-connector-reaper".into()).spawn(|| loop {
            std::thread::sleep(Duration::from_secs(60));
            if let Some(pool) = POOL.get() {
                pool.reap_idle();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "could not start the connector reaper");
        }
        Pool::new(NodeBackend { host: host(), root: OnceLock::new() }, Config::default())
    });
    let _ = pool.backend().root.set(root.to_path_buf());
    pool
}

/// Stops every connector process and refuses new calls: on quit.
pub fn shutdown() {
    if let Some(pool) = POOL.get() {
        pool.shutdown();
    }
}

/// Stops every connector process, and starts none for a minute: before an update's installer
/// overwrites the bundled `node.exe`, which a running child would lock.
pub fn stop_children() {
    if let Some(pool) = POOL.get() {
        pool.stop_all(Duration::from_secs(60));
    }
}

/// One connector call, on the connector's long-lived child that every account shares (started on
/// first use, replaced after a crash or hang, see `pool`). The token goes with the call, never on a
/// command line. `label` names the connector in messages ("calendar", "Gmail").
pub fn call_connector(
    root: &Path,
    (connector, _token_env): (&str, &str),
    label: &str,
    tool: &str,
    args_json: &str,
    token: &str,
) -> Result<String, CommandError> {
    // Not installed is its own message, as before, rather than a failed start.
    node_path().ok_or_else(missing_node)?;
    script(root, connector)?;
    pool(root).call(connector, token, tool, args_json).map_err(|e| match e {
        PoolError::Start(error) => CommandError::network(tr("The {label} connector didn't start: {error}", &[("label", &label.to_string()), ("error", &error)])),
        PoolError::Tool(error) => CommandError::network(tr("{tool} failed: {error}", &[("tool", tool), ("error", &error)])),
        PoolError::NoSuchTool(tool) => CommandError::network(tr("The connector has no {tool} tool.", &[("tool", &tool)])),
        PoolError::Transport(error) => CommandError::network(tr("The {label} connector stopped responding: {error}", &[("label", &label.to_string()), ("error", &error)])),
        PoolError::Backoff(wait) => CommandError::network(tr(
            "The {label} connector had a problem and is paused for {seconds} seconds before trying again.",
            &[("label", &label.to_string()), ("seconds", &wait.as_secs().max(1).to_string())],
        )),
        PoolError::Closed => CommandError::network(tr("Whimbrel is quitting.", &[])),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_call_carries_its_token_under_the_key_the_connectors_read() {
        // Must match TOKEN_META_KEY and PER_CALL_TOKEN_CAPABILITY in mcp-servers/*/src/token.ts.
        let meta = token_meta("ya29.example");
        assert_eq!(meta.len(), 1);
        assert_eq!(meta["whimbrel/accessToken"], "ya29.example");
        assert_eq!(PER_CALL_TOKEN_CAPABILITY, "whimbrel/perCallToken");
        for connector in ["gmail", "google-calendar"] {
            let ts = std::fs::read_to_string(format!("{}/../../../mcp-servers/{connector}/src/token.ts", env!("CARGO_MANIFEST_DIR"))).unwrap();
            assert!(ts.contains(&format!("\"{TOKEN_META_KEY}\"")) && ts.contains(&format!("\"{PER_CALL_TOKEN_CAPABILITY}\"")), "{connector}");
        }
    }

    #[test]
    fn a_staged_connector_resolves_to_its_entry_script() {
        let root = std::env::temp_dir().join(format!("whimbrel-connectors-{}", std::process::id()));
        let dist = connectors_dir(&root).join("google-calendar").join("dist");
        std::fs::create_dir_all(&dist).unwrap();
        assert!(script(&root, "google-calendar").is_err(), "no index.js yet");

        std::fs::write(dist.join("index.js"), b"// connector").unwrap();
        assert_eq!(script(&root, "google-calendar").unwrap(), dist.join("index.js"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// An app folder and a data folder in the temp directory, with the given files created.
    fn layout(files: &[&str]) -> (PathBuf, PathBuf, PathBuf) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!("whimbrel-node-layout-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let (app, data) = (base.join("app"), base.join("data"));
        std::fs::create_dir_all(&app).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        for f in files {
            let path = base.join(f);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        (base, app, data)
    }

    #[test]
    fn the_node_beside_the_app_beats_the_one_on_path() {
        let (base, app, _) = layout(&["app/node/node.exe"]);
        let on_path = || Some(PathBuf::from("C:/Program Files/nodejs/node.exe"));
        assert_eq!(resolve_node(Some(&app), on_path), Some(app.join("node").join("node.exe")));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn without_a_bundled_node_the_one_on_path_is_used() {
        let (base, app, _) = layout(&[]);
        let on_path = || Some(PathBuf::from("C:/Program Files/nodejs/node.exe"));
        assert_eq!(resolve_node(Some(&app), on_path), Some(PathBuf::from("C:/Program Files/nodejs/node.exe")));
        assert_eq!(resolve_node(None, on_path), Some(PathBuf::from("C:/Program Files/nodejs/node.exe")));
        assert_eq!(resolve_node(Some(&app), || None), None, "neither: nothing, so the card says so");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn with_a_bundled_node_the_path_is_never_searched() {
        // The PATH lookup runs a process; an install must not pay for it, or be thrown by it.
        let (base, app, _) = layout(&["app/node/node.exe"]);
        let found = resolve_node(Some(&app), || panic!("PATH must not be consulted when Node ships with the app"));
        assert!(found.is_some());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_connector_beside_the_app_beats_the_staged_development_copy() {
        let (base, app, data) = layout(&["app/connectors/gmail/dist/index.js", "data/connectors/gmail/dist/index.js"]);
        assert_eq!(resolve_script(Some(&app), &data, "gmail").unwrap(), app.join("connectors").join("gmail").join("dist").join("index.js"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn without_a_bundled_connector_the_staged_one_is_used() {
        let (base, app, data) = layout(&["data/connectors/gmail/dist/index.js"]);
        assert_eq!(resolve_script(Some(&app), &data, "gmail").unwrap(), data.join("connectors").join("gmail").join("dist").join("index.js"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn another_connectors_bundled_copy_does_not_stand_in() {
        let (base, app, data) = layout(&["app/connectors/google-calendar/dist/index.js"]);
        assert!(resolve_script(Some(&app), &data, "gmail").is_err());
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn with_neither_the_message_says_to_reinstall_or_stage() {
        let (base, app, data) = layout(&[]);
        let error = format!("{}", resolve_script(Some(&app), &data, "gmail").unwrap_err());
        assert!(error.contains("Reinstall Whimbrel") && error.contains("prepare-connectors.ps1"), "{error}");
        let node = format!("{}", missing_node());
        assert!(node.contains("reinstall Whimbrel") && node.contains("Node LTS"), "{node}");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_missing_connector_says_how_to_install_it() {
        let root = std::env::temp_dir().join("whimbrel-connectors-absent");
        let error = script(&root, "google-calendar").unwrap_err();
        assert!(format!("{error}").contains("prepare-connectors.ps1"), "{error}");
    }

    #[test]
    fn node_is_found_on_this_machine_or_reported_missing() {
        // Both outcomes are legitimate; what matters is that the lookup doesn't panic and
        // that a missing Node turns into a message rather than a silent failure.
        match node_path() {
            Some(path) => assert!(path.is_file()),
            None => assert!(format!("{}", missing_node()).contains("Node LTS")),
        }
    }
}
