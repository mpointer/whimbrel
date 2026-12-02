#![allow(dead_code)]
//! Shared fixtures: a real library with the kinds of rows a user has.

pub mod fake_server;

use std::path::{Path, PathBuf};

use backup::{BackupKeys, Hooks, MemoryStore, SnapshotRequest};
use memory::{
    MeetingStatus, MeetingTrigger, NewCaptureItem, NewMeeting, NewTranscriptSegment, Store,
};

pub const OLD: &str = "dev-old";
pub const NEW: &str = "dev-new";
pub const ACCOUNT: &str = "acct-1";
pub const APP: &str = "0.9.86";

pub fn keys() -> BackupKeys {
    BackupKeys::from_group_key(&sync::GroupKey::from_bytes([7u8; 32]))
}

pub fn other_keys() -> BackupKeys {
    BackupKeys::from_group_key(&sync::GroupKey::from_bytes([8u8; 32]))
}

pub fn capture(s: &Store, dev: &str, n: i64, text: &str) {
    s.insert_capture_item(&NewCaptureItem {
        device_id: dev.to_string(),
        ts_unix_ms: 1_000 + n,
        app_bundle_id: "com.example.app".into(),
        window_title: format!("window {n}"),
        url: None,
        text: text.to_string(),
        hash: n * 31 + 5,
        source: "ax".into(),
    })
    .unwrap()
    .expect("distinct hash");
}

pub fn meeting(s: &Store, dev: &str, title: &str, start: i64, audio: Option<&str>) -> i64 {
    let id = s
        .insert_meeting(&NewMeeting {
            device_id: dev.to_string(),
            start_unix_ms: start,
            end_unix_ms: None,
            title: title.to_string(),
            attendees: vec![],
            trigger: MeetingTrigger::Calendar,
            audio_path: audio.map(str::to_string),
            status: MeetingStatus::Recording,
        })
        .unwrap();
    s.insert_transcript_segments(
        &(0..3)
            .map(|i| NewTranscriptSegment {
                meeting_id: id,
                start_cs: i * 100,
                speaker_label: "S1".into(),
                text: format!("{title} line {i}"),
            })
            .collect::<Vec<_>>(),
    )
    .unwrap();
    s.complete_meeting(id, start + 1000, audio).unwrap();
    s.update_meeting_summary(id, &format!("{title} summary"), &[], &[], &[], "p", "m")
        .unwrap();
    id
}

pub struct Lib {
    pub dir: tempfile::TempDir,
    pub path: PathBuf,
    pub store: Option<Store>,
}

impl Lib {
    pub fn s(&self) -> &Store {
        self.store.as_ref().unwrap()
    }
    pub fn close(&mut self) {
        self.store = None;
    }
    pub fn models(&self) -> PathBuf {
        self.dir.path().join("models")
    }
    pub fn scratch(&self) -> PathBuf {
        self.dir.path().join("scratch")
    }
    pub fn raw(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(&self.path).unwrap()
    }
}

/// A library with captures, a meeting with audio, and pending outbox rows.
pub fn library() -> Lib {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("core-memory.sqlite");
    let store = Store::open(&path, &dir.path().join("models")).unwrap();
    store.set_own_device_id(OLD);
    for n in 0..40 {
        capture(
            &store,
            OLD,
            n,
            &format!("capture number {n} secret-canary-{n}"),
        );
    }
    meeting(
        &store,
        OLD,
        "Standup",
        10_000,
        Some("/Users/x/audio/standup.caf"),
    );
    meeting(&store, OLD, "Planning", 20_000, None);
    store.set_sync_push_cursor(3).unwrap();
    Lib {
        dir,
        path,
        store: Some(store),
    }
}

pub fn request<'a>(lib: &'a Lib, scratch: &'a Path) -> SnapshotRequest<'a> {
    SnapshotRequest {
        library: &lib.path,
        library_key: None,
        scratch_dir: scratch,
        device_id: OLD,
        device_name: "Test Mac",
        app_version: APP,
        created_at_unix_ms: 1_700_000_000_000,
        account_id: ACCOUNT,
    }
}

pub fn snapshot(lib: &Lib, sink: &mut MemoryStore) -> backup::SnapshotOutcome {
    let scratch = lib.scratch();
    backup::create_snapshot(
        &request(lib, &scratch),
        &keys(),
        sink,
        &mut Hooks::default(),
    )
    .unwrap()
}

/// Every row of `table`, as comparable text, in a stable order.
pub fn dump(conn: &rusqlite::Connection, table: &str) -> Vec<String> {
    let mut cols: Vec<String> = {
        let mut s = conn
            .prepare(&format!("PRAGMA table_info(\"{table}\")"))
            .unwrap();
        let v = s
            .query_map([], |r| r.get::<_, String>(1))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        v
    };
    cols.sort();
    let sql = format!(
        "SELECT {} FROM \"{table}\"",
        cols.iter()
            .map(|c| format!("quote(\"{c}\")"))
            .collect::<Vec<_>>()
            .join(" || '|' || ")
    );
    let mut s = conn.prepare(&sql).unwrap();
    let mut v: Vec<String> = s
        .query_map([], |r| r.get::<_, String>(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    v.sort();
    v
}

pub fn restore_into(
    lib: &Lib,
    sink: &mut MemoryStore,
    out: &Path,
    manifest: &backup::Manifest,
) -> backup::Result<backup::RestoreOutcome> {
    backup::restore_snapshot(
        &backup::RestoreRequest {
            dest_library: out,
            dest_key: None,
            models_dir: &lib.models(),
            new_device_id: NEW,
            app_version: APP,
            account_id: ACCOUNT,
        },
        &keys(),
        manifest,
        sink,
        &mut Hooks::default(),
    )
}
