//! M1.2 groundwork: normalization, noise-tolerant dedupe, chunking, and reading the
//! macOS capture spike's `screen-text.jsonl` output into the memory store
//! (AX --> INGEST --> MEM in docs/04-architecture.md).

use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use memory::{NewCaptureItem, Store};
use serde::{Deserialize, Serialize};

/// Mirrors apps/macos/Whimbrel/Models/ScreenTextRecord.swift — the JSON Lines schema
/// the macOS capture spike writes (FR-CAP-3).
#[derive(Debug, Deserialize)]
pub struct ScreenTextRecord {
    pub timestamp: DateTime<Utc>,
    pub bundle_id: String,
    pub window_title: String,
    pub url: Option<String>,
    pub text: String,
    pub source: String,
}

/// Collapses runs of whitespace so near-identical captures hash identically.
pub fn normalize(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// 64-bit simhash over whitespace-delimited word-pair shingles (FR-CAP-6). Near-duplicate
/// text produces hashes with a small Hamming distance; use [`hamming_distance`] to compare.
pub fn simhash(text: &str) -> u64 {
    let lower = text.to_lowercase();
    let tokens: Vec<&str> = lower.split_whitespace().collect();
    if tokens.is_empty() {
        return 0;
    }

    let shingle_size = 2.min(tokens.len()).max(1);
    let mut weights = [0i64; 64];
    for window in tokens.windows(shingle_size) {
        let shingle = window.join(" ");
        let h = fnv1a(shingle.as_bytes());
        for (bit, weight) in weights.iter_mut().enumerate() {
            if (h >> bit) & 1 == 1 {
                *weight += 1;
            } else {
                *weight -= 1;
            }
        }
    }

    let mut result: u64 = 0;
    for (bit, weight) in weights.iter().enumerate() {
        if *weight > 0 {
            result |= 1 << bit;
        }
    }
    result
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for &b in bytes {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

// ---------------------------------------------------------------------------------------------
// Near-duplicate captures: skipped only when the difference is volatile noise.
//
// A capture of a window whose text changed only by a clock tick, a blinking cursor, a spinner frame or a
// relative age ("5 min ago" becoming "6 min ago") says nothing new, yet its hash differed from the last
// one, so it was stored, chunked, embedded, synced. The first attempt compared simhashes within a small
// Hamming distance. That is fuzzy: a changed number moved the hash by a few bits too, so a capture whose
// real value changed was dropped. This works the other way round. The text is rewritten with each
// *recognised* noise token replaced by a fixed marker, then hashed EXACTLY (FNV-1a over every remaining
// byte). Two captures share a hash only when every character that is not a recognised noise token is
// identical, so a changed number, name or status always hashes differently and is stored. Anything the
// recogniser is unsure about it leaves alone: the cost of a miss is one stored row, the cost of a false
// match is lost data.
// ---------------------------------------------------------------------------------------------

/// What a recognised volatile token is replaced by before hashing.
const NOISE_MARK: &str = "\u{1}~\u{1}";

/// How far a clock on screen may be from the capture's own local time and still count as "the clock".
const CLOCK_TOLERANCE_MINUTES: i32 = 2;

/// Characters that, standing alone as a token, are a spinner frame or a text cursor: the braille spinner
/// frames, the quarter-circle and quadrant frames, and the block cursors.
fn is_spinner_or_cursor(c: char) -> bool {
    matches!(c,
        '\u{2800}'..='\u{28FF}'
        | '\u{25D0}'..='\u{25D3}' // ◐ ◑ ◒ ◓
        | '\u{25F4}'..='\u{25F7}' // ◴ ◵ ◶ ◷
        | '\u{25DC}'..='\u{25DF}' // ◜ ◝ ◞ ◟
        | '\u{2596}'..='\u{259F}' // quadrants
        | '\u{258A}'..='\u{258F}' // left blocks ▊ ▋ ▌ ▍ ▎ ▏
        | '\u{2588}' // █
        | '\u{2590}' // ▐
        | '\u{25AE}' // ▮
    )
}

/// A single cursor glyph that ends a token ("prompt█"): a run of more than one is a progress bar, a real value.
fn strip_trailing_cursor(token: &str) -> Option<&str> {
    let mut chars = token.chars();
    let last = chars.next_back()?;
    let before = chars.next_back()?;
    (is_spinner_or_cursor(last) && !is_spinner_or_cursor(before) && before != '\u{2591}' && before != '\u{2592}' && before != '\u{2593}')
        .then(|| &token[..token.len() - last.len_utf8()])
}

/// The local time of day of `ts_unix_ms`, in minutes since midnight.
fn local_minute_of_day(ts_unix_ms: i64) -> Option<i32> {
    use chrono::Timelike;
    let utc = DateTime::<Utc>::from_timestamp_millis(ts_unix_ms)?;
    let local = utc.with_timezone(&chrono::Local);
    Some(local.hour() as i32 * 60 + local.minute() as i32)
}

/// Parses `H:MM`, `HH:MM`, `H:MM:SS` with an optional glued `AM`/`PM` into (hour as written, minute, am/pm).
/// Nothing else: no dates, no durations with more than three parts, no leading text.
fn parse_clock(token: &str) -> Option<(i32, i32, Option<bool>)> {
    let t = token.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | '.' | ';'));
    let lower = t.to_ascii_lowercase();
    let (digits, pm) = if let Some(d) = lower.strip_suffix("am") {
        (d, Some(false))
    } else if let Some(d) = lower.strip_suffix("pm") {
        (d, Some(true))
    } else {
        (lower.as_str(), None)
    };
    let parts: Vec<&str> = digits.split(':').collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let num = |p: &str, width: std::ops::RangeInclusive<usize>| -> Option<i32> {
        (width.contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit())).then(|| p.parse().ok())?
    };
    let hour = num(parts[0], 1..=2)?;
    let minute = num(parts[1], 2..=2)?;
    if let Some(sec) = parts.get(2) {
        if num(sec, 2..=2)? > 59 {
            return None;
        }
    }
    (hour <= 23 && minute <= 59).then_some((hour, minute, pm))
}

/// Whether a parsed clock reads the capture's own local time (within the tolerance): the on-screen clock
/// is noise, but a time that is data (a meeting at 14:30) matches only by coincidence, and a changed one
/// differs from the capture time in at least one of the two captures.
fn clock_is_now(clock: (i32, i32, Option<bool>), local_minute: i32) -> bool {
    let (hour, minute, pm) = clock;
    let candidates: Vec<i32> = match pm {
        Some(pm) if (1..=12).contains(&hour) => vec![(hour % 12 + if pm { 12 } else { 0 }) * 60 + minute],
        Some(_) => return false,
        // No AM/PM: a 24-hour reading, or a 12-hour one in either half of the day.
        None if hour == 0 || hour >= 13 => vec![hour * 60 + minute],
        None => vec![(hour % 12) * 60 + minute, (hour % 12 + 12) * 60 + minute],
    };
    candidates.iter().any(|c| {
        let diff = (c - local_minute).rem_euclid(24 * 60);
        diff.min(24 * 60 - diff) <= CLOCK_TOLERANCE_MINUTES
    })
}

fn is_age_unit(word: &str) -> bool {
    let lower = word.to_ascii_lowercase();
    matches!(lower.as_str(), "s" | "m" | "h" | "d" | "w" | "y")
        || matches!(
            lower.trim_end_matches('s'),
            "second" | "sec" | "minute" | "min" | "hour" | "hr" | "day" | "week" | "wk" | "month" | "mo" | "year" | "yr"
        )
}

/// How many tokens from `tokens[0]` make a relative age ("5 minutes ago", "5m ago", "an hour ago",
/// "just now"), or 0.
fn relative_age_len(tokens: &[&str]) -> usize {
    let word = |i: usize| tokens.get(i).map(|t| t.trim_matches(|c: char| !c.is_alphanumeric()));
    let ago = |i: usize| word(i).is_some_and(|w| w.eq_ignore_ascii_case("ago"));
    let first = word(0).unwrap_or("");
    if first.eq_ignore_ascii_case("just") && word(1).is_some_and(|w| w.eq_ignore_ascii_case("now")) {
        return 2;
    }
    let quantity = |w: &str| {
        w.eq_ignore_ascii_case("a") || w.eq_ignore_ascii_case("an") || (!w.is_empty() && w.len() <= 3 && w.bytes().all(|b| b.is_ascii_digit()))
    };
    // "5m ago", "2h ago": digits glued to a unit.
    let digits = first.bytes().take_while(u8::is_ascii_digit).count();
    if digits > 0 && digits <= 3 && digits < first.len() && is_age_unit(&first[digits..]) && ago(1) {
        return 2;
    }
    if quantity(first) && word(1).is_some_and(is_age_unit) && ago(2) {
        return 3;
    }
    0
}

/// `text` with every recognised volatile token replaced by [`NOISE_MARK`]. `ts_unix_ms` is the capture's own
/// time, which a clock on screen is compared with.
pub fn mask_volatile(text: &str, ts_unix_ms: i64) -> String {
    let local_minute = local_minute_of_day(ts_unix_ms);
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut out: Vec<String> = Vec::with_capacity(tokens.len());
    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i];
        // A spinner frame or a cursor standing alone.
        let mut chars = token.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            if is_spinner_or_cursor(c) {
                // Dropped, not marked: a blinking cursor or a spinner is there in one capture and gone in the next.
                i += 1;
                continue;
            }
        }
        // A single blinking cursor glued to the end of a word.
        if let Some(stem) = strip_trailing_cursor(token) {
            out.push(stem.to_string());
            i += 1;
            continue;
        }
        // "Loading", "Loading.", "Loading..", "Loading...", "Loading…": one animated frame.
        let bare = token.trim_end_matches(|c| c == '.' || c == '\u{2026}');
        if bare.len() < token.len()
            && token.len() - bare.len() <= 3
            && matches!(
                bare.to_ascii_lowercase().as_str(),
                "loading" | "thinking" | "generating" | "working" | "connecting" | "syncing" | "saving" | "searching" | "processing"
            )
        {
            out.push(bare.to_string());
            i += 1;
            continue;
        }
        let age = relative_age_len(&tokens[i..]);
        if age > 0 {
            out.push(NOISE_MARK.to_string());
            i += age;
            continue;
        }
        // The clock: a time of day equal to the capture's own, with its AM/PM when it stands apart.
        if let (Some(local), Some(mut clock)) = (local_minute, parse_clock(token)) {
            let mut used = 1;
            if clock.2.is_none() {
                if let Some(next) = tokens.get(i + 1) {
                    if next.eq_ignore_ascii_case("am") || next.eq_ignore_ascii_case("pm") {
                        clock.2 = Some(next.eq_ignore_ascii_case("pm"));
                        used = 2;
                    }
                }
            }
            if clock_is_now(clock, local) {
                out.push(NOISE_MARK.to_string());
                i += used;
                continue;
            }
        }
        out.push(token.to_string());
        i += 1;
    }
    // A lone ASCII cursor ending the whole text ("$ ls -l _", "> type here |").
    if out.len() > 1 && matches!(out.last().map(String::as_str), Some("_") | Some("|")) {
        out.pop();
    }
    out.join(" ")
}

/// The dedupe key of a capture: an exact 64-bit hash of its text with volatile noise masked. Equal keys mean
/// equal text apart from recognised noise; one changed real character means a different key (up to a 2^-64
/// collision). Replaces the simhash, whose near-misses are the wrong thing for "nothing new here".
pub fn dedupe_key(normalized: &str, ts_unix_ms: i64) -> u64 {
    fnv1a(mask_volatile(normalized, ts_unix_ms).as_bytes())
}

/// Splits normalized text into chunks of at most `max_chars`, breaking on word
/// boundaries where possible.
pub fn chunk_text(text: &str, max_chars: usize) -> Vec<String> {
    if text.len() <= max_chars {
        return vec![text.to_string()];
    }

    let mut chunks = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if !current.is_empty() && current.len() + 1 + word.len() > max_chars {
            chunks.push(std::mem::take(&mut current));
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.is_empty() {
        chunks.push(current);
    }
    chunks
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct IngestStats {
    pub records_read: usize,
    pub items_inserted: usize,
    pub items_deduped: usize,
    pub parse_errors: usize,
}

/// One capture, however the shell produced it: a line of the macOS capture log, or the
/// Windows capture loop's in-memory result (which has no JSONL file to go through).
#[derive(Debug, Clone, PartialEq)]
pub struct CaptureRecord {
    pub ts_unix_ms: i64,
    pub bundle_id: String,
    pub window_title: String,
    pub url: Option<String>,
    pub text: String,
    pub source: String,
}

/// normalize -> chunk -> dedupe -> persist for one record. Dedupe is per record: a record
/// identical to the app's previous one stores nothing, otherwise every chunk is stored
/// (`Store::insert_capture_record`). The returned stats count only `items_inserted` /
/// `items_deduped`; `records_read` and `parse_errors` belong to the caller that did the
/// reading. A store failure (a busy or locked database, a full disk) is returned, not
/// swallowed: the caller decides whether to retry, and an empty `IngestStats` never
/// stands in for a record that was not stored.
pub fn ingest_record(
    store: &Store,
    device_id: &str,
    record: &CaptureRecord,
) -> rusqlite::Result<IngestStats> {
    let mut stats = IngestStats::default();
    // Credentials never reach the store: redacted before hashing, chunking and storing.
    let normalized = normalize(&memory::redact::redact_secrets(&record.text));
    // The dedupe key: exact over everything but recognised volatile noise (`dedupe_key`), so a capture that
    // differs from the app's last only by a clock, a cursor, a spinner or a relative age is skipped, and one
    // whose real text changed in any way is stored.
    let hash = dedupe_key(&normalized, record.ts_unix_ms) as i64;

    let chunks: Vec<NewCaptureItem> = chunk_text(&normalized, 2000)
        .into_iter()
        .map(|chunk| NewCaptureItem {
            device_id: device_id.to_string(),
            ts_unix_ms: record.ts_unix_ms,
            app_bundle_id: record.bundle_id.clone(),
            window_title: memory::redact::redact_secrets(&record.window_title).into_owned(),
            url: record.url.as_deref().map(|u| memory::redact::redact_secrets(u).into_owned()),
            text: chunk,
            hash,
            source: record.source.clone(),
        })
        .collect();
    match store.insert_capture_record(&chunks)? {
        Some(ids) => stats.items_inserted += ids.len(),
        None => stats.items_deduped += chunks.len(),
    }
    Ok(stats)
}

/// Reads the JSON Lines file the macOS capture spike produces and ingests each record:
/// normalize -> chunk -> dedupe -> persist. Malformed lines are counted, not fatal — a
/// partially-written last line (the app crashing mid-write) shouldn't lose everything
/// before it (NFR-REL-1 in spirit). A failed insert is different: it aborts at once and
/// returns the store error, discarding the counts so far. The caller treats the file as
/// not ingested and replays it. That is safe: each record stores all-or-nothing
/// (`Store::insert_capture_record`), and a record already stored (same app, hash and
/// timestamp, at the log's precision) is skipped on replay, so records before the failure are
/// not duplicated and consecutive-dedupe decisions repeat.
pub fn ingest_jsonl_file(
    path: &Path,
    store: &Store,
    device_id: &str,
) -> std::io::Result<IngestStats> {
    let mut stats = IngestStats::default();
    let Ok(contents) = fs::read_to_string(path) else {
        return Ok(stats);
    };

    // One write transaction per record, back to back: pause now and then so another
    // connection's write (a recording start above all) is not starved (#850 review, I2).
    let mut yielder = memory::WriteYield::new();
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        stats.records_read += 1;
        yielder.pause_if_due();

        let record: ScreenTextRecord = match serde_json::from_str(trimmed) {
            Ok(r) => r,
            Err(_) => {
                stats.parse_errors += 1;
                continue;
            }
        };

        let one = ingest_record(
            store,
            device_id,
            &CaptureRecord {
                ts_unix_ms: record.timestamp.timestamp_millis(),
                bundle_id: record.bundle_id,
                window_title: record.window_title,
                url: record.url,
                text: record.text,
                source: record.source,
            },
        )
        .map_err(std::io::Error::other)?;
        stats.items_inserted += one.items_inserted;
        stats.items_deduped += one.items_deduped;
    }

    Ok(stats)
}

#[cfg(test)]
mod ingest_record_tests {
    use super::*;

    fn record(text: &str) -> CaptureRecord {
        CaptureRecord {
            ts_unix_ms: 1_757_520_000_000,
            bundle_id: "msedge.exe".into(),
            window_title: "Example - Microsoft Edge".into(),
            url: None,
            text: text.into(),
            source: "uia".into(),
        }
    }

    #[test]
    fn inserts_a_record_with_its_device_and_fields() {
        let store = Store::open_in_memory().unwrap();
        let stats = ingest_record(&store, "device-a", &record("hello   from the\nwindows capture loop")).unwrap();
        assert_eq!((stats.items_inserted, stats.items_deduped, stats.records_read), (1, 0, 0));
        let items = store.recent(10).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].device_id, "device-a");
        assert_eq!(items[0].app_bundle_id, "msedge.exe");
        assert_eq!(items[0].text, "hello from the windows capture loop", "normalized like the JSONL path");
        assert_eq!(items[0].source.as_deref(), Some("uia"));
    }

    #[test]
    fn an_identical_record_is_deduped() {
        let store = Store::open_in_memory().unwrap();
        ingest_record(&store, "device-a", &record("same text twice")).unwrap();
        let second = ingest_record(&store, "device-a", &record("same text twice")).unwrap();
        assert_eq!((second.items_inserted, second.items_deduped), (0, 1));
    }

    /// Every chunk of a record over 2,000 chars is stored. Before `insert_capture_record`,
    /// each chunk (all carrying the record's hash) was deduped against the previous
    /// chunk and only the first survived.
    #[test]
    fn long_text_stores_every_chunk() {
        let store = Store::open_in_memory().unwrap();
        let long: String = (0..1000).map(|i| format!("word{i} ")).collect(); // ~8,000 chars
        let chunks = chunk_text(&normalize(&long), 2000);
        // The Mac suite's CoreBridgeIngestTests uses the same text and expects 4.
        assert_eq!(chunks.len(), 4);
        let stats = ingest_record(&store, "device-a", &record(&long)).unwrap();
        assert_eq!((stats.items_inserted, stats.items_deduped), (chunks.len(), 0));
        let mut stored: Vec<String> = store.recent(100).unwrap().into_iter().map(|i| i.text).collect();
        stored.sort();
        let mut expected = chunks.clone();
        expected.sort();
        assert_eq!(stored, expected, "the stored chunks are exactly the record's chunks");
    }

    #[test]
    fn repeating_a_long_record_is_deduped_as_a_whole() {
        let store = Store::open_in_memory().unwrap();
        let long: String = (0..1000).map(|i| format!("word{i} ")).collect();
        let chunks = chunk_text(&normalize(&long), 2000).len();
        ingest_record(&store, "device-a", &record(&long)).unwrap();
        let again = ingest_record(&store, "device-a", &record(&long)).unwrap();
        assert_eq!((again.items_inserted, again.items_deduped), (0, chunks));
        assert_eq!(store.recent(100).unwrap().len(), chunks);
    }

    /// A file-backed store plus a second connection holding the write lock, with the
    /// store's busy timeout at zero: every insert fails at once with "database is locked".
    fn locked_store(dir: &Path) -> (Store, rusqlite::Connection) {
        let db = dir.join("locked.db");
        let store = Store::open(&db, dir).unwrap();
        store.set_busy_timeout(std::time::Duration::ZERO).unwrap();
        let blocker = rusqlite::Connection::open(&db).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        (store, blocker)
    }

    #[test]
    fn ingest_record_returns_the_store_error_when_the_insert_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _blocker) = locked_store(dir.path());
        let result = ingest_record(&store, "device-a", &record("never stored"));
        assert!(
            matches!(
                &result,
                Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::DatabaseBusy
            ),
            "a failed insert must surface as the lock error, not an empty success: {result:?}"
        );
    }

    #[test]
    fn ingest_jsonl_file_aborts_on_a_failed_insert_and_replays_without_duplicates() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screen-text.jsonl");
        let lines: Vec<String> = (1..=3)
            .map(|i| {
                let text = if i == 3 { "poison record three".to_string() } else { format!("replayable record number {i}") };
                format!(
                    r#"{{"timestamp":"2026-07-22T10:00:0{i}Z","bundle_id":"com.apple.Safari","window_title":"W{i}","url":null,"text":"{text}","source":"ax"}}"#
                )
            })
            .collect();
        fs::write(&path, lines.join("\n") + "\n").unwrap();

        let db = dir.path().join("replay.db");
        let store = Store::open(&db, dir.path()).unwrap();
        let other = rusqlite::Connection::open(&db).unwrap();
        other
            .execute_batch(
                "CREATE TRIGGER poison BEFORE INSERT ON capture_item \
                 WHEN NEW.text LIKE '%poison%' BEGIN SELECT RAISE(ABORT, 'poisoned'); END",
            )
            .unwrap();

        assert!(ingest_jsonl_file(&path, &store, "dev").is_err(), "record 3 fails: the file aborts");
        assert_eq!(store.recent(10).unwrap().len(), 2, "records 1 and 2 are stored");

        other.execute_batch("DROP TRIGGER poison").unwrap();
        let stats = ingest_jsonl_file(&path, &store, "dev").unwrap();
        assert_eq!((stats.items_inserted, stats.items_deduped), (1, 2), "only record 3 is new");
        assert_eq!(store.recent(10).unwrap().len(), 3, "records 1 and 2 are not duplicated");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn normalize_collapses_whitespace() {
        assert_eq!(normalize("  hello   world  \n\n"), "hello world");
    }

    #[test]
    fn simhash_is_stable_and_sensitive() {
        let a = simhash("the quick brown fox jumps over the lazy dog");
        let b = simhash("the quick brown fox jumps over the lazy dog");
        let c = simhash("something completely different entirely unrelated");
        assert_eq!(a, b);
        assert_ne!(a, c);
    }

    #[test]
    fn near_duplicate_text_has_small_hamming_distance() {
        let a = simhash("the quarterly report is due on Friday afternoon");
        let b = simhash("the quarterly report is due Friday afternoon");
        let c = simhash("penguins migrate south during the winter months");
        assert!(hamming_distance(a, b) < hamming_distance(a, c));
    }

    #[test]
    fn chunk_text_respects_max_size() {
        let text = "word ".repeat(1000);
        let chunks = chunk_text(text.trim(), 100);
        assert!(chunks.len() > 1);
        for chunk in &chunks {
            assert!(chunk.len() <= 100 || !chunk.contains(' '));
        }
    }

    #[test]
    fn chunk_text_leaves_short_text_whole() {
        assert_eq!(
            chunk_text("short text", 2000),
            vec!["short text".to_string()]
        );
    }

    #[test]
    fn ingest_record_redacts_credentials_before_storing() {
        let store = Store::open_in_memory().unwrap();
        let record = CaptureRecord {
            ts_unix_ms: 1,
            bundle_id: "com.google.Chrome".to_string(),
            window_title: "Settings".to_string(),
            url: Some("https://x.test/cb?token=abcdef1234567890".to_string()),
            text: "Your key: ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZabcdef0123".to_string(),
            source: "ax".to_string(),
        };
        assert_eq!(ingest_record(&store, "d", &record).unwrap().items_inserted, 1);
        let item = &store.recent(1).unwrap()[0];
        assert!(!item.text.contains("ghp_") && item.text.contains("[REDACTED GitHub token]"), "{}", item.text);
        assert!(!item.url.as_deref().unwrap().contains("abcdef1234567890"));
    }

    #[test]
    fn ingest_jsonl_round_trips_into_memory() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("screen-text.jsonl");
        let mut file = fs::File::create(&path).unwrap();
        writeln!(
            file,
            r#"{{"timestamp":"2026-07-22T10:00:00Z","bundle_id":"com.apple.Safari","window_title":"Example","url":"https://example.com","text":"hello from the ingest test","source":"ax"}}"#
        )
        .unwrap();
        writeln!(file, "not valid json").unwrap();

        let store = Store::open_in_memory().unwrap();
        let stats = ingest_jsonl_file(&path, &store, "test-device").unwrap();

        assert_eq!(stats.records_read, 2);
        assert_eq!(stats.parse_errors, 1);
        assert_eq!(stats.items_inserted, 1);

        let results = store.search_keyword("ingest", 10).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].url.as_deref(), Some("https://example.com"));
        assert_eq!(results[0].source.as_deref(), Some("ax"));
    }

    #[test]
    fn ingest_missing_file_returns_empty_stats() {
        let store = Store::open_in_memory().unwrap();
        let stats =
            ingest_jsonl_file(Path::new("/nonexistent/path.jsonl"), &store, "test-device").unwrap();
        assert_eq!(stats, IngestStats::default());
    }
}

#[cfg(test)]
mod near_duplicate_tests {
    use super::*;
    use chrono::TimeZone;

    /// A unix ms for a local wall-clock time, so the tests hold in any time zone.
    fn at(hour: u32, minute: u32, second: u32) -> i64 {
        chrono::Local
            .with_ymd_and_hms(2026, 11, 3, hour, minute, second)
            .unwrap()
            .timestamp_millis()
    }

    fn capture(ts: i64, text: &str) -> CaptureRecord {
        CaptureRecord {
            ts_unix_ms: ts,
            bundle_id: "com.apple.Safari".into(),
            window_title: "Dashboard".into(),
            url: None,
            text: text.into(),
            source: "ax".into(),
        }
    }

    /// Stores `first`, then ingests `second` and says whether it was stored.
    fn second_is_stored(first: CaptureRecord, second: CaptureRecord) -> bool {
        let store = Store::open_in_memory().unwrap();
        assert!(ingest_record(&store, "d", &first).unwrap().items_inserted >= 1);
        ingest_record(&store, "d", &second).unwrap().items_inserted > 0
    }

    const PAGE: &str = "Quarterly revenue dashboard. Revenue 1,204,550 dollars. Open tickets 17. Build passing. Owner Priya Raman.";

    // ---- noise: skipped -------------------------------------------------------------------

    #[test]
    fn a_clock_tick_alone_is_skipped() {
        let a = capture(at(10, 42, 5), &format!("{PAGE} Sun Nov 3 10:42 AM"));
        let b = capture(at(10, 43, 8), &format!("{PAGE} Sun Nov 3 10:43 AM"));
        assert!(!second_is_stored(a, b));
        // 24-hour, with seconds ticking.
        let a = capture(at(16, 5, 1), &format!("{PAGE} 16:05:01"));
        let b = capture(at(16, 5, 2), &format!("{PAGE} 16:05:02"));
        assert!(!second_is_stored(a, b));
        // 12-hour with a space before PM, and the clock in the middle of the text.
        let a = capture(at(16, 5, 1), &format!("Mon 4:05 PM {PAGE}"));
        let b = capture(at(16, 6, 1), &format!("Mon 4:06 PM {PAGE}"));
        assert!(!second_is_stored(a, b));
    }

    #[test]
    fn a_blinking_cursor_is_skipped() {
        let on = capture(at(9, 0, 0), &format!("{PAGE} Reply: thanks for the update\u{2588}"));
        let off = capture(at(9, 0, 1), &format!("{PAGE} Reply: thanks for the update"));
        assert!(!second_is_stored(on, off));
        let on = capture(at(9, 0, 0), &format!("{PAGE} $ cargo build _"));
        let off = capture(at(9, 0, 1), &format!("{PAGE} $ cargo build"));
        assert!(!second_is_stored(on, off));
        let a = capture(at(9, 0, 0), &format!("{PAGE} \u{258C}"));
        let b = capture(at(9, 0, 1), &format!("{PAGE}"));
        assert!(!second_is_stored(a, b));
    }

    #[test]
    fn a_spinner_frame_is_skipped() {
        let a = capture(at(9, 0, 0), &format!("\u{280B} Loading... {PAGE}"));
        let b = capture(at(9, 0, 1), &format!("\u{2819} Loading.. {PAGE}"));
        assert!(!second_is_stored(a, b));
        let a = capture(at(9, 0, 0), &format!("{PAGE} \u{25D0} Syncing"));
        let b = capture(at(9, 0, 1), &format!("{PAGE} \u{25D3} Syncing"));
        assert!(!second_is_stored(a, b));
    }

    #[test]
    fn a_relative_timestamp_alone_is_skipped() {
        let a = capture(at(9, 0, 0), &format!("{PAGE} Last updated 5 minutes ago"));
        let b = capture(at(9, 1, 0), &format!("{PAGE} Last updated 6 minutes ago"));
        assert!(!second_is_stored(a, b));
        let a = capture(at(9, 0, 0), &format!("Priya Raman 2h ago: build is green. {PAGE}"));
        let b = capture(at(11, 0, 0), &format!("Priya Raman 4h ago: build is green. {PAGE}"));
        assert!(!second_is_stored(a, b));
        let a = capture(at(9, 0, 0), &format!("{PAGE} Synced just now"));
        let b = capture(at(9, 5, 0), &format!("{PAGE} Synced 5 min ago"));
        assert!(!second_is_stored(a, b));
    }

    #[test]
    fn several_kinds_of_noise_at_once_are_skipped() {
        let a = capture(at(10, 42, 5), &format!("10:42 AM \u{280B} {PAGE} updated 1 min ago\u{2588}"));
        let b = capture(at(10, 43, 5), &format!("10:43 AM \u{2819} {PAGE} updated 2 min ago"));
        assert!(!second_is_stored(a, b));
    }

    // ---- real changes: stored -------------------------------------------------------------

    #[test]
    fn a_changed_number_is_stored() {
        let a = capture(at(10, 0, 0), PAGE);
        let b = capture(at(10, 0, 5), &PAGE.replace("1,204,550", "1,204,560"));
        assert!(second_is_stored(a, b), "one digit of the revenue changed");
        let a = capture(at(10, 0, 0), PAGE);
        let b = capture(at(10, 0, 5), &PAGE.replace("tickets 17", "tickets 18"));
        assert!(second_is_stored(a, b));
    }

    #[test]
    fn a_changed_name_or_status_is_stored() {
        let a = capture(at(10, 0, 0), PAGE);
        assert!(second_is_stored(a.clone(), capture(at(10, 0, 5), &PAGE.replace("Priya", "Priyal"))));
        assert!(second_is_stored(a.clone(), capture(at(10, 0, 5), &PAGE.replace("passing", "failing"))));
        assert!(second_is_stored(a, capture(at(10, 0, 5), &PAGE.replace("Raman", "Raman-Lee"))));
    }

    /// The failure of the first attempt: on a long screen one changed value barely moves a simhash.
    #[test]
    fn one_changed_value_on_a_very_long_screen_is_stored() {
        let body: String = (0..3000).map(|i| format!("row{i} value{} ", i % 97)).collect();
        let a = capture(at(10, 0, 0), &format!("{body} total 4081"));
        let b = capture(at(10, 0, 5), &format!("{body} total 4082"));
        assert!(
            hamming_distance(simhash(&normalize(&a.text)), simhash(&normalize(&b.text))) <= 3,
            "the premise: a simhash would call these the same screen"
        );
        assert!(second_is_stored(a, b));
    }

    #[test]
    fn a_time_that_is_data_is_stored_when_it_changes() {
        // Captured at 10:00; the screen shows meeting times that are not the clock.
        let a = capture(at(10, 0, 0), &format!("{PAGE} Standup at 14:30"));
        let b = capture(at(10, 0, 5), &format!("{PAGE} Standup at 15:45"));
        assert!(second_is_stored(a, b));
        let a = capture(at(10, 0, 0), &format!("{PAGE} Flight departs 6:15 PM"));
        let b = capture(at(10, 0, 5), &format!("{PAGE} Flight departs 7:20 PM"));
        assert!(second_is_stored(a, b));
    }

    #[test]
    fn a_progress_bar_is_a_value_not_a_cursor() {
        let a = capture(at(10, 0, 0), &format!("{PAGE} Upload \u{2588}\u{2588}\u{2588}\u{2591}\u{2591}\u{2591}\u{2591}\u{2591}"));
        let b = capture(at(10, 0, 5), &format!("{PAGE} Upload \u{2588}\u{2588}\u{2588}\u{2588}\u{2588}\u{2591}\u{2591}\u{2591}"));
        assert!(second_is_stored(a, b));
    }

    #[test]
    fn a_real_change_next_to_noise_is_stored() {
        let a = capture(at(10, 42, 5), &format!("10:42 AM {PAGE} updated 1 min ago"));
        let b = capture(at(10, 43, 5), &format!("10:43 AM {} updated 2 min ago", PAGE.replace("17", "19")));
        assert!(second_is_stored(a, b), "the clock and the age are noise, the ticket count is not");
    }

    #[test]
    fn a_word_added_or_removed_is_stored() {
        let a = capture(at(10, 0, 0), PAGE);
        assert!(second_is_stored(a.clone(), capture(at(10, 0, 5), &format!("{PAGE} Overdue"))));
        assert!(second_is_stored(a, capture(at(10, 0, 5), &PAGE.replace("Build passing. ", ""))));
    }

    #[test]
    fn an_identical_capture_is_still_skipped() {
        let a = capture(at(10, 0, 0), PAGE);
        assert!(!second_is_stored(a.clone(), capture(at(10, 0, 5), PAGE)));
    }

    #[test]
    fn the_key_is_exact_apart_from_whitespace_and_noise() {
        let t = at(10, 42, 5);
        assert_eq!(dedupe_key("a b c", t), dedupe_key("a b c", t));
        assert_ne!(dedupe_key("a b c", t), dedupe_key("a b d", t));
        assert_ne!(dedupe_key("a b c", t), dedupe_key("a b c d", t));
        assert_ne!(dedupe_key("total 4081", t), dedupe_key("total 4082", t));
    }
}
