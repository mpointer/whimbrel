//! Stamps the crate's source into `MEMORY_SCHEMA_STAMP` so `Store::init` can skip its schema
//! migrations on a database that a build of this exact source already migrated (kept in
//! `PRAGMA user_version`). Any source change, including a new `ensure_*` migration, changes the
//! stamp, so nobody has to remember to bump a number.
use std::path::Path;

fn visit(dir: &Path, files: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            visit(&p, files);
        } else if p.extension().is_some_and(|x| x == "rs") {
            files.push(p);
        }
    }
}

fn main() {
    let mut files = Vec::new();
    visit(Path::new("src"), &mut files);
    files.sort();
    // FNV-1a over file names and contents.
    let mut h: u64 = 0xcbf29ce484222325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes {
            h ^= *b as u64;
            h = h.wrapping_mul(0x100000001b3);
        }
    };
    for f in &files {
        feed(f.to_string_lossy().replace('\\', "/").as_bytes());
        // Line endings differ between checkouts; the stamp must not.
        let content = std::fs::read(f).unwrap_or_default();
        let normalized: Vec<u8> = content.into_iter().filter(|b| *b != b'\r').collect();
        feed(&normalized);
    }
    // user_version is a signed 32-bit integer; keep it positive and nonzero.
    let stamp = ((h ^ (h >> 32)) as u32 & 0x7fff_ffff).max(1);
    println!("cargo:rustc-env=MEMORY_SCHEMA_STAMP={stamp}");
    println!("cargo:rerun-if-changed=src");
}
