//! The context an end-of-day recap (and the weekly digest) is written from.
//!
//! The general window retrieval ([`crate::gather_and_assemble_context_for_window`]) is built for a
//! question: with no query it ranks a window's captures newest first and packs them into a budget
//! of about 1,500 tokens, so a recap that ran at 17:30 saw the last hour or two of the day and
//! nothing of the morning's meetings. A recap needs the opposite: the whole window, every meeting
//! in it, and a sample of the screen spread over its hours.
//!
//! [`gather_recap_context`] builds that, in this order:
//!
//! 1. every meeting of the window (its summary, decisions, action items and open questions),
//! 2. transcript excerpts of those meetings, in whatever room is left after the screen sample,
//! 3. screen-activity episode summaries, waiting email threads and a few routine results,
//! 4. a sample of captures spread over the window: bucketed per hour (per day for a week), each
//!    bucket keeping its few most-used windows, one capture per app and window, near-duplicates
//!    dropped, and system or tool chrome (Activity Monitor, permission and approval prompts) left out.
//!
//! Every item passes [`ContextFilter::keeps`] exactly as the general retrieval's items do, before it
//! is ranked or counted against the budget, so an excluded client's material never reaches a prompt.
//! The caller still runs `limited_use::filter_context_in` on the result.

use crate::{context_window_tokens, ContextFilter, ContextItem, Provider};
use chrono::{DateTime, Local, TimeZone};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Characters one token is assumed to cost. Screen text (terminals, code) tokenizes worse than
/// prose, so this is the conservative figure ([`crate::CONTEXT_CHARS_PER_TOKEN_ESTIMATE`]).
const CHARS_PER_TOKEN: usize = crate::CONTEXT_CHARS_PER_TOKEN_ESTIMATE;

/// The most input a recap spends, in tokens: whole-day coverage on a hosted model. A day is
/// 20-40k tokens of useful sample; this is the low-middle of that and costs a few cents on the
/// hosted models. The spend cap and per-provider budgets are checked before the call, as for
/// every routine.
pub const RECAP_MAX_BUDGET_TOKENS: usize = 24_000;
/// The least a recap is given, whatever the provider's window.
const RECAP_MIN_BUDGET_TOKENS: usize = 3_000;
/// Tokens kept back from a provider's window for the prompt's own instructions and the answer.
const RECAP_RESERVE_TOKENS: usize = 5_000;

/// How much recap input `provider`'s window can take: [`RECAP_MAX_BUDGET_TOKENS`], less on a
/// local model whose window is smaller (Ollama asks for 16k, the bundled model has 8k).
pub fn recap_budget_tokens(provider: Provider) -> usize {
    context_window_tokens(provider)
        .saturating_sub(RECAP_RESERVE_TOKENS)
        .clamp(RECAP_MIN_BUDGET_TOKENS, RECAP_MAX_BUDGET_TOKENS)
}

/// What a recap reads and how it spreads it over the window.
#[derive(Debug, Clone)]
pub struct RecapPlan {
    pub start_unix_ms: i64,
    pub end_unix_ms: i64,
    /// Input budget in tokens ([`recap_budget_tokens`]).
    pub budget_tokens: usize,
    /// Width of one sampling bucket: an hour for a day, a day for a week.
    pub bucket_ms: i64,
    /// Most captures kept from one bucket.
    pub per_bucket: usize,
    /// Most characters kept from one capture.
    pub capture_chars: usize,
    /// Most episode summaries kept.
    pub max_episodes: usize,
    /// Most routine results kept.
    pub max_routine_runs: usize,
    /// Label a capture's time with its weekday too (a week's sample).
    pub weekday_labels: bool,
    /// Which kinds of material are read at all. Everything for the built-in routines; a custom
    /// routine reads only what the person chose, and an unchosen kind is never queried.
    pub sources: RecapSources,
    /// When set, only these meetings (and their transcripts) are read: an after-meeting routine's.
    pub only_meetings: Option<Vec<i64>>,
}

/// The kinds of material [`gather_recap_context`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecapSources {
    /// Meeting summaries, decisions, action items and open questions.
    pub meetings: bool,
    /// Transcript excerpts of the window's meetings.
    pub transcripts: bool,
    /// Screen activity: episode summaries and the capture sample.
    pub screen: bool,
    /// Waiting email threads.
    pub threads: bool,
    /// Earlier routine results.
    pub routine_runs: bool,
}

impl RecapSources {
    pub const ALL: RecapSources = RecapSources { meetings: true, transcripts: true, screen: true, threads: true, routine_runs: true };
    pub const NONE: RecapSources = RecapSources { meetings: false, transcripts: false, screen: false, threads: false, routine_runs: false };
}

impl Default for RecapSources {
    fn default() -> Self {
        Self::ALL
    }
}

impl RecapPlan {
    /// One local day (or part of one): hourly buckets.
    pub fn day(start_unix_ms: i64, end_unix_ms: i64, budget_tokens: usize) -> Self {
        Self {
            start_unix_ms,
            end_unix_ms,
            budget_tokens,
            bucket_ms: 60 * 60 * 1000,
            per_bucket: 6,
            capture_chars: 900,
            max_episodes: 30,
            max_routine_runs: 6,
            weekday_labels: false,
            sources: RecapSources::ALL,
            only_meetings: None,
        }
    }

    /// A week: daily buckets, more kept from each.
    pub fn week(start_unix_ms: i64, end_unix_ms: i64, budget_tokens: usize) -> Self {
        Self {
            start_unix_ms,
            end_unix_ms,
            budget_tokens,
            bucket_ms: 24 * 60 * 60 * 1000,
            per_bucket: 24,
            capture_chars: 700,
            max_episodes: 70,
            max_routine_runs: 21,
            weekday_labels: true,
            sources: RecapSources::ALL,
            only_meetings: None,
        }
    }
}

/// The share of the budget the structured items (meeting summaries, episodes, threads, routine
/// results) may take; the rest is the screen sample and transcript excerpts.
const STRUCTURED_SHARE_PERCENT: usize = 50;
/// The share of what is left after those that the screen sample takes when there are transcripts
/// to fit too.
const CAPTURE_SHARE_PERCENT: usize = 70;
/// One meeting's summary text is cut here.
const MEETING_SUMMARY_CHARS: usize = 2_500;
/// One episode, thread or routine result is cut here.
const STRUCTURED_ITEM_CHARS: usize = 600;
/// Most notes read for one recap.
const MAX_NOTES: usize = 20;
/// A capture with fewer non-space characters than this once chrome lines are removed says nothing.
const MIN_CAPTURE_CHARS: usize = 10;
/// How much of a capture's start has to match an earlier pick for it to count as a repeat.
const DUPLICATE_PREFIX_CHARS: usize = 160;
/// Fewest characters worth a packing attempt.
const SMALLEST_USEFUL_ITEM: usize = 120;

/// The context for `plan`'s window; see the module doc.
pub fn gather_recap_context(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Vec<ContextItem> {
    let budget = plan.budget_tokens.max(RECAP_MIN_BUDGET_TOKENS) * CHARS_PER_TOKEN;
    let structured_cap = budget * STRUCTURED_SHARE_PERCENT / 100;
    let mut structured_used = 0usize;

    let src = plan.sources;
    // 1. Every meeting of the window. The meetings are looked up for transcripts too; their summaries
    // go in only when meetings are a source.
    let meetings = if src.meetings || src.transcripts {
        meeting_summaries(store, plan, filter)
    } else {
        Meetings { items: Vec::new(), without_summary: HashSet::new(), all_ids: Vec::new() }
    };
    let meeting_items = if src.meetings {
        take_within(meetings.items, structured_cap, &mut structured_used)
    } else {
        Vec::new()
    };

    // 3. Notes (for a reader that gets them), episodes, waiting threads, routine results.
    let mut background: Vec<ContextItem> = Vec::new();
    if filter.reads_notes() {
        background.extend(take_within(note_items(store, plan, filter), structured_cap, &mut structured_used));
    }
    if src.screen {
        background.extend(take_within(episode_items(store, plan, filter), structured_cap, &mut structured_used));
    }
    if src.threads {
        background.extend(take_within(thread_items(store, plan, filter), structured_cap, &mut structured_used));
    }
    if src.routine_runs {
        background.extend(take_within(routine_run_items(store, plan, filter), structured_cap, &mut structured_used));
    }

    // 2 and 4 share what is left.
    let remaining = budget.saturating_sub(structured_used);
    let transcripts = if src.transcripts {
        // A meeting with no summary in the prompt (none written, or summaries not chosen) gets more room.
        let without_summary: HashSet<i64> =
            if src.meetings { meetings.without_summary.clone() } else { meetings.all_ids.iter().copied().collect() };
        transcript_candidates(store, plan, &without_summary, &meetings.all_ids, filter)
    } else {
        Vec::new()
    };
    let capture_budget = if transcripts.is_empty() { remaining } else { remaining * CAPTURE_SHARE_PERCENT / 100 };
    let (captures, captures_used) = if src.screen { sample_captures(store, plan, filter, capture_budget) } else { (Vec::new(), 0) };
    let transcript_items = pack_transcripts(transcripts, remaining.saturating_sub(captures_used), filter);

    let mut out = meeting_items;
    out.extend(transcript_items);
    out.extend(background);
    out.extend(captures);
    out
}

/// Packs `items` in order while the running total stays within `cap`.
fn take_within(items: Vec<ContextItem>, cap: usize, used: &mut usize) -> Vec<ContextItem> {
    let mut out = Vec::new();
    for item in items {
        let len = item.prompt_text().len();
        if *used + len > cap {
            continue;
        }
        *used += len;
        out.push(item);
    }
    out
}

/// `text` cut to `max` characters at a character boundary, with an ellipsis when it was cut.
fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let cut: String = text.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// `text` cut to `max` characters keeping both ends (a terminal's newest lines are at the bottom,
/// a document's heading at the top).
fn clip_ends(text: &str, max: usize) -> String {
    let n = text.chars().count();
    if n <= max {
        return text.to_string();
    }
    let head_len = max * 2 / 3;
    let tail_len = max.saturating_sub(head_len).saturating_sub(3);
    let head: String = text.chars().take(head_len).collect();
    let tail: String = text.chars().skip(n - tail_len).collect();
    format!("{} … {}", head.trim_end(), tail.trim_start())
}

fn local_time(ts_unix_ms: i64) -> Option<DateTime<Local>> {
    Local.timestamp_millis_opt(ts_unix_ms).single()
}

fn hhmm(ts_unix_ms: i64) -> String {
    local_time(ts_unix_ms).map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

fn stamp(ts_unix_ms: i64, weekday: bool) -> String {
    match (local_time(ts_unix_ms), weekday) {
        (Some(t), true) => t.format("%a %H:%M").to_string(),
        (Some(t), false) => t.format("%H:%M").to_string(),
        (None, _) => String::new(),
    }
}

// ---- meetings ---------------------------------------------------------------------------------

struct Meetings {
    items: Vec<ContextItem>,
    /// Meetings with no summary text, whose transcript is worth more room.
    without_summary: HashSet<i64>,
    /// Every meeting of the window that passed the filter.
    all_ids: Vec<i64>,
}

fn meeting_summaries(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Meetings {
    let found = store.meetings_starting_between(plan.start_unix_ms, plan.end_unix_ms).unwrap_or_default();
    // Newest first in, one entry per call (the same call recorded on two devices counts once).
    let mut found: Vec<memory::Meeting> = memory::copies::group_copies(found).into_iter().map(|g| g.meeting).collect();
    found.sort_by_key(|m| m.start_unix_ms);

    let mut out = Meetings { items: Vec::new(), without_summary: HashSet::new(), all_ids: Vec::new() };
    for m in found {
        if plan.only_meetings.as_ref().is_some_and(|only| !only.contains(&m.id)) {
            continue;
        }
        if filter.excludes_meeting(m.id, &m.title, &m.attendees) {
            continue;
        }
        let mut parts: Vec<String> = Vec::new();
        if let Some(tldr) = m.summary_tldr.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            parts.push(tldr.to_string());
        }
        for (label, list) in [
            ("Decisions", &m.summary_decisions),
            ("Action items", &m.summary_action_items),
            ("Open questions", &m.summary_open_questions),
        ] {
            let list: Vec<&str> = list.iter().map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
            if !list.is_empty() {
                parts.push(format!("{label}: {}", list.join("; ")));
            }
        }
        let has_summary = !parts.is_empty();
        if !has_summary {
            if let Some(notes) = m.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
                parts.push(format!("Notes: {}", clip(notes, 800)));
            }
        }
        if parts.is_empty() {
            parts.push("(no summary was written for this meeting)".to_string());
        }
        let when = match m.end_unix_ms {
            Some(end) => format!("{}-{}", stamp(m.start_unix_ms, plan.weekday_labels), hhmm(end)),
            None => stamp(m.start_unix_ms, plan.weekday_labels),
        };
        filter.note_meeting(store, m.id);
        let item = ContextItem::Transcript(memory::MeetingTranscriptSegment {
            id: -m.id,
            meeting_id: m.id,
            meeting_title: m.title.clone(),
            start_cs: 0,
            speaker_label: "summary".to_string(),
            text: clip(&format!("[{when}] {}", parts.join("\n")), MEETING_SUMMARY_CHARS),
        });
        if !filter.keeps(&item) {
            continue;
        }
        out.all_ids.push(m.id);
        if !has_summary {
            out.without_summary.insert(m.id);
        }
        out.items.push(item);
    }
    out
}

// ---- episodes, threads, routine results -------------------------------------------------------

/// An episode with no summary, one in a system app, or the one-line "Briefly viewed ..." a passing
/// glance gets says nothing about the day.
fn episode_is_noise(e: &memory::Episode) -> bool {
    is_chrome_app(&e.app_bundle_id)
        || e.summary.as_deref().map(str::trim).is_none_or(|s| s.is_empty() || s.starts_with("Briefly viewed"))
}

fn episode_items(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Vec<ContextItem> {
    let mut episodes = store.episodes_in_window(plan.start_unix_ms, plan.end_unix_ms, 400).unwrap_or_default();
    episodes.sort_by_key(|e| e.start_ts_unix_ms);
    let mut kept: Vec<memory::Episode> = episodes
        .into_iter()
        .filter(|e| !episode_is_noise(e))
        .filter(|e| filter.keeps(&ContextItem::Episode(e.clone())))
        .collect();
    // Over the cap: every k-th, so the whole window stays represented.
    if plan.max_episodes > 0 && kept.len() > plan.max_episodes {
        let stride = kept.len() as f64 / plan.max_episodes as f64;
        kept = (0..plan.max_episodes).map(|i| kept[(i as f64 * stride) as usize].clone()).collect();
    }
    kept.into_iter()
        .map(|mut e| {
            let summary = e.summary.take().unwrap_or_default();
            e.summary = Some(format!("[{}] {}", stamp(e.start_ts_unix_ms, plan.weekday_labels), clip(summary.trim(), STRUCTURED_ITEM_CHARS)));
            ContextItem::Episode(e)
        })
        .collect()
}

/// Notes last edited in the window, newest first, each cut as a meeting's summary is.
fn note_items(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Vec<ContextItem> {
    store
        .notes_in_window(plan.start_unix_ms, plan.end_unix_ms, MAX_NOTES)
        .unwrap_or_default()
        .into_iter()
        .filter(|n| filter.keeps(&ContextItem::Note(n.clone())))
        .map(|mut n| {
            n.text = format!("[{}] {}", stamp(n.ts_unix_ms, plan.weekday_labels), clip(n.text.trim(), MEETING_SUMMARY_CHARS));
            ContextItem::Note(n)
        })
        .collect()
}

fn thread_items(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Vec<ContextItem> {
    store
        .threads_needing_attention_in_window(plan.start_unix_ms, plan.end_unix_ms, 10)
        .unwrap_or_default()
        .into_iter()
        .filter(|t| filter.keeps(&ContextItem::Thread(t.clone())))
        .map(|mut t| {
            if let Some(s) = t.summary.take() {
                t.summary = Some(clip(s.trim(), STRUCTURED_ITEM_CHARS));
            }
            ContextItem::Thread(t)
        })
        .collect()
}

fn routine_run_items(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter) -> Vec<ContextItem> {
    store
        .routine_runs_in_window(plan.start_unix_ms, plan.end_unix_ms, plan.max_routine_runs)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| filter.keeps(&ContextItem::RoutineRun(r.clone())))
        .map(|mut r| {
            r.output_summary = clip(r.output_summary.trim(), STRUCTURED_ITEM_CHARS);
            ContextItem::RoutineRun(r)
        })
        .collect()
}

// ---- transcripts ------------------------------------------------------------------------------

struct TranscriptCandidate {
    meeting_id: i64,
    title: String,
    first_segment_id: i64,
    /// `Speaker: text` lines in order.
    lines: Vec<String>,
    /// Counts double when the meeting has no summary.
    weight: usize,
}

fn transcript_candidates(
    store: &memory::Store,
    plan: &RecapPlan,
    without_summary: &HashSet<i64>,
    meeting_ids: &[i64],
    filter: &ContextFilter,
) -> Vec<TranscriptCandidate> {
    if meeting_ids.is_empty() {
        return Vec::new();
    }
    let wanted: HashSet<i64> = meeting_ids.iter().copied().collect();
    let mut by_meeting: HashMap<i64, TranscriptCandidate> = HashMap::new();
    let mut order: Vec<i64> = Vec::new();
    for (seg, _ts) in store.transcript_segments_in_window(plan.start_unix_ms, plan.end_unix_ms).unwrap_or_default() {
        if !wanted.contains(&seg.meeting_id) || seg.text.trim().is_empty() {
            continue;
        }
        // Each line is checked on its own, as the general retrieval checks each segment.
        let item = ContextItem::Transcript(seg);
        if !filter.keeps(&item) {
            continue;
        }
        let ContextItem::Transcript(seg) = item else { continue };
        let entry = by_meeting.entry(seg.meeting_id).or_insert_with(|| {
            order.push(seg.meeting_id);
            TranscriptCandidate {
                meeting_id: seg.meeting_id,
                title: seg.meeting_title.clone(),
                first_segment_id: seg.id,
                lines: Vec::new(),
                weight: if without_summary.contains(&seg.meeting_id) { 2 } else { 1 },
            }
        });
        entry.lines.push(format!("{}: {}", seg.speaker_label.trim(), seg.text.trim()));
    }
    order.into_iter().filter_map(|id| by_meeting.remove(&id)).collect()
}

/// One excerpt per meeting: lines evenly spaced through the meeting until the meeting's share of
/// `room` is used, so a long meeting is sampled from start to end rather than cut after its first
/// minutes.
fn pack_transcripts(candidates: Vec<TranscriptCandidate>, room: usize, filter: &ContextFilter) -> Vec<ContextItem> {
    if candidates.is_empty() || room < SMALLEST_USEFUL_ITEM {
        return Vec::new();
    }
    let total_weight: usize = candidates.iter().map(|c| c.weight).sum();
    let mut out = Vec::new();
    for c in candidates {
        let share = room * c.weight / total_weight.max(1);
        if share < SMALLEST_USEFUL_ITEM {
            continue;
        }
        let total_chars: usize = c.lines.iter().map(|l| l.len() + 1).sum();
        // Every k-th line when the whole transcript does not fit.
        let step = if total_chars <= share { 1 } else { total_chars.div_ceil(share) };
        let mut text = String::new();
        for (i, line) in c.lines.iter().enumerate() {
            if i % step != 0 {
                continue;
            }
            let line = clip(line, 400);
            if text.len() + line.len() + 1 > share {
                break;
            }
            text.push_str(&line);
            text.push('\n');
        }
        if text.trim().is_empty() {
            continue;
        }
        let item = ContextItem::Transcript(memory::MeetingTranscriptSegment {
            id: c.first_segment_id,
            meeting_id: c.meeting_id,
            meeting_title: c.title,
            start_cs: 0,
            speaker_label: "transcript excerpt".to_string(),
            text: text.trim_end().to_string(),
        });
        if filter.keeps(&item) {
            out.push(item);
        }
    }
    out
}

// ---- captures ---------------------------------------------------------------------------------

/// Apps that are the system's own chrome: process lists, password and permission dialogs, the
/// login window, notification banners. Compared lowercase and whole: an app that merely has
/// "helper" in its name (Steam's windows run in one) is not chrome.
const CHROME_APPS: &[&str] = &[
    "com.apple.activitymonitor",
    "com.apple.securityagent",
    "com.apple.loginwindow",
    "com.apple.dock",
    "com.apple.controlcenter",
    "com.apple.notificationcenterui",
    "com.apple.usernotificationcenter",
    "com.apple.screencaptureui",
    "com.apple.systemuiserver",
    "taskmgr.exe",
    "consent.exe",
    "logonui.exe",
    "lockapp.exe",
    "searchhost.exe",
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "textinputhost.exe",
];

/// Phrases that make a line terminal-agent or tool UI rather than something the person did: an
/// approval or permission prompt, its answer choices, and the status-bar hints around it. A line is
/// dropped when it contains one (compared lowercase).
const CHROME_LINE_PHRASES: &[&str] = &[
    "pending user approval",
    "pending approval",
    "waiting for approval",
    "waiting for your approval",
    "awaiting approval",
    "awaiting your approval",
    "requires approval",
    "needs your approval",
    "approve this command",
    "allow this command",
    "do you want to proceed?",
    "do you want to allow",
    "do you want to make this edit",
    "do you want to run",
    "allow once",
    "always allow",
    "allow always",
    "yes, and don't ask again",
    "yes, allow all edits",
    "no, and tell claude what to do differently",
    "esc to interrupt",
    "esc to cancel",
    "shift+tab to cycle",
    "ctrl+c to exit",
    "? for shortcuts",
    "bypass permissions on",
    "auto-accept edits on",
    "(y/n)",
    "[y/n]",
    "press enter to continue",
];

/// Whether a capture of `app` is system chrome and says nothing about the person's day.
pub fn is_chrome_app(app: &str) -> bool {
    let app = app.trim().to_lowercase();
    CHROME_APPS.contains(&app.as_str())
}

fn is_chrome_line(line: &str) -> bool {
    is_chrome_text(line)
}

/// Whether `text` carries an approval-prompt or tool-hint phrase ([`CHROME_LINE_PHRASES`]).
pub(crate) fn is_chrome_text(text: &str) -> bool {
    let lower = text.to_lowercase();
    CHROME_LINE_PHRASES.iter().any(|p| lower.contains(p))
}

/// `text` without its approval-prompt and tool-hint lines, blank lines and trailing spaces. What is
/// left is what the person was looking at; empty when the whole capture was chrome.
pub fn scrub_capture_text(text: &str) -> String {
    text.lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty() && !is_chrome_line(l))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The capture's text a recap keeps, or `None` when the capture is only system or tool chrome.
pub fn recap_text_of(c: &memory::CaptureItem) -> Option<String> {
    if is_chrome_app(&c.app_bundle_id) {
        return None;
    }
    let cleaned = scrub_capture_text(&c.text);
    (cleaned.chars().filter(|ch| !ch.is_whitespace()).count() >= MIN_CAPTURE_CHARS).then_some(cleaned)
}

fn normalized_prefix(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").to_lowercase().chars().take(DUPLICATE_PREFIX_CHARS).collect()
}

struct Candidate {
    capture: memory::CaptureItem,
    cleaned: String,
}

/// The sampled captures, in time order, and the characters they use.
fn sample_captures(store: &memory::Store, plan: &RecapPlan, filter: &ContextFilter, budget: usize) -> (Vec<ContextItem>, usize) {
    let bucket_ms = plan.bucket_ms.max(1);
    // bucket -> (app, window) -> (uses, the richest capture). Only buckets that hold a capture
    // exist, so a window as wide as "everything" (start 0, end i64::MAX) costs nothing extra.
    let mut grouped: BTreeMap<usize, HashMap<(String, String), (usize, Candidate)>> = BTreeMap::new();

    for c in store.timeline_range(plan.start_unix_ms, plan.end_unix_ms).unwrap_or_default() {
        let Some(cleaned) = recap_text_of(&c) else { continue };
        // The general rule, on the whole capture, before it can take a slot or budget.
        let item = ContextItem::Capture(c);
        if !filter.keeps(&item) {
            continue;
        }
        let ContextItem::Capture(c) = item else { continue };
        let bucket = ((c.ts_unix_ms - plan.start_unix_ms).max(0) / bucket_ms) as usize;
        let key = (c.app_bundle_id.clone(), c.window_title.trim().to_lowercase());
        match grouped.entry(bucket).or_default().entry(key) {
            std::collections::hash_map::Entry::Vacant(v) => {
                v.insert((1, Candidate { capture: c, cleaned }));
            }
            std::collections::hash_map::Entry::Occupied(mut o) => {
                let (uses, best) = o.get_mut();
                *uses += 1;
                if cleaned.len() >= best.cleaned.len() {
                    *best = Candidate { capture: c, cleaned };
                }
            }
        }
    }

    // Per bucket: the most-used windows first (time spent), ties by time.
    let ranked: Vec<Vec<Candidate>> = grouped
        .into_values()
        .map(|g| {
            let mut v: Vec<(usize, Candidate)> = g.into_values().collect();
            v.sort_by(|a, b| {
                b.0.cmp(&a.0)
                    .then(a.1.capture.ts_unix_ms.cmp(&b.1.capture.ts_unix_ms))
                    .then(a.1.capture.id.cmp(&b.1.capture.id))
            });
            v.into_iter().take(plan.per_bucket).map(|(_, c)| c).collect()
        })
        .collect();

    // A budget too small for every hour's first pick shrinks each pick rather than dropping the
    // later hours: the whole window stays represented, thinner.
    let active = ranked.iter().filter(|b| !b.is_empty()).count().max(1);
    let per_item_chars = (budget / active).saturating_sub(60).max(150).min(plan.capture_chars);

    // Round robin: every bucket's first pick before any bucket's second, so a long busy stretch
    // cannot crowd out a quiet morning when the budget runs short.
    let mut chosen: Vec<memory::CaptureItem> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut used = 0usize;
    let mut bucket_has_pick = vec![false; ranked.len()];
    'rounds: for rank in 0..plan.per_bucket {
        let mut any = false;
        for (bucket_index, bucket) in ranked.iter().enumerate() {
            let Some(cand) = bucket.get(rank) else { continue };
            any = true;
            if !seen.insert(normalized_prefix(&cand.cleaned)) {
                continue;
            }
            let title = cand.capture.window_title.trim();
            let body = clip_ends(&cand.cleaned, per_item_chars);
            let when = stamp(cand.capture.ts_unix_ms, plan.weekday_labels);
            let text = if title.is_empty() { format!("[{when}] {body}") } else { format!("[{when}] {}: {body}", clip(title, 120)) };
            if used + text.len() > budget {
                if budget.saturating_sub(used) < SMALLEST_USEFUL_ITEM {
                    break 'rounds;
                }
                continue;
            }
            used += text.len();
            bucket_has_pick[bucket_index] = true;
            let mut kept = cand.capture.clone();
            kept.text = text;
            chosen.push(kept);
        }
        if !any {
            break;
        }
    }
    // An hour whose every window repeats what an earlier hour already showed (the same screen left
    // open) still gets a one-line note, so the recap knows the hour was active and on what.
    for (bucket_index, bucket) in ranked.iter().enumerate() {
        let (false, Some(cand)) = (bucket_has_pick[bucket_index], bucket.first()) else { continue };
        let title = cand.capture.window_title.trim();
        let what = if title.is_empty() { cand.capture.app_bundle_id.as_str() } else { title };
        let text = format!("[{}] {}: unchanged, still showing what it showed earlier", stamp(cand.capture.ts_unix_ms, plan.weekday_labels), clip(what, 120));
        if used + text.len() > budget {
            continue;
        }
        used += text.len();
        let mut kept = cand.capture.clone();
        kept.text = text;
        chosen.push(kept);
    }
    chosen.sort_by(|a, b| a.ts_unix_ms.cmp(&b.ts_unix_ms).then(a.id.cmp(&b.id)));
    (chosen.into_iter().map(ContextItem::Capture).collect(), used)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 60 * 60 * 1000;

    fn local_ms(h: u32, m: u32) -> i64 {
        Local.with_ymd_and_hms(2026, 11, 26, h, m, 0).unwrap().timestamp_millis()
    }

    fn day() -> (i64, i64) {
        (local_ms(0, 0), local_ms(0, 0) + 24 * HOUR)
    }

    fn capture(store: &memory::Store, ts: i64, app: &str, title: &str, text: &str, hash: i64) {
        store
            .insert_capture_item(&memory::NewCaptureItem {
                device_id: "dev".to_string(),
                ts_unix_ms: ts,
                app_bundle_id: app.to_string(),
                window_title: title.to_string(),
                url: None,
                text: text.to_string(),
                hash,
                source: "ax".to_string(),
            })
            .unwrap();
    }

    fn meeting(store: &memory::Store, title: &str, start: i64, summary: Option<&str>) -> i64 {
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "dev".to_string(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.to_string(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store.complete_meeting(id, start + HOUR / 2, None).unwrap();
        if let Some(s) = summary {
            store
                .update_meeting_summary(id, s, &["Ship 0.9.86 on Friday".to_string()], &["Mike to write the changelog".to_string()], &[], "p", "m")
                .unwrap();
        }
        id
    }

    fn texts(items: &[ContextItem]) -> String {
        items.iter().map(|i| format!("{} :: {}", i.display_label(), i.text())).collect::<Vec<_>>().join("\n")
    }

    fn plan(budget_tokens: usize) -> RecapPlan {
        let (s, e) = day();
        RecapPlan::day(s, e, budget_tokens)
    }

    /// Only a reader that asks for notes gets them, whichever retrieval it uses. Routines, the live draft and Claude do not ask.
    #[test]
    fn notes_reach_only_a_reader_that_asks_for_them() {
        let store = memory::Store::open_in_memory().unwrap();
        let (start, end) = day();
        let long = format!("Plover budget\n{} the plover invoice is 412 euros {}", "filler words ".repeat(4_000), "more filler ".repeat(3_000));
        store.create_note(&long, "pc-1", local_ms(9, 0)).unwrap();
        let bounds = memory::find::FindFilter { start_unix_ms: Some(start), end_unix_ms: Some(end), ..Default::default() };
        let q = "plover invoice";
        let reads = |f: &ContextFilter| {
            let scope = store.scope_ctx(&bounds).unwrap();
            [
                ("recap", gather_recap_context(&store, &plan(4_000), f)),
                ("ask", crate::gather_and_assemble_context(&store, q, end, 10, true, true, f)),
                ("window", crate::gather_and_assemble_context_for_window(&store, q, end, start, end, 10, true, f)),
                ("scoped", crate::scoped::gather_and_assemble_context_scoped(&store, q, end, 10, true, true, f, &scope, crate::CONTEXT_BUDGET_TOKENS).unwrap()),
                ("scoped window", crate::scoped::gather_and_assemble_context_for_window_scoped(&store, end, start, end, 10, true, f, &scope).unwrap()),
                ("day", crate::day_ask::gather_day_ask_context(&store, q, end, start, end, 10, 8_000, f).unwrap()),
            ]
        };
        for (name, items) in reads(&ContextFilter::none()) {
            assert!(items.iter().all(|i| !matches!(i, ContextItem::Note(_))), "{name} did not ask for notes");
        }
        for (name, items) in reads(&ContextFilter::none().with_notes()) {
            let note = items.iter().find(|i| matches!(i, ContextItem::Note(_))).unwrap_or_else(|| panic!("{name} finds the note, long as it is"));
            assert_eq!(note.display_label(), "note \"Plover budget\"", "{name}");
            if ["ask", "window", "scoped", "day"].contains(&name) {
                assert!(note.text().contains("412 euros"), "{name} keeps the part that matches");
            }
            assert!(!note.is_google_user_data());
        }
        let closed = ContextFilter::closed();
        let note = ContextItem::Note(store.search_notes(q, false, 1).unwrap().remove(0));
        assert!(!closed.keeps(&note));
        assert_eq!(closed.left_out(), 0, "a reader without notes does not count one as a client's");
        assert!(ContextFilter::noting(ContextFilter::closed().with_notes()).with_notes().keeps(&note));
    }

    #[test]
    fn an_early_meeting_and_morning_work_reach_a_recap_that_runs_at_half_past_five() {
        let store = memory::Store::open_in_memory().unwrap();
        meeting(&store, "Roadmap sync", local_ms(8, 0), Some("Agreed the roadmap for December."));
        capture(&store, local_ms(9, 5), "com.apple.Xcode", "Router.swift", "morning work on the Router refactor and its tests", 1);
        // A busy afternoon, many captures, newer than everything in the morning.
        for i in 0..400i64 {
            capture(
                &store,
                local_ms(13, 0) + i * 20_000,
                "com.todesktop.230313mzl4w4u92",
                &format!("Cursor window {}", i % 7),
                &format!("afternoon editing pass number {i} {}", "lorem ipsum ".repeat(60)),
                1_000 + i,
            );
        }
        let (s, _) = day();
        // The recap's window ends at 17:30.
        let p = RecapPlan::day(s, local_ms(17, 30), 4_000);
        let items = gather_recap_context(&store, &p, &ContextFilter::none());
        let all = texts(&items);
        assert!(all.contains("Roadmap sync"), "the 08:00 meeting is in: {all}");
        assert!(all.contains("Agreed the roadmap for December."), "its summary is in");
        assert!(all.contains("Ship 0.9.86 on Friday"), "its decisions are in");
        assert!(all.contains("morning work on the Router refactor"), "morning work is in even under a small budget");
        assert!(all.contains("afternoon editing pass"), "and so is the afternoon");
        // The meeting comes first.
        assert!(matches!(&items[0], ContextItem::Transcript(t) if t.meeting_title == "Roadmap sync"));
    }

    #[test]
    fn every_meeting_of_the_day_is_in_even_one_with_no_summary() {
        let store = memory::Store::open_in_memory().unwrap();
        meeting(&store, "Standup", local_ms(9, 0), Some("Quick sync."));
        meeting(&store, "Customer call", local_ms(11, 0), None);
        let items = gather_recap_context(&store, &plan(2_000), &ContextFilter::none());
        let all = texts(&items);
        assert!(all.contains("Standup") && all.contains("Customer call"), "{all}");
        assert!(all.contains("no summary was written"), "{all}");
    }

    #[test]
    fn a_meeting_outside_the_window_is_left_out() {
        let store = memory::Store::open_in_memory().unwrap();
        meeting(&store, "Yesterday's call", local_ms(9, 0) - 24 * HOUR, Some("Old news."));
        meeting(&store, "Tomorrow's call", local_ms(9, 0) + 24 * HOUR, Some("Future news."));
        let items = gather_recap_context(&store, &plan(2_000), &ContextFilter::none());
        assert!(items.is_empty(), "{}", texts(&items));
    }

    #[test]
    fn transcript_excerpts_follow_the_summaries_and_shrink_when_room_is_short() {
        let store = memory::Store::open_in_memory().unwrap();
        let id = meeting(&store, "Design review", local_ms(10, 0), None);
        let segments: Vec<memory::NewTranscriptSegment> = (0..30)
            .map(|i| memory::NewTranscriptSegment {
                meeting_id: id,
                start_cs: i * 6_000,
                speaker_label: "Ana".to_string(),
                text: format!("point number {i} about the new onboarding flow"),
            })
            .collect();
        store.insert_transcript_segments(&segments).unwrap();
        let items = gather_recap_context(&store, &plan(4_000), &ContextFilter::none());
        let excerpt = items
            .iter()
            .find_map(|i| match i {
                ContextItem::Transcript(t) if t.speaker_label == "transcript excerpt" => Some(t.text.clone()),
                _ => None,
            })
            .expect("an excerpt when there is room");
        assert!(excerpt.contains("point number 0") && excerpt.contains("point number 29"), "the whole meeting is sampled: {excerpt}");
        // The summary item always comes before the excerpt.
        let kinds: Vec<&str> = items
            .iter()
            .filter_map(|i| match i {
                ContextItem::Transcript(t) => Some(t.speaker_label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(kinds, vec!["summary", "transcript excerpt"]);
    }

    #[test]
    fn chrome_only_captures_are_dropped() {
        let store = memory::Store::open_in_memory().unwrap();
        capture(&store, local_ms(9, 0), "com.apple.ActivityMonitor", "Activity Monitor", "Cursor Helper (Renderer) 1.2 GB 44 threads helper helper", 1);
        capture(&store, local_ms(9, 1), "com.apple.SecurityAgent", "Untitled", "Granola is trying to add a new helper tool. Touch ID or enter your password to allow this.", 2);
        capture(&store, local_ms(9, 2), "com.apple.Terminal", "zsh", "Pending user approval to run shell commands\nAllow once   Always allow\nesc to interrupt", 3);
        capture(&store, local_ms(9, 3), "com.apple.Terminal", "zsh", "tiny", 4);
        capture(&store, local_ms(9, 4), "com.apple.Xcode", "App.swift", "real work: wrote the retry logic for the sync queue", 5);
        let items = gather_recap_context(&store, &plan(4_000), &ContextFilter::none());
        let all = texts(&items);
        assert!(all.contains("real work: wrote the retry logic"), "{all}");
        for noise in ["Activity Monitor", "Cursor Helper", "Touch ID", "Pending user approval", "Allow once", "esc to interrupt", "tiny"] {
            assert!(!all.contains(noise), "{noise:?} must not reach the recap: {all}");
        }
    }

    #[test]
    fn prompt_lines_inside_a_real_capture_are_scrubbed_but_the_rest_stays() {
        let cleaned = scrub_capture_text(
            "cargo test -p routines\n  Compiling routines v0.9.86\n\nPending user approval to run shell commands\nDo you want to proceed?\n 1. Yes\n❯ 2. Yes, and don't ask again\ntest result: ok. 42 passed",
        );
        assert!(cleaned.contains("cargo test -p routines"));
        assert!(cleaned.contains("test result: ok. 42 passed"));
        assert!(cleaned.contains("1. Yes"), "only the known prompt lines go");
        assert!(!cleaned.to_lowercase().contains("pending user approval"));
        assert!(!cleaned.contains("Do you want to proceed"));
        assert!(!cleaned.contains("don't ask again"));
    }

    #[test]
    fn real_work_in_an_app_named_helper_is_kept() {
        let c = memory::CaptureItem {
            id: 1,
            device_id: "d".into(),
            ts_unix_ms: 1,
            app_bundle_id: "com.valvesoftware.steam.helper".into(),
            window_title: "Steam".into(),
            url: None,
            text: "STORE LIBRARY COMMUNITY Browse Recommendations".into(),
            hash: 1,
            source: None,
            local_seq: None,
        };
        assert!(recap_text_of(&c).is_some());
    }

    #[test]
    fn captures_are_spread_over_the_hours_and_deduplicated_by_app_and_window() {
        let store = memory::Store::open_in_memory().unwrap();
        for i in 0..200i64 {
            capture(&store, local_ms(7, 0) + i * 10_000, "com.apple.Terminal", "build", &format!("morning build output line {i} {}", "x".repeat(200)), i);
            capture(&store, local_ms(15, 0) + i * 10_000, "com.apple.Terminal", "deploy", &format!("afternoon deploy output line {i} {}", "y".repeat(200)), 1_000 + i);
        }
        let items = gather_recap_context(&store, &plan(4_000), &ContextFilter::none());
        let all = texts(&items);
        assert_eq!(all.matches("morning build output").count(), 1, "one capture per app and window per hour: {all}");
        assert_eq!(all.matches("afternoon deploy output").count(), 1, "{all}");
        assert!(all.contains("[07:") && all.contains("[15:"), "time labels: {all}");
    }

    #[test]
    fn the_whole_day_survives_a_budget_that_is_too_small_for_all_of_it() {
        let store = memory::Store::open_in_memory().unwrap();
        for h in 0..24u32 {
            for w in 0..6 {
                capture(
                    &store,
                    local_ms(h, 0) + w * 60_000,
                    "com.apple.Safari",
                    &format!("page {h}-{w}"),
                    &format!("hour {h:02} page {w} {}", "z".repeat(600)),
                    (h as i64) * 100 + w,
                );
            }
        }
        let items = gather_recap_context(&store, &plan(RECAP_MIN_BUDGET_TOKENS), &ContextFilter::none());
        let all = texts(&items);
        for h in [0u32, 6, 12, 18, 23] {
            assert!(all.contains(&format!("hour {h:02} ")), "hour {h} survived a small budget: {all}");
        }
        let chars: usize = items.iter().map(|i| i.prompt_text().len()).sum();
        assert!(chars <= RECAP_MIN_BUDGET_TOKENS * CHARS_PER_TOKEN, "within budget: {chars}");
    }

    #[test]
    fn the_budget_is_far_above_the_old_one_for_a_hosted_model_and_smaller_for_a_local_one() {
        assert_eq!(recap_budget_tokens(Provider::Anthropic), RECAP_MAX_BUDGET_TOKENS);
        assert!(recap_budget_tokens(Provider::Anthropic) >= 20_000);
        assert!(recap_budget_tokens(Provider::Ollama) < recap_budget_tokens(Provider::Anthropic));
        assert!(recap_budget_tokens(Provider::Local) >= RECAP_MIN_BUDGET_TOKENS);
        assert!((recap_budget_tokens(Provider::Ollama) + RECAP_RESERVE_TOKENS) <= context_window_tokens(Provider::Ollama));
    }

    #[test]
    fn a_closed_filter_leaves_every_item_out() {
        let store = memory::Store::open_in_memory().unwrap();
        meeting(&store, "Board call", local_ms(9, 0), Some("Numbers."));
        capture(&store, local_ms(10, 0), "com.apple.Xcode", "App.swift", "some real work on the thing", 1);
        let items = gather_recap_context(&store, &plan(4_000), &ContextFilter::closed());
        assert!(items.is_empty(), "{}", texts(&items));
    }

    /// An excluded client's meeting, its words, its captures and the episode summaries naming it stay
    /// out of the recap's context, whichever way they would have been picked (limited use is
    /// `filter_context_in`'s, after this).
    #[test]
    fn an_excluded_clients_material_never_reaches_the_recap_context() {
        use memory::topics::client_controls::ClientControl;
        let store = memory::Store::open_in_memory().unwrap();
        let acme = store.create_seed_topic("Acme", &[], None).unwrap();
        store.set_client_control(&acme.key, &ClientControl { exclude_hosted: true, keep_months: None }).unwrap();
        let named = meeting(&store, "Acme kickoff", local_ms(9, 0), Some("Scoped the Acme rollout."));
        let plain = meeting(&store, "Team call", local_ms(11, 0), Some("Planned the sprint."));
        store
            .insert_transcript_segments(&[
                memory::NewTranscriptSegment { meeting_id: named, start_cs: 0, speaker_label: "Ana".into(), text: "the rollout dates for the client".into() },
                memory::NewTranscriptSegment { meeting_id: plain, start_cs: 0, speaker_label: "Bo".into(), text: "we pick the sprint goals".into() },
            ])
            .unwrap();
        capture(&store, local_ms(10, 0), "com.apple.Mail", "Acme invoice", "invoice for the thing, long enough to count", 1);
        capture(&store, local_ms(10, 5), "com.apple.Notes", "Notes", "talked to Acme about the contract renewal", 2);
        capture(&store, local_ms(10, 10), "com.apple.Xcode", "Router.swift", "wrote the router retry logic for real", 3);
        let filter = ContextFilter::load(&store);
        assert!(filter.is_active());
        let items = gather_recap_context(&store, &plan(8_000), &filter);
        let all = texts(&items);
        assert!(!all.to_lowercase().contains("acme"), "no trace of the client: {all}");
        assert!(!all.contains("rollout dates"), "{all}");
        assert!(all.contains("Planned the sprint.") && all.contains("we pick the sprint goals"), "the rest of the day stays: {all}");
        assert!(all.contains("wrote the router retry logic"), "{all}");
        assert!(filter.left_out() >= 2, "the two captures naming the client were counted out: {}", filter.left_out());
    }

    #[test]
    fn episodes_that_are_chrome_or_a_passing_glance_are_left_out() {
        let ep = |app: &str, summary: Option<&str>| memory::Episode {
            id: 1,
            device_id: "d".into(),
            app_bundle_id: app.into(),
            window_title: None,
            start_ts_unix_ms: 1,
            end_ts_unix_ms: 2,
            item_count: 3,
            summary: summary.map(str::to_string),
            status: "summarized".into(),
        };
        assert!(episode_is_noise(&ep("com.apple.SecurityAgent", Some("Password dialog for an installer."))));
        assert!(episode_is_noise(&ep("com.apple.finder", Some("Briefly viewed \"Downloads\" in finder."))));
        assert!(episode_is_noise(&ep("com.apple.Xcode", None)));
        assert!(episode_is_noise(&ep("com.apple.Xcode", Some("  "))));
        assert!(!episode_is_noise(&ep("com.apple.Xcode", Some("Refactored the router and fixed its retry tests."))));
    }

    #[test]
    fn every_hour_with_real_activity_gets_an_item_but_chrome_only_hours_do_not() {
        let store = memory::Store::open_in_memory().unwrap();
        // 09:00-13:59: the same screen left open (identical text every hour).
        for h in 9..14u32 {
            capture(&store, local_ms(h, 5), "com.todesktop.cursor", "Cursor Agents", "Sidebar Hide Sidebar Search Go Back Go Forward New Chat Automations", 100 + h as i64);
        }
        // 16:00: only Activity Monitor.
        capture(&store, local_ms(16, 5), "com.apple.ActivityMonitor", "Activity Monitor", "Whimbrel 56.4 1:16:53.47 67 124 Cursor Helper (Renderer)", 200);
        let items = gather_recap_context(&store, &plan(4_000), &ContextFilter::none());
        let all = texts(&items);
        for h in 9..14 {
            assert!(all.contains(&format!("[{h:02}:05]")), "hour {h} is represented: {all}");
        }
        assert!(all.contains("unchanged"), "{all}");
        assert!(!all.contains("[16:"), "a chrome-only hour stays out: {all}");
    }

    #[test]
    fn a_week_is_sampled_per_day() {
        let store = memory::Store::open_in_memory().unwrap();
        let start = local_ms(0, 0);
        for d in 0..7i64 {
            for i in 0..50i64 {
                capture(
                    &store,
                    start + d * 24 * HOUR + 10 * HOUR + i * 60_000,
                    "com.apple.Xcode",
                    &format!("file{d}.swift"),
                    &format!("day {d} edit {i} {}", "q".repeat(300)),
                    d * 100 + i,
                );
            }
        }
        let p = RecapPlan::week(start, start + 7 * 24 * HOUR, 6_000);
        let all = texts(&gather_recap_context(&store, &p, &ContextFilter::none()));
        for d in 0..7 {
            assert!(all.contains(&format!("day {d} edit")), "day {d} is in the week's sample: {all}");
        }
    }

    #[test]
    fn a_window_as_wide_as_everything_is_sampled_without_allocating_a_bucket_per_hour() {
        let store = memory::Store::open_in_memory().unwrap();
        capture(&store, local_ms(9, 0), "com.apple.Xcode", "A.swift", "early work on the A module", 1);
        capture(&store, local_ms(16, 0), "com.apple.Xcode", "B.swift", "late work on the B module", 2);
        let p = RecapPlan::day(0, i64::MAX, 4_000);
        let all = texts(&gather_recap_context(&store, &p, &ContextFilter::none()));
        assert!(all.contains("early work on the A module") && all.contains("late work on the B module"), "{all}");
    }

    #[test]
    fn the_brief_and_the_digest_share_the_recaps_voice_and_differ_only_in_framing() {
        let items = vec![ContextItem::Transcript(memory::MeetingTranscriptSegment {
            id: -1,
            meeting_id: 1,
            meeting_title: "Sync".to_string(),
            start_cs: 0,
            speaker_label: "summary".to_string(),
            text: "[08:00] Agreed things.".to_string(),
        })];
        let (s, _) = day();
        let eod = crate::day_log_prompt(&items, "", s, crate::DayLog::EndOfDay);
        let brief = crate::day_log_prompt(&items, "", s, crate::DayLog::Yesterday);
        let today = crate::day_log_prompt(&items, "", s, crate::DayLog::Today);
        for p in [&eod, &brief, &today] {
            assert!(p.contains("second person throughout") && p.contains("Never write \"the user\""));
            assert!(p.contains("lead with the most important outcomes") && p.contains("Ignore screen chrome"));
            assert!(p.contains("usually 120 to 250 words"));
        }
        assert!(eod.contains("end-of-day recap") && brief.contains("morning brief about yesterday") && today.contains("your day so far"));
        assert!(!eod.contains("morning brief") && !brief.contains("end-of-day recap"));
    }
}
