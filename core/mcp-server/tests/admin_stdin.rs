//! The admin channel from the outside (Task 9): the real binary, started the way the app
//! starts it, on a temp database and a free port. Without `--admin-secret-on-stdin` there is no
//! admin listener; with it, the secret follows the key on stdin and a short one refuses to start.
//! With `--no-local-endpoint` (cloud apps on, "Enable MCP Server" off) nothing listens on the local
//! MCP port while the admin channel still answers.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

const TIMEOUT: Duration = Duration::from_secs(60);
const SECRET: [u8; 32] = [0x42; 32];

fn server(db: &Path, models: &Path, flag: bool) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_whimbrel-mcp-server"));
    cmd.arg("--db").arg(db).arg("--models").arg(models).arg("--listen").arg("127.0.0.1:0");
    if flag {
        cmd.arg("--admin-secret-on-stdin");
    }
    cmd.env_remove("WHIMBREL_DB").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

fn temp_plain() -> (tempfile::TempDir, PathBuf, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("core-memory.sqlite");
    let models = dir.path().join("models");
    std::fs::create_dir_all(&models).unwrap();
    drop(memory::Store::open(&db, Path::new("")).unwrap());
    (dir, db, models)
}

/// The stdout lines up to and including the "listening" line. `Err(stderr)` if it exits first.
/// The reader keeps draining stdout afterwards, so later lines never meet a closed pipe.
fn lines_until_listening(child: &mut Child) -> Result<Vec<String>, String> {
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut seen = Vec::new();
        let mut sent = false;
        for line in BufReader::new(stdout).lines() {
            let Ok(line) = line else { break };
            if !sent {
                seen.push(line.clone());
                if line.contains("listening") {
                    let _ = tx.send(std::mem::take(&mut seen));
                    sent = true;
                }
            }
        }
    });
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Ok(lines) = rx.try_recv() {
            return Ok(lines);
        }
        if let Some(status) = child.try_wait().unwrap() {
            let mut err = String::new();
            child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
            return Err(format!("exited with {status}: {err}"));
        }
        assert!(Instant::now() < deadline, "server neither listened nor exited in time");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn wait_exit(child: &mut Child) -> (bool, String) {
    let deadline = Instant::now() + TIMEOUT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            let mut err = String::new();
            child.stderr.take().unwrap().read_to_string(&mut err).unwrap();
            return (status.success(), err);
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("server did not exit in time");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn stop(mut child: Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn admin_port(lines: &[String]) -> Option<u16> {
    lines.iter().find_map(|l| l.strip_prefix("WHIMBREL_ADMIN_PORT=")).map(|p| p.trim().parse().unwrap())
}

/// One HTTP/1.1 request; returns the status code.
fn http_status(port: u16, path: &str, auth: Option<&str>) -> u16 {
    let mut s = TcpStream::connect(("127.0.0.1", port)).unwrap();
    s.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let auth = auth.map(|a| format!("Authorization: {a}\r\n")).unwrap_or_default();
    write!(s, "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n{auth}Connection: close\r\n\r\n").unwrap();
    let mut out = String::new();
    let _ = s.read_to_string(&mut out);
    out.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0)
}

#[test]
fn admin_is_off_without_a_secret() {
    let (_dir, db, models) = temp_plain();
    let mut child = server(&db, &models, false).spawn().unwrap();
    // Bytes on stdin are not a secret without the flag; a plain database never reads them.
    let mut stdin = child.stdin.take().unwrap();
    let _ = stdin.write_all(&SECRET);
    drop(stdin);
    let lines = lines_until_listening(&mut child);
    stop(child);
    let lines = lines.expect("starts as today");
    assert_eq!(admin_port(&lines), None, "no admin listener without the flag: {lines:?}");
    assert_eq!(lines.len(), 1, "stdout is as today: {lines:?}");
}

#[test]
fn with_the_flag_the_admin_port_is_printed_and_answers() {
    let (_dir, db, models) = temp_plain();
    let mut child = server(&db, &models, true).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&SECRET).unwrap();
    drop(stdin);
    let lines = lines_until_listening(&mut child);
    let port = lines.as_ref().ok().and_then(|l| admin_port(l));
    let Some(port) = port else {
        // Stop the child before failing, so a failed run never leaves a server behind.
        stop(child);
        panic!("no admin port line before listening: {lines:?}");
    };
    let hex: String = SECRET.iter().map(|b| format!("{b:02x}")).collect();
    let ok = http_status(port, "/admin/pairing", Some(&format!("Admin {hex}")));
    let refused = http_status(port, "/admin/pairing", None);
    stop(child);
    assert_eq!(ok, 200);
    assert_eq!(refused, 401);
}

#[test]
fn with_the_flag_a_short_secret_refuses_to_start() {
    let (_dir, db, models) = temp_plain();
    for sent in [&b""[..], &[9u8; 31][..]] {
        let mut child = server(&db, &models, true).spawn().unwrap();
        let mut stdin = child.stdin.take().unwrap();
        stdin.write_all(sent).unwrap();
        drop(stdin);
        let (ok, err) = wait_exit(&mut child);
        assert!(!ok, "must exit non-zero with {} secret bytes", sent.len());
        assert!(err.contains("admin secret"), "stderr: {err}");
        assert_eq!(err.trim_end().lines().count(), 1, "one line: {err}");
    }
}

/// A loopback port that was free a moment ago.
fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

fn server_without_local(db: &Path, models: &Path, local_port: u16, admin: bool) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_whimbrel-mcp-server"));
    cmd.arg("--db").arg(db).arg("--models").arg(models).arg("--listen").arg(format!("127.0.0.1:{local_port}"));
    cmd.arg("--no-local-endpoint");
    if admin {
        cmd.arg("--admin-secret-on-stdin");
    }
    cmd.env_remove("WHIMBREL_DB").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    cmd
}

#[test]
fn without_the_local_endpoint_nothing_listens_locally_and_admin_answers() {
    let (_dir, db, models) = temp_plain();
    let local = free_port();
    let mut child = server_without_local(&db, &models, local, true).spawn().unwrap();
    let mut stdin = child.stdin.take().unwrap();
    stdin.write_all(&SECRET).unwrap();
    drop(stdin);
    let lines = lines_until_listening(&mut child);
    let Some(port) = lines.as_ref().ok().and_then(|l| admin_port(l)) else {
        stop(child);
        panic!("no admin port line before listening: {lines:?}");
    };
    let hex: String = SECRET.iter().map(|b| format!("{b:02x}")).collect();
    let admin_ok = http_status(port, "/admin/pairing", Some(&format!("Admin {hex}")));
    let local_refused = TcpStream::connect(("127.0.0.1", local)).is_err();
    let still_running = child.try_wait().unwrap().is_none();
    stop(child);
    let lines = lines.unwrap();
    assert_eq!(admin_ok, 200, "the admin channel still answers");
    assert!(local_refused, "nothing listens on the local MCP port {local}");
    assert!(still_running, "the server keeps running for the relay");
    assert!(!lines.iter().any(|l| l.contains("/mcp")), "no local address is announced: {lines:?}");
}

#[test]
fn without_the_local_endpoint_and_without_admin_it_refuses_to_start() {
    let (_dir, db, models) = temp_plain();
    let mut child = server_without_local(&db, &models, free_port(), false).spawn().unwrap();
    drop(child.stdin.take());
    let (ok, err) = wait_exit(&mut child);
    assert!(!ok, "nothing to serve: must exit non-zero");
    assert!(err.contains("--no-local-endpoint"), "{err}");
    assert_eq!(err.trim_end().lines().count(), 1, "one line: {err}");
}
