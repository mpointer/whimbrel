//! Times a backup and a restore of a library COPY (never the live file):
//! `cargo run --release -p backup --example measure -- <library copy> <work dir>`
use std::time::Instant;

use backup::file::{backup_to_file, restore_from_file, FileProtection};
use backup::{Hooks, RestoreRequest, SnapshotRequest};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (lib, work) = (std::path::PathBuf::from(&args[1]), std::path::PathBuf::from(&args[2]));
    std::fs::create_dir_all(&work).unwrap();
    let out = work.join("backup.whimbrel-backup");
    let gk = sync::GroupKey::from_bytes([5u8; 32]);
    let t = Instant::now();
    let mut last = Instant::now();
    let mut on = |p: &backup::Progress| {
        if last.elapsed().as_secs() >= 5 {
            eprintln!("  {} ({}/{} tables, {} rows)", p.table, p.tables_done, p.tables_total, p.rows_done);
            last = Instant::now();
        }
    };
    let o = backup_to_file(
        &SnapshotRequest {
            library: &lib,
            library_key: None,
            scratch_dir: &work.join("scratch"),
            device_id: "measure-old",
            device_name: "measure",
            app_version: "0.9.86",
            created_at_unix_ms: 0,
            account_id: "",
        },
        &out,
        FileProtection::GroupKey { group_key: &gk, account_id: "acct" },
        &mut Hooks { cancel: None, progress: Some(&mut on) },
    )
    .unwrap();
    let backup_s = t.elapsed().as_secs_f64();
    let size = std::fs::metadata(&out).unwrap().len();
    println!("backup: {backup_s:.1}s, {} rows, {} chunks, file {:.1} MB, library {:.1} MB", o.stats.rows, o.stats.chunks, size as f64 / 1e6, std::fs::metadata(&lib).unwrap().len() as f64 / 1e6);
    let dest = work.join("restored.sqlite");
    let models = work.join("models");
    let t = Instant::now();
    let (_, r) = restore_from_file(
        &out,
        FileProtection::GroupKey { group_key: &gk, account_id: "acct" },
        &RestoreRequest { dest_library: &dest, dest_key: None, models_dir: &models, new_device_id: "measure-new", app_version: "0.9.86", account_id: "" },
        &mut Hooks::default(),
    )
    .unwrap();
    println!("restore: {:.1}s, {} rows in {} tables, restored file {:.1} MB", t.elapsed().as_secs_f64(), r.rows, r.tables_loaded, std::fs::metadata(&dest).unwrap().len() as f64 / 1e6);
    let c = rusqlite::Connection::open(&dest).unwrap();
    for t in ["items", "capture_item", "meeting", "sync_row_map"] {
        let n: i64 = c.query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0)).unwrap();
        println!("  {t}: {n}");
    }
}
