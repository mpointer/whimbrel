//! "Your data": what is on this computer and "export everything" (the trust surface,
//! docs/superpowers/specs/2026-11-04-trust-surface-design.md). The counts are
//! `memory::Store::data_counts`; the export writes one folder a person can read without
//! Whimbrel: meetings as Markdown with their transcripts, the item kinds as JSON lines,
//! conversations and routines, and the Obsidian topics export.
//!
//! Every file name that came from outside (a meeting title) is reduced to a safe stem, and
//! every write is checked to resolve inside the export folder, the way `topics_export`
//! does it. Audio is not copied: the recordings folder is named in the README instead.

use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};

use memory::Store;
use serde::{Deserialize, Serialize};

use crate::envelope::{ApiError, ApiResult};

const PAGE: usize = 500;
const MAX_STEM_CHARS: usize = 80;
/// Meetings are exported newest first up to this many; a library larger than this is
/// not a laptop's.
const MEETING_LIMIT: usize = 1_000_000;
const RUNS_PER_ROUTINE: usize = 100;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportAllReport {
    /// The folder everything was written into.
    pub folder: String,
    pub files: usize,
    pub bytes: u64,
    pub meetings: usize,
    pub transcript_lines: usize,
    pub captures: usize,
    pub emails: usize,
    pub calendar_events: usize,
    pub snapshots: usize,
    pub conversations: usize,
    pub routines: usize,
    pub topics_written: usize,
    /// Items local MCP clients added (`mcp_items.jsonl`).
    #[serde(default)]
    pub mcp_items: usize,
    /// Notes the person wrote (`notes.jsonl`).
    #[serde(default)]
    pub notes: usize,
}

/// Every `items` kind and the file Your data export writes it to (held to `memory::ITEM_KINDS` by
/// `mcp_item_coverage.rs`).
pub(crate) const YOUR_DATA_ITEM_KINDS: [(&str, memory::mcp_items::Coverage); 7] = {
    use memory::mcp_items::Coverage::{Covered, NotApplicable};
    [
        ("capture", Covered("captures.jsonl")),
        ("transcript", NotApplicable("written inside meetings/")),
        ("email", Covered("emails.jsonl")),
        ("calendar_event", Covered("calendar.jsonl")),
        ("snapshot", Covered("snapshots.jsonl")),
        ("mcp_item", Covered("mcp_items.jsonl")),
        ("note", Covered("notes.jsonl")),
    ]
};

/// Whether exports carry notes (`memory::notes::notes_enabled()`): while the switch is off an export
/// writes no note file and says nothing of notes.
pub(crate) fn notes_on() -> bool {
    #[cfg(test)]
    if let Some(on) = NOTES_ON.with(|c| c.get()) {
        return on;
    }
    memory::notes::notes_enabled()
}

#[cfg(test)]
thread_local! {
    /// Sets [`notes_on`] for one test.
    pub(crate) static NOTES_ON: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn db(_: rusqlite::Error) -> ApiError {
    ApiError::ProviderFailure
}

fn ioe(_: io::Error) -> ApiError {
    ApiError::ProviderFailure
}

/// A file stem from untrusted text: letters, digits, spaces and dashes only, trimmed and
/// cut; anything else becomes a space; an empty result is "untitled".
pub fn file_stem(name: &str) -> String {
    let mut out = String::new();
    let mut last_space = true;
    for c in name.chars() {
        let keep = c.is_alphanumeric() || c == '-';
        if keep {
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
        if out.chars().count() >= MAX_STEM_CHARS {
            break;
        }
    }
    let trimmed = out.trim().trim_matches('-').trim().to_string();
    if trimmed.is_empty() {
        "untitled".to_string()
    } else {
        trimmed
    }
}

/// `yyyy-mm-dd` in UTC for a folder or file name.
pub(crate) fn ymd(unix_ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_millis_opt(unix_ms)
        .single()
        .map(|t| t.format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "unknown-date".to_string())
}

pub(crate) fn rfc3339(unix_ms: i64) -> String {
    use chrono::TimeZone;
    chrono::Utc
        .timestamp_millis_opt(unix_ms)
        .single()
        .map(|t| t.to_rfc3339())
        .unwrap_or_default()
}

/// Resolves `name` inside `dir`, refusing anything that would escape it.
pub(crate) fn inside(dir: &Path, name: &str) -> ApiResult<PathBuf> {
    let candidate = dir.join(name);
    if name.contains("..") || name.contains('/') || name.contains('\\') || candidate.parent() != Some(dir) {
        return Err(ApiError::ProviderFailure);
    }
    Ok(candidate)
}

struct Writer {
    files: usize,
    bytes: u64,
}

/// Creates or replaces `path`; a file it creates is readable by this user only on unix (0600).
fn private_file(path: &Path) -> io::Result<fs::File> {
    let mut o = fs::OpenOptions::new();
    o.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(0o600);
    }
    o.open(path)
}

/// Creates `dir` (and missing parents) private to this user on unix (0700); an existing one is left as is.
fn private_dir_all(dir: &Path) -> io::Result<()> {
    let mut b = fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        b.mode(0o700);
    }
    b.create(dir)
}

impl Writer {
    fn write(&mut self, path: &Path, text: &str) -> ApiResult<()> {
        private_file(path).and_then(|mut f| f.write_all(text.as_bytes())).map_err(ioe)?;
        self.files += 1;
        self.bytes += text.len() as u64;
        Ok(())
    }
}

fn escape_md(s: &str) -> String {
    s.replace('\r', "").replace("\n#", "\n\\#")
}

/// A meeting's Summary, Decisions, Action items, Open questions and Notes sections, with
/// every piece of meeting text passed through `esc`. The Obsidian vault reuses it with its
/// own, stricter escaping (`topics_export`).
pub(crate) fn meeting_sections(m: &memory::Meeting, esc: &dyn Fn(&str) -> String) -> String {
    let mut md = String::new();
    if let Some(tldr) = &m.summary_tldr {
        md.push_str("## Summary\n\n");
        // A summary of headings and bullets keeps them, written here under "## Summary"; a plain one is escaped whole.
        if memory::summary_text::is_structured(tldr) {
            md.push_str(&memory::summary_text::rebuild(tldr, 1, esc));
        } else {
            md.push_str(&esc(tldr));
        }
        md.push_str("\n\n");
    }
    for (heading, list) in [
        ("Decisions", &m.summary_decisions),
        ("Action items", &m.summary_action_items),
        ("Open questions", &m.summary_open_questions),
    ] {
        if !list.is_empty() {
            md.push_str(&format!("## {heading}\n\n"));
            for line in list {
                md.push_str(&format!("- {}\n", esc(line)));
            }
            md.push('\n');
        }
    }
    if let Some(notes) = &m.notes {
        if !notes.trim().is_empty() {
            md.push_str("## Notes\n\n");
            md.push_str(&esc(notes));
            md.push_str("\n\n");
        }
    }
    md
}

pub(crate) fn meeting_markdown(store: &Store, m: &memory::Meeting) -> ApiResult<(String, usize)> {
    let mut md = String::new();
    md.push_str("---\n");
    md.push_str(&format!("whimbrel_meeting_id: {}\n", m.id));
    md.push_str(&format!("title: \"{}\"\n", m.title.replace('"', "'")));
    md.push_str(&format!("start: {}\n", rfc3339(m.start_unix_ms)));
    if let Some(end) = m.end_unix_ms {
        md.push_str(&format!("end: {}\n", rfc3339(end)));
    }
    md.push_str(&format!("trigger: {:?}\n", m.trigger).to_lowercase());
    md.push_str(&format!("attendees: {}\n", serde_json::to_string(&m.attendees).unwrap_or_default()));
    if let Some(audio) = &m.audio_path {
        md.push_str(&format!("audio: \"{}\"\n", audio.replace('"', "'")));
    }
    md.push_str("---\n\n");
    md.push_str(&format!("# {}\n\n", escape_md(&m.title)));
    md.push_str(&meeting_sections(m, &escape_md));
    let mut lines = 0usize;
    let mut offset = 0usize;
    let mut transcript = String::new();
    loop {
        let (page, total) = store.get_transcript_segments_page(m.id, offset, PAGE).map_err(db)?;
        if page.is_empty() {
            break;
        }
        for seg in &page {
            let secs = seg.start_cs / 100;
            transcript.push_str(&format!("[{}:{:02}] {}: {}\n", secs / 60, secs % 60, seg.speaker_label, escape_md(&seg.text)));
            lines += 1;
        }
        offset += page.len();
        if offset >= total {
            break;
        }
    }
    // Moments the user marked while recording (device-local, so only this device's meetings have any).
    let marks = store.list_meeting_markers(m.id).map_err(db)?;
    if !marks.is_empty() {
        md.push_str("## Marked moments\n\n");
        for mark in &marks {
            let secs = mark.at_cs / 100;
            let label = mark.label.as_deref().map(|l| format!(" {}", escape_md(l).replace('\n', " "))).unwrap_or_default();
            md.push_str(&format!("- [{}:{:02}]{}\n", secs / 60, secs % 60, label));
        }
        md.push('\n');
    }
    // Where the note's lines came from, and the owner and due date of its action items (device-local,
    // so only a summary generated here with sources asked for has any). Every stored row is exported:
    // the ones the note shows now first, then the rest (a line the person edited or that a newer summary
    // replaced, a source whose transcript line no longer matches), so nothing held is left out.
    // Two sets of what the lists below print: lines with a source, and action items with an owner or due.
    let mut sourced: std::collections::HashSet<(&'static str, String)> = std::collections::HashSet::new();
    let mut detailed: std::collections::HashSet<(&'static str, String)> = std::collections::HashSet::new();
    let mut out = String::new();
    if let Some(notes) = store.meeting_note_sources(m.id).map_err(db)? {
        let at = |s: &memory::line_source::LineSource| {
            let secs = s.start_cs / 100;
            format!("[{}:{:02}] {}", secs / 60, secs % 60, s.speaker_label)
        };
        for (kind, key, line, source) in notes
            .decisions
            .iter()
            .map(|l| ("Decision", "decision", l.text.as_str(), l.source.as_ref()))
            .chain(notes.open_questions.iter().map(|l| ("Open question", "open_question", l.text.as_str(), l.source.as_ref())))
            .chain(notes.action_items.iter().map(|l| ("Action item", "action_item", l.text.as_str(), l.source.as_ref())))
        {
            if let Some(source) = source {
                out.push_str(&format!("- {kind}: {} (from {})\n", escape_md(line).replace('\n', " "), at(source)));
                sourced.insert((key, line.to_string()));
            }
        }
        for item in notes.action_items.iter().filter(|i| i.owner.is_some() || i.due.is_some()) {
            let field = |v: &Option<String>| v.as_deref().map_or("none".to_string(), |v| escape_md(v).replace('\n', " "));
            out.push_str(&format!(
                "- Action item: {} (owner: {}, due: {})\n",
                escape_md(&item.text).replace('\n', " "),
                field(&item.owner),
                field(&item.due)
            ));
            detailed.insert(("action_item", item.text.clone()));
        }
    }
    // The note view shows the first row of each (kind, line). A held row is left out below only when what
    // it holds was printed above: its source when it has transcript words, its owner and due when it has
    // those and no words.
    let mut seen: std::collections::HashSet<(&'static str, String)> = std::collections::HashSet::new();
    let mut rest = String::new();
    for held in store.meeting_line_source_rows(m.id).map_err(db)? {
        let key = match held.kind.as_str() {
            "decision" => "decision",
            "open_question" => "open_question",
            _ => "action_item",
        };
        let first = seen.insert((key, held.line_text.clone()));
        let printed = first
            && match &held.anchor {
                Some(_) => sourced.contains(&(key, held.line_text.clone())),
                None => held.owner.is_none() && held.due.is_none() || detailed.contains(&(key, held.line_text.clone())),
            };
        if printed {
            continue;
        }
        let kind = match key {
            "decision" => "Decision",
            "open_question" => "Open question",
            _ => "Action item",
        };
        let mut details = Vec::new();
        if let Some(owner) = &held.owner {
            details.push(format!("owner: {}", escape_md(owner).replace('\n', " ")));
        }
        if let Some(due) = &held.due {
            details.push(format!("due: {}", escape_md(due).replace('\n', " ")));
        }
        if let (Some(anchor), Some(offset)) = (&held.anchor, held.offset_secs) {
            details.push(format!("located by the words \"{}\", about {}:{:02} in", escape_md(anchor).replace('\n', " "), offset / 60, offset % 60));
        }
        rest.push_str(&format!("- {kind}: {} ({})\n", escape_md(&held.line_text).replace('\n', " "), details.join("; ")));
    }
    if !out.is_empty() {
        md.push_str("## Where the note's lines came from\n\n");
        md.push_str(&out);
        md.push('\n');
    }
    if !rest.is_empty() {
        md.push_str("## Other source details held on this device\n\nNot shown in the note now: a line that was edited or replaced, or one whose transcript line no longer matches.\n\n");
        md.push_str(&rest);
        md.push('\n');
    }
    if lines > 0 {
        md.push_str("## Transcript\n\n");
        md.push_str(&transcript);
    }
    Ok((md, lines))
}

/// Added items, with their provenance (`memory::mcp_items::McpExportRow`), one JSON object per line.
fn write_mcp_items(store: &Store, w: &mut Writer, dir: &Path, file: &str) -> ApiResult<usize> {
    let path = inside(dir, file)?;
    let f = private_file(&path).map_err(ioe)?;
    let mut out = BufWriter::new(f);
    let mut after = 0i64;
    let mut rows = 0usize;
    let mut bytes = 0u64;
    loop {
        let page = store.export_mcp_items_page(after, PAGE).map_err(db)?;
        if page.is_empty() {
            break;
        }
        for row in &page {
            let line = serde_json::to_string(row).map_err(|_| ApiError::ProviderFailure)?;
            out.write_all(line.as_bytes()).map_err(ioe)?;
            out.write_all(b"\n").map_err(ioe)?;
            bytes += line.len() as u64 + 1;
            rows += 1;
            after = row.id;
        }
    }
    out.flush().map_err(ioe)?;
    w.files += 1;
    w.bytes += bytes;
    Ok(rows)
}

/// Notes as typed (`memory::notes::NoteExportRow`), one JSON object per line.
fn write_notes(store: &Store, w: &mut Writer, dir: &Path, file: &str) -> ApiResult<usize> {
    let mut out = BufWriter::new(private_file(&inside(dir, file)?).map_err(ioe)?);
    let (mut after, mut rows) = (0i64, 0usize);
    loop {
        let page = store.export_notes_page(after, PAGE).map_err(db)?;
        let Some(last) = page.last() else { break };
        after = last.row_id;
        for row in &page {
            let line = serde_json::to_string(row).map_err(|_| ApiError::ProviderFailure)?;
            writeln!(out, "{line}").map_err(ioe)?;
            w.bytes += line.len() as u64 + 1;
            rows += 1;
        }
    }
    out.flush().map_err(ioe)?;
    w.files += 1;
    Ok(rows)
}

fn write_items(store: &Store, w: &mut Writer, dir: &Path, kind: &str, file: &str) -> ApiResult<usize> {
    let path = inside(dir, file)?;
    let f = private_file(&path).map_err(ioe)?;
    let mut out = BufWriter::new(f);
    let mut after = 0i64;
    let mut rows = 0usize;
    let mut bytes = 0u64;
    loop {
        let page = store.export_items_page(kind, after, PAGE).map_err(db)?;
        if page.is_empty() {
            break;
        }
        for row in &page {
            let line = serde_json::to_string(row).map_err(|_| ApiError::ProviderFailure)?;
            out.write_all(line.as_bytes()).map_err(ioe)?;
            out.write_all(b"\n").map_err(ioe)?;
            bytes += line.len() as u64 + 1;
            rows += 1;
            after = row.id;
        }
    }
    out.flush().map_err(ioe)?;
    w.files += 1;
    w.bytes += bytes;
    Ok(rows)
}

/// Writes `root/Whimbrel export <date>/` and returns what it wrote. `root` is the folder
/// the user picked; the dated subfolder is created inside it, and an existing one with
/// the same name is written into (files are replaced, nothing else is deleted).
pub fn export_all(store: &Store, root: &Path, now_unix_ms: i64) -> ApiResult<ExportAllReport> {
    fs::create_dir_all(root).map_err(ioe)?;
    let root = root.canonicalize().map_err(ioe)?;
    let folder = inside(&root, &format!("Whimbrel export {}", ymd(now_unix_ms)))?;
    private_dir_all(&folder).map_err(ioe)?;
    let meetings_dir = inside(&folder, "meetings")?;
    private_dir_all(&meetings_dir).map_err(ioe)?;
    let mut w = Writer { files: 0, bytes: 0 };
    let mut report = ExportAllReport { folder: folder.to_string_lossy().into_owned(), ..Default::default() };

    // Meetings, one Markdown file each, with the transcript.
    let mut used: std::collections::HashSet<String> = std::collections::HashSet::new();
    for m in store.recent_meetings(MEETING_LIMIT).map_err(db)? {
        let (md, lines) = meeting_markdown(store, &m)?;
        let base = format!("{} {}", ymd(m.start_unix_ms), file_stem(&m.title));
        let mut name = format!("{base}.md");
        let mut n = 2;
        while !used.insert(name.clone()) {
            name = format!("{base} ({n}).md");
            n += 1;
        }
        w.write(&inside(&meetings_dir, &name)?, &md)?;
        report.meetings += 1;
        report.transcript_lines += lines;
    }

    // Items by kind, one JSON lines file each.
    for (kind, coverage) in YOUR_DATA_ITEM_KINDS {
        let memory::mcp_items::Coverage::Covered(file) = coverage else { continue };
        if kind == memory::MCP_ITEM_KIND {
            report.mcp_items = write_mcp_items(store, &mut w, &folder, file)?;
            continue;
        }
        if kind == memory::notes::NOTE_KIND {
            if notes_on() {
                report.notes = write_notes(store, &mut w, &folder, file)?;
            }
            continue;
        }
        let n = write_items(store, &mut w, &folder, kind, file)?;
        match kind {
            "capture" => report.captures = n,
            "email" => report.emails = n,
            "calendar_event" => report.calendar_events = n,
            "snapshot" => report.snapshots = n,
            _ => {}
        }
    }

    // Conversations with their exchanges.
    {
        let mut text = String::new();
        for summary in store.list_conversations().map_err(db)? {
            // `find_filter_json` is not exported, as `scope_kind` is not: it holds only a date range and an app id.
            if let Some(value) = store.get_conversation_export(summary.id).map_err(db)? {
                text.push_str(&value.to_string());
                text.push('\n');
                report.conversations += 1;
            }
        }
        w.write(&inside(&folder, "conversations.jsonl")?, &text)?;
    }

    // Routines with their recent runs.
    {
        let mut routines = Vec::new();
        for r in store.list_routines().map_err(db)? {
            let runs = store.recent_routine_runs(r.id, RUNS_PER_ROUTINE).map_err(db)?;
            routines.push(serde_json::json!({ "routine": r, "recent_runs": runs }));
            report.routines += 1;
        }
        let text = serde_json::to_string_pretty(&routines).map_err(|_| ApiError::ProviderFailure)?;
        w.write(&inside(&folder, "routines.json")?, &text)?;
    }

    // Connected Topics as Obsidian Markdown, when there are any.
    if store.data_counts().map_err(db)?.topics > 0 {
        let topics_dir = inside(&folder, "topics")?;
        let topics = crate::topics_export::export(store, &topics_dir, "", now_unix_ms)?;
        report.topics_written = topics.written;
        w.files += topics.written;
    }

    let readme = format!(
        "# Whimbrel export\n\nWritten {}.\n\n\
         - `meetings/`: one Markdown file per meeting with its summary, decisions, action items, open questions, notes and transcript.\n\
         - `captures.jsonl`: screen text, one JSON object per line (time, app, window title, URL, text).\n\
         - `emails.jsonl`, `calendar.jsonl`, `snapshots.jsonl`: the same shape for email, calendar events and slide text.\n\
         - `mcp_items.jsonl`: items a client such as Claude added through MCP, one JSON object per line (what it was, its source, the client that added it, time, title, text, link and people).\n\
         {notes}\
         - `conversations.jsonl`: your Ask conversations with their answers, their citations and, for an answer with numbered sources, the sources it cited (number, kind and id), which provider answered, whether it was answered on this computer and how many items were left out.\n\
         - `routines.json`: your routines and their recent runs.\n\
         - `topics/`: Connected Topics as Obsidian notes, when you have any.\n\n\
         Audio recordings are not copied; they stay in the recordings folder Whimbrel names in Settings.\n",
        rfc3339(now_unix_ms),
        notes = if notes_on() {
            "- `notes.jsonl`: notes you wrote, one JSON object per line (when it was written and last edited, and the text).\n"
        } else {
            ""
        },
    );
    w.write(&inside(&folder, "README.md")?, &readme)?;
    report.files = w.files;
    report.bytes = w.bytes;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use memory::{MeetingStatus, MeetingTrigger, NewCaptureItem, NewEmailItem, NewMeeting, NewTranscriptSegment};

    fn seeded() -> Store {
        let store = Store::open_in_memory().unwrap();
        store
            .insert_capture_record(&[NewCaptureItem {
                device_id: "d".into(),
                ts_unix_ms: 1_700_000_000_000,
                app_bundle_id: "com.apple.Safari".into(),
                window_title: "Falcon notes".into(),
                url: Some("https://example.test/falcon".into()),
                text: "The Falcon budget is 48200 dollars.".into(),
                hash: 1,
                source: "ax".into(),
            }])
            .unwrap();
        let id = store
            .insert_meeting(&NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 1_700_000_000_000,
                end_unix_ms: Some(1_700_001_000_000),
                title: "Falcon / sync: \"planning\"".into(),
                attendees: vec!["Priya <priya@example.test>".into()],
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        store
            .insert_transcript_segments(&[
                NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "SPEAKER_00".into(), text: "Hello.".into() },
                NewTranscriptSegment { meeting_id: id, start_cs: 6_500, speaker_label: "SPEAKER_01".into(), text: "# not a heading".into() },
            ])
            .unwrap();
        // A summary line with a source, and an action item with an owner and due date.
        store
            .update_meeting_summary(id, "t", &["Ship it".to_string()], &["Ana: send the deck (Monday)".to_string()], &[], "p", "m")
            .unwrap();
        let locator = Some(memory::line_source::SourceLocator {
            offset_secs: 65,
            base: memory::line_source::base_fingerprint("Hello."),
            anchor: memory::line_source::anchor_of("# not a heading"),
        });
        let row = |kind, line: &str, owner: Option<&str>, due: Option<&str>, locator| memory::line_source::NewLineSource {
            kind,
            line_text: line.into(),
            owner: owner.map(Into::into),
            due: due.map(Into::into),
            locator,
        };
        store
            .replace_meeting_line_sources(
                id,
                &[
                    row(memory::line_source::LineKind::Decision, "Ship it", None, None, locator.clone()),
                    row(memory::line_source::LineKind::ActionItem, "Ana: send the deck (Monday)", Some("Ana"), Some("Monday"), None),
                ],
                1,
            )
            .unwrap();
        store.add_meeting_marker(id, 12_500, Some("budget decision\n# not a heading"), 1).unwrap();
        store.add_meeting_marker(id, 300, None, 2).unwrap();
        store
            .upsert_email_items(&[NewEmailItem {
                device_id: "d".into(),
                external_id: "m1".into(),
                ts_unix_ms: 1_700_000_000_000,
                from: "Tomas <tomas@example.test>".into(),
                to: "me@example.test".into(),
                subject: "Heron".into(),
                body_text: "Heron deadline moved.".into(),
                gmail_thread_id: "t1".into(),
                account_email: "me@example.test".into(),
                gmail_labels: vec![],
                list_unsubscribe: false,
            }])
            .unwrap();
        store
    }

    fn added(store: &Store, token: i64, label: &str, id: &str, text: &str) {
        let item = memory::mcp_items::NewMcpItem {
            label: label.into(),
            external_id: id.into(),
            kind: "document".into(),
            ts: "2026-11-21T14:03:00Z".into(),
            title: Some("Plan".into()),
            text: text.into(),
            url: None,
            people: vec![memory::mcp_items::McpPerson { name: Some("Ana".into()), email: Some("ana@contoso.com".into()), role: None }],
        };
        { let live: &memory::Store = store; while live.list_mcp_client_tokens().unwrap().len() < 12 { live.insert_mcp_client_token(&memory::NewMcpClientToken { name: "t".into(), token_hash: "h".into(), token_salt: "s".into(), scopes: vec!["write".into()] }).unwrap(); } }
        let w = memory::mcp_items::McpWriter { token_id: token, client_name: format!("Client {token}") };
        let clock = memory::mcp_items::WriteClock { now_unix_ms: 1_795_269_780_000, day_start_unix_ms: 1_795_219_200_000 };
        assert_eq!(store.upsert_mcp_items(&w, &[item], &Default::default(), clock).unwrap().accepted, 1);
    }

    #[test]
    fn a_summary_of_headings_and_bullets_is_kept_in_the_export_and_cannot_make_a_section_heading() {
        let store = seeded();
        let id = store.get_meeting(1).unwrap().unwrap().id;
        store
            .update_meeting_summary(id, "# Notes\n## Pricing\n- Up to **$12**\n  - From March\n#tag", &[], &[], &[], "p", "m")
            .unwrap();
        let m = store.get_meeting(id).unwrap().unwrap();
        let md = meeting_sections(&m, &escape_md);
        assert!(md.contains("## Summary\n\n### Notes\n\n### Pricing\n- Up to $12\n  - From March\n#tag\n"), "{md}");
        assert!(!md.lines().any(|l| l == "# Notes" || l == "## Pricing" || l == "## Notes"), "{md}");
        // A plain summary is escaped whole, as it was.
        store.update_meeting_summary(id, "one\n#two", &[], &[], &[], "p", "m").unwrap();
        let plain = meeting_sections(&store.get_meeting(id).unwrap().unwrap(), &escape_md);
        assert!(plain.contains("one\n\\#two"), "{plain}");
    }

    #[test]
    fn your_data_export_writes_every_added_item_with_provenance() {
        let store = seeded();
        added(&store, 1, "sharepoint-work", "d1", "added text one");
        added(&store, 1, "teams-work", "d2", "added text two");
        added(&store, 7, "sharepoint-work", "d1", "added text three");
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_795_269_780_000).unwrap();
        assert_eq!(report.mcp_items, 3);
        let folder = std::path::PathBuf::from(&report.folder);
        let text = fs::read_to_string(folder.join("mcp_items.jsonl")).unwrap();
        let rows: Vec<serde_json::Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(rows.len(), 3);
        for r in &rows {
            assert_eq!(r["declared_kind"], "document");
            assert!(!r["source_label"].as_str().unwrap().starts_with("mcp:"), "{r}");
            assert!(r["client"].as_str().unwrap().starts_with("Client "));
            assert_eq!(r["ts"], "2026-11-21T14:03:00Z");
            assert_eq!(r["people"][0]["email"], "ana@contoso.com");
        }
        assert_eq!(rows.iter().map(|r| r["source_label"].as_str().unwrap()).collect::<Vec<_>>(), vec!["sharepoint-work", "teams-work", "sharepoint-work"]);
        let readme = fs::read_to_string(folder.join("README.md")).unwrap();
        assert!(readme.contains("- `mcp_items.jsonl`: items a client such as Claude added through MCP, one JSON object per line (what it was, its source, the client that added it, time, title, text, link and people)."), "{readme}");
    }

    #[test]
    fn added_items_are_in_no_other_export_file() {
        let store = seeded();
        added(&store, 1, "teams-work", "d1", "quokkacanary added text");
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_795_269_780_000).unwrap();
        let folder = std::path::PathBuf::from(&report.folder);
        let mut holding = Vec::new();
        for entry in walk(&folder) {
            if fs::read_to_string(&entry).unwrap_or_default().contains("quokkacanary") {
                holding.push(entry.file_name().unwrap().to_string_lossy().into_owned());
            }
        }
        assert_eq!(holding, vec!["mcp_items.jsonl".to_string()]);
    }

    fn walk(dir: &Path) -> Vec<std::path::PathBuf> {
        let mut out = Vec::new();
        for e in fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn data_counts_counts_added_items() {
        let store = seeded();
        assert_eq!(store.data_counts().unwrap().mcp_items, 0);
        added(&store, 1, "teams-work", "d1", "x");
        added(&store, 2, "teams-work", "d1", "y");
        assert_eq!(store.data_counts().unwrap().mcp_items, 2);
        let old: memory::DataCounts = serde_json::from_str(r#"{"captures":1,"transcriptLines":0,"snapshots":0,"emails":0,"calendarEvents":0,"meetings":0,"episodes":0,"threads":0,"conversations":0,"routines":0,"routineRuns":0,"topics":0,"entities":0,"usageRows":0,"liveAlerts":0}"#).unwrap();
        assert_eq!(old.mcp_items, 0, "an older payload without the field still decodes");
    }

    #[test]
    fn counts_cover_every_kind() {
        let store = seeded();
        let c = store.data_counts().unwrap();
        assert_eq!((c.captures, c.transcript_lines, c.emails, c.meetings), (1, 2, 1, 1));
        assert_eq!(c.topics, 0);
    }

    #[test]
    fn the_export_folder_holds_readable_files_and_safe_names() {
        let store = seeded();
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
        assert_eq!((report.meetings, report.transcript_lines, report.captures, report.emails), (1, 2, 1, 1));
        let folder = Path::new(&report.folder);
        assert!(folder.starts_with(dir.path().canonicalize().unwrap()));
        let meetings: Vec<_> = fs::read_dir(folder.join("meetings")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(meetings, vec!["2023-11-14 Falcon sync planning.md"]);
        let md = fs::read_to_string(folder.join("meetings").join(&meetings[0])).unwrap();
        // A hash inside a line is not a heading and stays as spoken.
        assert!(md.contains("[1:05] SPEAKER_01: # not a heading"), "{md}");
        assert!(md.contains("## Transcript\n\n[0:00] SPEAKER_00: Hello."));
        // The moments the user marked, in time order, one line each.
        assert!(md.contains("## Marked moments\n\n- [0:03]\n- [2:05] budget decision \\# not a heading\n"), "{md}");
        // Where the note's lines came from, and an action item's owner and due date.
        assert!(md.contains("## Where the note's lines came from\n\n- Decision: Ship it (from [1:05] SPEAKER_01)\n"), "{md}");
        assert!(md.contains("- Action item: Ana: send the deck (Monday) (owner: Ana, due: Monday)\n"), "{md}");
        assert!(md.contains("attendees: [\"Priya <priya@example.test>\"]"));
        let captures = fs::read_to_string(folder.join("captures.jsonl")).unwrap();
        assert!(captures.contains("\"url\":\"https://example.test/falcon\""));
        let emails = fs::read_to_string(folder.join("emails.jsonl")).unwrap();
        assert!(emails.contains("Heron deadline moved."));
        assert!(fs::read_to_string(folder.join("README.md")).unwrap().contains("Audio recordings are not copied"));
        assert!(folder.join("routines.json").exists() && folder.join("conversations.jsonl").exists());
        assert!(!folder.join("topics").exists());
        assert!(report.files >= 7 && report.bytes > 0);
    }

    /// Finding: an exchange saved with numbered sources keeps what it holds in the export: the saved sources
    /// (number, kind, id), the provider, whether it was answered on this computer and the left-out count.
    #[test]
    fn the_export_holds_the_saved_sources_of_a_new_page_answer_and_leaves_old_exchanges_alone() {
        let store = seeded();
        let conv = store.insert_conversation("Pricing", 1).unwrap();
        store.append_conversation_exchange(conv, "old question", "old answer", "[]", Some("m"), 10).unwrap();
        let sources = [memory::cards::SavedSource { n: 2, kind: "capture".into(), id: 7 }, memory::cards::SavedSource { n: 1, kind: "transcript".into(), id: 9 }];
        store
            .append_conversation_exchange_sourced(&memory::cards::NewSourcedExchange {
                conversation_id: conv,
                query: "new question",
                answer: "new answer [2] [1]",
                sources: &sources,
                model: Some("gemma"),
                provider: Some("ollama"),
                answered_locally: true,
                left_out: 3,
                now_unix_ms: 20,
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
        let text = fs::read_to_string(Path::new(&report.folder).join("conversations.jsonl")).unwrap();
        let line: serde_json::Value = text.lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).find(|v| v["title"] == "Pricing").unwrap();
        let ex = line["exchanges"].as_array().unwrap();
        assert_eq!(ex.len(), 2);
        // The old exchange is exactly what it was: no new keys.
        let keys: std::collections::BTreeSet<&str> = ex[0].as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["answer", "citations_json", "created_at_unix_ms", "id", "model", "query"].into_iter().collect());
        // The new one holds its cited sources, in the order saved, and the three fields.
        assert_eq!(ex[1]["sources"], serde_json::json!([{"n": 2, "kind": "capture", "id": 7}, {"n": 1, "kind": "transcript", "id": 9}]));
        assert_eq!((ex[1]["provider"].as_str(), ex[1]["answered_locally"].as_bool(), ex[1]["left_out"].as_i64()), (Some("ollama"), Some(true), Some(3)));
        assert_eq!(ex[1]["citations_json"], "[]");
    }

    #[test]
    fn the_export_lists_every_held_source_row_even_one_the_note_no_longer_shows() {
        let store = seeded();
        let export = |store: &Store| {
            let dir = tempfile::tempdir().unwrap();
            let report = export_all(store, dir.path(), 1_700_000_000_000).unwrap();
            let folder = Path::new(&report.folder).to_path_buf();
            let name = fs::read_dir(folder.join("meetings")).unwrap().next().unwrap().unwrap().file_name();
            fs::read_to_string(folder.join("meetings").join(name)).unwrap()
        };
        let id = store.get_meeting(1).unwrap().unwrap().id;
        // The person edits the line: its row no longer matches, but it is still held, words and all.
        store.save_meeting_note_overrides(id, None, Some(&["Ship it on Friday".to_string()]), None, 9).unwrap();
        let md = export(&store);
        assert!(!md.contains("Decision: Ship it (from"), "{md}");
        assert!(
            md.contains("## Other source details held on this device") && md.contains("- Decision: Ship it (located by the words \"not a heading\", about 1:05 in)"),
            "{md}"
        );
        // Reset: the source is back in the first section and the row is not listed twice.
        store.reset_meeting_note_draft(id, 10).unwrap();
        let md = export(&store);
        assert!(md.contains("- Decision: Ship it (from [1:05] SPEAKER_01)\n"), "{md}");
        assert!(!md.contains("located by the words"), "{md}");
    }

    #[test]
    fn the_export_prints_the_anchor_of_an_owner_row_whose_source_did_not_resolve_and_of_a_second_row() {
        let store = seeded();
        let id = store.get_meeting(1).unwrap().unwrap().id;
        let row = |kind, line: &str, owner: Option<&str>, words: &str| memory::line_source::NewLineSource {
            kind,
            line_text: line.into(),
            owner: owner.map(Into::into),
            due: None,
            locator: Some(memory::line_source::SourceLocator {
                offset_secs: 65,
                base: memory::line_source::base_fingerprint("Hello."),
                anchor: memory::line_source::anchor_of(words),
            }),
        };
        use memory::line_source::LineKind;
        store
            .replace_meeting_line_sources(
                id,
                &[
                    row(LineKind::ActionItem, "Ana: send the deck (Monday)", Some("Ana"), "words that no line of the meeting holds"),
                    row(LineKind::Decision, "Ship it", None, "# not a heading"),
                    row(LineKind::Decision, "Ship it", None, "second row same line text"),
                ],
                1,
            )
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
        let folder = Path::new(&report.folder).to_path_buf();
        let name = fs::read_dir(folder.join("meetings")).unwrap().next().unwrap().unwrap().file_name();
        let md = fs::read_to_string(folder.join("meetings").join(name)).unwrap();
        assert!(md.contains("words that no line of the meeting holds"), "{md}");
        assert!(md.contains("second row same line text"), "{md}");
        assert!(!md.contains("located by the words \"not a heading\""), "the shown row is not listed twice: {md}");
    }

    #[cfg(unix)]
    #[test]
    fn the_export_folder_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let store = seeded();
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
        let folder = Path::new(&report.folder);
        let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(folder), 0o700);
        assert_eq!(mode(&folder.join("meetings")), 0o700);
        assert_eq!(mode(&folder.join("README.md")), 0o600);
        assert_eq!(mode(&folder.join("emails.jsonl")), 0o600);
    }

    #[test]
    fn stems_drop_everything_but_letters_digits_and_dashes() {
        assert_eq!(file_stem("../../etc/passwd"), "etc passwd");
        assert_eq!(file_stem("Falcon / sync: \"planning\""), "Falcon sync planning");
        assert_eq!(file_stem("   "), "untitled");
        assert!(file_stem(&"x".repeat(500)).chars().count() <= MAX_STEM_CHARS);
    }

    #[test]
    fn two_meetings_with_the_same_title_and_day_get_distinct_files() {
        let store = seeded();
        store
            .insert_meeting(&NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 1_700_000_500_000,
                end_unix_ms: None,
                title: "Falcon / sync: \"planning\"".into(),
                attendees: vec![],
                trigger: MeetingTrigger::Manual,
                audio_path: None,
                status: MeetingStatus::Completed,
            })
            .unwrap();
        let dir = tempfile::tempdir().unwrap();
        let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
        assert_eq!(report.meetings, 2);
        let mut names: Vec<_> = fs::read_dir(Path::new(&report.folder).join("meetings")).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, vec!["2023-11-14 Falcon sync planning (2).md", "2023-11-14 Falcon sync planning.md"]);
    }

    /// Notes are exported as typed only while the switch is on; off, the export is as it was before notes.
    #[test]
    fn the_export_holds_notes_only_while_the_switch_is_on() {
        let store = Store::open_in_memory().unwrap();
        store.create_note("Walrus list\nwalrus pricing ideas", "dev-a", 1_700_000_000_000).unwrap();
        let export = |on: bool| {
            NOTES_ON.with(|c| c.set(Some(on)));
            let dir = tempfile::tempdir().unwrap();
            let report = export_all(&store, dir.path(), 1_700_000_000_000).unwrap();
            let folder = Path::new(&report.folder).to_path_buf();
            let readme = fs::read_to_string(folder.join("README.md")).unwrap();
            (report.notes, fs::read_to_string(folder.join("notes.jsonl")).ok(), readme)
        };
        let (count, file, readme) = export(true);
        assert_eq!(count, 1);
        assert!(file.unwrap().contains("walrus pricing ideas"));
        assert!(readme.contains("notes.jsonl"));
        let (count, file, readme) = export(false);
        assert_eq!((count, file), (0, None));
        assert!(!readme.contains("notes.jsonl") && !readme.contains("notes you wrote"), "{readme}");
    }
}
