use mcp_host::McpHost;
use std::path::PathBuf;

fn fixture_path() -> String {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    dir.push("tests/fixtures");
    assert!(
        dir.join("node_modules").is_dir(),
        "the echo-server fixture's dependencies are not installed; run `npm ci` in {}",
        dir.display()
    );
    dir.join("echo-server.mjs").to_str().unwrap().to_string()
}

#[test]
fn connects_lists_tools_and_calls_a_tool() {
    let host = McpHost::new();
    let id = host
        .connect("node", &[fixture_path()], &[])
        .expect("connect should succeed");

    let tools = host.list_tools(id).expect("list_tools should succeed");
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "echo");

    let result = host
        .call_tool(id, "echo", r#"{"message": "hello"}"#)
        .expect("call_tool should succeed");
    assert_eq!(result, "hello");

    host.disconnect(id).expect("disconnect should succeed");
}

#[test]
fn call_tool_passes_env_vars_to_the_spawned_process() {
    let host = McpHost::new();
    let id = host
        .connect(
            "node",
            &[fixture_path()],
            &[("MCP_HOST_TEST_ENV_VAR".to_string(), "injected".to_string())],
        )
        .expect("connect should succeed");

    let result = host
        .call_tool(id, "echo", r#"{"message": "hello"}"#)
        .expect("call_tool should succeed");
    assert_eq!(result, "injected:hello");
}

#[test]
fn call_tool_returns_an_error_when_the_tool_itself_fails() {
    let host = McpHost::new();
    let id = host
        .connect("node", &[fixture_path()], &[])
        .expect("connect should succeed");

    let result = host.call_tool(id, "echo", r#"{"message": "fail"}"#);
    assert!(result.is_err());
}

#[test]
fn operations_on_an_unknown_connector_id_return_an_error() {
    let host = McpHost::new();
    let result = host.list_tools(99999);
    assert!(result.is_err());
}

#[test]
fn connect_fails_for_a_nonexistent_command() {
    let host = McpHost::new();
    let result = host.connect("this-binary-does-not-exist-anywhere", &[], &[]);
    assert!(result.is_err());
}

#[test]
fn connect_checked_returns_the_tool_names() {
    let host = McpHost::new();
    let (id, tools) = host
        .connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30))
        .expect("connect_checked should succeed");
    assert_eq!(tools, vec!["echo".to_string()]);
    host.kill(id);
    assert!(host.call_tool(id, "echo", r#"{"message": "x"}"#).is_err(), "a killed connector is gone");
}

#[test]
fn a_hung_call_times_out_and_the_connector_can_be_killed() {
    let host = McpHost::new();
    let (id, _) = host
        .connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30))
        .unwrap();
    let started = std::time::Instant::now();
    let err = host
        .call_tool_timeout(id, "echo", r#"{"message": "hang"}"#, std::time::Duration::from_millis(500))
        .unwrap_err();
    assert!(matches!(err, mcp_host::McpHostError::TimedOut(_)), "{err}");
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    host.kill(id);
}

#[test]
fn a_crashed_child_fails_the_call_instead_of_hanging() {
    let host = McpHost::new();
    let (id, _) = host
        .connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30))
        .unwrap();
    let err = host
        .call_tool_timeout(id, "echo", r#"{"message": "crash"}"#, std::time::Duration::from_secs(20))
        .unwrap_err();
    assert!(matches!(err, mcp_host::McpHostError::ProtocolError(_)), "{err}");
    host.kill(id);
}

#[test]
fn a_connector_that_never_starts_times_out() {
    let host = McpHost::new();
    // `node -e` with a never-ending script that does not speak MCP: the handshake never completes.
    let err = host
        .connect_checked("node", &["-e".to_string(), "setInterval(()=>{},1000)".to_string()], &[], std::time::Duration::from_millis(500))
        .unwrap_err();
    assert!(matches!(err, mcp_host::McpHostError::TimedOut(_)), "{err}");
}

#[test]
fn disconnect_all_closes_every_connector() {
    let host = McpHost::new();
    let (a, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    let (b, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    host.disconnect_all(std::time::Duration::from_secs(5));
    assert!(host.list_tools(a).is_err() && host.list_tools(b).is_err());
}

/// Whether a process with this id is still running.
fn alive(pid: u32) -> bool {
    #[cfg(unix)]
    let out = std::process::Command::new("kill").args(["-0", &pid.to_string()]).output().unwrap().status.success();
    #[cfg(windows)]
    let out = String::from_utf8_lossy(
        &std::process::Command::new("tasklist").args(["/FI", &format!("PID eq {pid}"), "/NH"]).output().unwrap().stdout,
    )
    .contains(&pid.to_string());
    out
}

fn gone_soon(pid: u32) -> bool {
    for _ in 0..50 {
        if !alive(pid) {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}

fn child_pid(host: &McpHost, id: mcp_host::ConnectorId) -> u32 {
    host.call_tool(id, "echo", r#"{"message": "pid"}"#).unwrap().parse().unwrap()
}

#[test]
fn kill_ends_a_stuck_child_process() {
    let host = McpHost::new();
    let (id, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    let pid = child_pid(&host, id);
    assert!(alive(pid));
    let err = host.call_tool_timeout(id, "echo", r#"{"message": "spin"}"#, std::time::Duration::from_millis(300)).unwrap_err();
    assert!(matches!(err, mcp_host::McpHostError::TimedOut(_)), "{err}");
    assert!(alive(pid), "still spinning until killed");
    host.kill(id);
    assert!(gone_soon(pid), "kill must end the process, not just forget it");
}

#[test]
fn disconnect_all_ends_a_stuck_child_process_too() {
    let host = McpHost::new();
    let (id, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    let pid = child_pid(&host, id);
    let _ = host.call_tool_timeout(id, "echo", r#"{"message": "spin"}"#, std::time::Duration::from_millis(300));
    host.disconnect_all(std::time::Duration::from_millis(500));
    assert!(gone_soon(pid));
}

#[test]
fn a_timed_out_start_ends_the_process() {
    let host = McpHost::new();
    let file = std::env::temp_dir().join(format!("mcp-host-pid-{}", std::process::id()));
    let _ = std::fs::remove_file(&file);
    // Records its pid, then never speaks MCP and never reads stdin.
    let script = "require('fs').writeFileSync(process.argv[1], String(process.pid)); for(;;){}";
    let err = host
        .connect_checked("node", &["-e".to_string(), script.to_string(), file.to_string_lossy().into_owned()], &[], std::time::Duration::from_secs(2))
        .unwrap_err();
    assert!(matches!(err, mcp_host::McpHostError::TimedOut(_)), "{err}");
    let pid: u32 = std::fs::read_to_string(&file).unwrap().trim().parse().unwrap();
    assert!(gone_soon(pid), "a start that timed out must not leave node.exe running");
    let _ = std::fs::remove_file(&file);
}

fn meta(token: &str) -> serde_json::Map<String, serde_json::Value> {
    let mut m = serde_json::Map::new();
    m.insert("whimbrel/accessToken".to_string(), serde_json::Value::String(token.to_string()));
    m
}

#[test]
fn a_call_carries_its_own_meta_and_the_capability_is_seen() {
    let host = McpHost::new();
    let (id, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    assert!(host.has_capability(id, "whimbrel/perCallToken"));
    assert!(!host.has_capability(id, "something/else"));
    assert!(!host.has_capability(id + 1000, "whimbrel/perCallToken"), "unknown id");
    let two_secs = std::time::Duration::from_secs(10);
    assert_eq!(host.call_tool_timeout_with_meta(id, "echo", r#"{"message": "meta"}"#, meta("tok-a"), two_secs).unwrap(), "tok-a");
    assert_eq!(host.call_tool_timeout(id, "echo", r#"{"message": "meta"}"#, two_secs).unwrap(), "none", "no meta without asking");
    host.kill(id);
}

#[test]
fn calls_with_different_meta_overlap_on_one_child() {
    let host = std::sync::Arc::new(McpHost::new());
    let (id, _) = host.connect_checked("node", &[fixture_path()], &[], std::time::Duration::from_secs(30)).unwrap();
    let started = std::time::Instant::now();
    let calls: Vec<_> = ["tok-a", "tok-b", "tok-c"]
        .into_iter()
        .map(|token| {
            let host = host.clone();
            std::thread::spawn(move || {
                host.call_tool_timeout_with_meta(id, "echo", r#"{"message": "slow-meta"}"#, meta(token), std::time::Duration::from_secs(10)).unwrap()
            })
        })
        .collect();
    let answers: Vec<_> = calls.into_iter().map(|c| c.join().unwrap()).collect();
    assert_eq!(answers, vec!["tok-a", "tok-b", "tok-c"], "each call got its own token back");
    assert!(started.elapsed() < std::time::Duration::from_millis(850), "they ran together, not one after another: {:?}", started.elapsed());
    host.kill(id);
}

#[test]
fn the_spawn_hook_gets_each_childs_process_id() {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    let seen = Arc::new(Mutex::new(Vec::<u32>::new()));
    let record = seen.clone();
    let host = McpHost::with_spawn_hook(Box::new(move |pid| record.lock().unwrap().push(pid)));

    host.connect("node", &[fixture_path()], &[]).expect("connect should succeed");
    host.connect_checked("node", &[fixture_path()], &[], Duration::from_secs(30)).expect("connect_checked should succeed");

    let pids = seen.lock().unwrap().clone();
    assert_eq!(pids.len(), 2, "one call per spawned child: {pids:?}");
    assert!(pids.iter().all(|&pid| pid != 0 && pid != std::process::id()));
    assert_ne!(pids[0], pids[1]);
}
