//! Client threads on Home (issue 1403): one row per named topic over about two weeks, with
//! what is owed, what is coming and why it is where it is in the list. Read-only, and the one
//! place where status and order are decided. The core returns codes and numbers; the apps
//! write every word. What counts as owed is in [`super::owed`].

use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Days, Local, NaiveDate, NaiveTime, TimeZone};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::index::calendar_series_key;
use super::owed::{date_state, DueState};
use super::page::{count_steps, load_steps, LoadedStep, TopicRef, OLDER_DAYS};
use super::read::{open_target, topics_of_events, upcoming_events_until, OpenTarget};
use super::snapshot::TopicPageSnapshot;
use crate::calendar_flags::calendar_not_removed;
use crate::Store;

/// On since 0.9.103 (Task 18 of the build plan).
pub const RELEASED: bool = true;

const SWITCH: &str = "WHIMBREL_CLIENT_THREADS";

/// `RELEASED`, or a development build with `WHIMBREL_CLIENT_THREADS` set to "1" or "fixture".
pub fn enabled() -> bool {
    switched_on(RELEASED, crate::DEV_SWITCHES, std::env::var(SWITCH).ok().as_deref())
}

fn switched_on(released: bool, debug: bool, value: Option<&str>) -> bool {
    released || (debug && matches!(value, Some("1" | "fixture")))
}

/// The made-up rows screens are built on. Not in a released app at all.
/// Their dates are fixed: tests and fixture mode treat 2027-01-13 as today, so do not compare
/// them with the real date.
#[cfg(any(debug_assertions, feature = "dev-switches"))]
mod made_up {
    use super::{ClientThreadDetail, ClientThreads, DueState, ThreadItem, SWITCH};

    pub(super) const ROWS: &str = include_str!("../../testdata/client_threads.json");
    pub(super) const DETAIL: &str = include_str!("../../testdata/client_thread_detail.json");

    pub(super) fn asked_for(value: Option<&str>) -> bool {
        value == Some("fixture")
    }

    pub(super) fn wanted() -> bool {
        asked_for(std::env::var(SWITCH).ok().as_deref())
    }

    pub(super) fn rows() -> ClientThreads {
        serde_json::from_str(ROWS).expect("client_threads.json matches the types")
    }

    /// The file is about one client. The others open too, with as many items as their row counts, copied from the
    /// file's, so every row can be tried.
    pub(super) fn detail(topic_id: i64) -> Option<ClientThreadDetail> {
        let detail: ClientThreadDetail =
            serde_json::from_str(DETAIL).expect("client_thread_detail.json matches the types");
        if detail.row.topic.topic_id == topic_id {
            return Some(detail);
        }
        let row = rows().rows.into_iter().find(|r| r.topic.topic_id == topic_id)?;
        let copies = |from: &[ThreadItem], count: i64, due: Option<String>| -> Vec<ThreadItem> {
            (0..count.max(0) as usize)
                .zip(from.iter().cycle())
                .map(|(n, item)| {
                    // The row's own date goes on the first item.
                    let due_date = due.clone().filter(|_| n == 0);
                    ThreadItem {
                        key: format!("made-up-{topic_id}-{}-{n}", item.direction),
                        due_state: if due_date.is_some() { DueState::DueSoon } else { DueState::None },
                        due_date,
                        ..item.clone()
                    }
                })
                .collect()
        };
        Some(ClientThreadDetail {
            you_owe: copies(&detail.you_owe, row.you_owe, row.due_date.clone()),
            owed_to_you: copies(&detail.owed_to_you, row.owed_to_you, None),
            row,
        })
    }
}

#[cfg(test)]
thread_local! {
    /// Stands in for the Notes switch on a test's own thread.
    pub(crate) static NOTES: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Filed notes are on Home only while the apps show notes at all.
fn notes_on() -> bool {
    #[cfg(test)]
    if let Some(on) = NOTES.with(|c| c.get()) {
        return on;
    }
    crate::notes::notes_enabled()
}

const MIN_MS: i64 = 60_000;
const DAY_MS: i64 = 86_400_000;
/// This many days without activity, and no coming meeting, is quiet.
const QUIET_DAYS: i64 = 10;
/// The threads show a week on each side of today.
const WINDOW_DAYS: u64 = 7;
/// More coming events than two weeks of a very full calendar hold.
const MAX_EVENTS: i64 = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadStatus {
    Overdue,
    DueSoon,
    Waiting,
    OnTrack,
    Quiet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MarkKind {
    Meeting,
    ScreenWork,
    Email,
    Note,
    NextMeeting,
    Due,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientThreads {
    /// 0 is the first-use state.
    pub named_topics: i64,
    /// Every qualifying topic, already in order.
    pub rows: Vec<ThreadRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub topic: TopicRef,
    /// customer, product, project or subject.
    pub kind: Option<String>,
    pub status: ThreadStatus,
    pub overdue: i64,
    /// The earliest counted date from today on, `YYYY-MM-DD`. Never one still to check.
    pub due_date: Option<String>,
    /// Set on a quiet row whose last activity is known.
    pub quiet_days: Option<i64>,
    /// Say "Quiet on this computer": another computer may hold activity this one lacks.
    pub quiet_here_only: bool,
    pub you_owe: i64,
    pub owed_to_you: i64,
    pub to_review: i64,
    /// Not sent to hosted AI.
    pub excluded: bool,
    pub next_meeting: Option<ThreadMeeting>,
    /// The newest meeting or email.
    pub last_contact_unix_ms: Option<i64>,
    /// The newest member of any kind, or filed note.
    pub last_activity_unix_ms: Option<i64>,
    /// Oldest first.
    pub marks: Vec<ThreadMark>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadMeeting {
    pub title: String,
    pub start_unix_ms: i64,
    /// As the apps' schedules name the event.
    pub event_id: Option<String>,
}

/// Everything of one kind on one local day.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadMark {
    pub day: String,
    pub kind: MarkKind,
    pub count: i64,
    /// The newest of them; for a due mark, the start of the day.
    pub at_unix_ms: i64,
    pub title: String,
    pub open: Option<OpenTarget>,
    pub note_id: Option<String>,
    /// Due marks only: overdue, due_soon or later. A date still to check is later.
    pub tone: Option<DueState>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ClientThreadDetail {
    pub row: ThreadRow,
    /// Counted items only: dated ones by date, then the newest.
    pub you_owe: Vec<ThreadItem>,
    pub owed_to_you: Vec<ThreadItem>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadItem {
    /// For the step actions.
    pub key: String,
    pub text: String,
    /// `mine` or `owed`.
    pub direction: String,
    pub due_date: Option<String>,
    pub due_state: DueState,
    pub source_kind: String,
    pub source_title: String,
    pub open: Option<OpenTarget>,
    pub asked_at_unix_ms: i64,
}

/// The most due dates a summary carries.
const SUMMARY_DATES: usize = 50;

/// What a phone needs for a client's row, sent with the topic page snapshot. It holds facts
/// and no status, since a status is only right for the day it is read.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ThreadSummary {
    /// Counted items each way.
    pub you_owe: i64,
    pub owed_to_you: i64,
    /// The counted items' dates, `YYYY-MM-DD`, the earliest 50, without those still to check.
    pub due_dates: Vec<String>,
    pub excluded: bool,
    pub last_activity_unix_ms: Option<i64>,
    /// Another device may hold activity that the sending computer lacks.
    pub quiet_here_only: bool,
    /// Within the next seven days.
    pub next_meeting: Option<PhoneMeeting>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneMeeting {
    pub title: String,
    pub start_unix_ms: i64,
}

/// The phones' Clients list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneThreads {
    /// In order.
    pub rows: Vec<PhoneThreadRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PhoneThreadRow {
    pub topic_key: String,
    pub name: String,
    pub kind: Option<String>,
    /// `None`: the computer that sent this page has no summaries yet, so only the name and
    /// kind mean anything. Those rows are last.
    pub status: Option<ThreadStatus>,
    pub overdue: i64,
    pub due_date: Option<String>,
    pub quiet_days: Option<i64>,
    pub quiet_here_only: bool,
    pub you_owe: i64,
    pub owed_to_you: i64,
    pub excluded: bool,
    pub next_meeting: Option<PhoneMeeting>,
}

/// A phone's row, judged at `now`, and its place in the list. `None` when it is not a row.
fn phone_row<Tz: TimeZone>(
    tz: &Tz,
    now: i64,
    snap: TopicPageSnapshot,
) -> Option<((u8, i64, String, String), PhoneThreadRow)> {
    let name_order = snap.name.to_lowercase();
    let mut row = PhoneThreadRow {
        topic_key: snap.topic_key,
        name: snap.name,
        kind: snap.kind,
        status: None,
        overdue: 0,
        due_date: None,
        quiet_days: None,
        quiet_here_only: false,
        you_owe: 0,
        owed_to_you: 0,
        excluded: false,
        next_meeting: None,
    };
    let Some(sum) = snap.threads else {
        return Some(((u8::MAX, i64::MAX, name_order, row.topic_key.clone()), row));
    };
    // A meeting that started since the page was sent is activity now, not a coming meeting.
    let (next_meeting, met) = match sum.next_meeting {
        Some(m) if m.start_unix_ms <= now => (None, Some(m.start_unix_ms)),
        m => (m, None),
    };
    let last_activity = sum.last_activity_unix_ms.max(met);
    // As on a computer, nothing of a topic idle for 60 days counts.
    let active = !last_activity.is_some_and(|t| now - t > OLDER_DAYS * DAY_MS);
    let mut due: Vec<NaiveDate> = sum.due_dates.iter().filter_map(|d| d.parse().ok()).collect();
    due.sort_unstable();
    let facts = Facts {
        due: if active { due } else { vec![] },
        you_owe: if active { sum.you_owe } else { 0 },
        owed_to_you: if active { sum.owed_to_you } else { 0 },
        last_activity,
        next_meeting: next_meeting.as_ref().map(|m| m.start_unix_ms),
        other_device: sum.quiet_here_only,
    };
    let judged = judge(tz, now, &facts);
    row.status = Some(judged.status);
    row.overdue = judged.overdue;
    row.due_date = judged.due.map(|d| d.to_string());
    row.quiet_days = judged.quiet_days;
    row.quiet_here_only = judged.quiet_here_only;
    row.you_owe = facts.you_owe;
    row.owed_to_you = facts.owed_to_you;
    row.excluded = sum.excluded;
    row.next_meeting = next_meeting;
    let order = (judged.group, judged.near, name_order, row.topic_key.clone());
    judged.qualifies.then_some((order, row))
}

/// A row before it is ordered, with its counted steps.
struct Built {
    row: ThreadRow,
    order: (u8, i64, String, String),
    qualifies: bool,
    counted: Vec<LoadedStep>,
}

fn day_of<Tz: TimeZone>(tz: &Tz, ms: i64) -> NaiveDate {
    tz.timestamp_millis_opt(ms).single().map(|d| d.date_naive()).unwrap_or_default()
}

/// The first moment of a local day (some zones skip midnight when the clocks change).
fn day_start<Tz: TimeZone>(tz: &Tz, day: NaiveDate) -> i64 {
    (0..4)
        .find_map(|quarter| {
            let at = day.and_time(NaiveTime::from_hms_opt(0, quarter * 15, 0)?);
            tz.from_local_datetime(&at).earliest()
        })
        .or_else(|| tz.from_local_datetime(&day.and_hms_opt(1, 0, 0)?).earliest())
        .map_or_else(|| day.and_time(NaiveTime::MIN).and_utc().timestamp_millis(), |d: DateTime<Tz>| d.timestamp_millis())
}

/// `"{event id}#{start secs}"` back to the event id the schedules use (as `api`'s calendar
/// connector does for events other devices sent).
fn event_id_of(external_id: &str) -> &str {
    match external_id.rsplit_once('#') {
        Some((id, secs))
            if !id.is_empty() && !secs.is_empty() && secs.bytes().all(|b| b.is_ascii_digit()) =>
        {
            id
        }
        _ => external_id,
    }
}

/// Which named topics each source is filed under: (source, topic), by source.
pub(super) struct Filed(Vec<(i64, i64)>);

impl Filed {
    pub(super) fn load(conn: &Connection, topics: &HashSet<i64>) -> rusqlite::Result<Self> {
        let mut out = Vec::new();
        let mut stmt = conn.prepare(
            "SELECT source_id, topic_id FROM topic_member WHERE origin != 'removed'",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let topic = r.get(1)?;
            if topics.contains(&topic) {
                out.push((r.get(0)?, topic));
            }
        }
        out.sort_unstable();
        Ok(Filed(out))
    }

    pub(super) fn topics_of(&self, source: i64) -> impl Iterator<Item = i64> + '_ {
        let from = self.0.partition_point(|m| m.0 < source);
        self.0[from..].iter().take_while(move |m| m.0 == source).map(|m| m.1)
    }
}

/// A source, without its text.
#[derive(Clone, Copy)]
struct Src {
    ts: i64,
    id: i64,
    kind: SrcKind,
    ref_id: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SrcKind {
    Email,
    Meeting,
    CalendarEvent,
    Snapshot,
    Episode,
    Other,
}

/// Every named topic's sources, newest first. One pass over the sources for all topics: a
/// query per topic, or a join for each question, reads most of them several times.
fn sources(conn: &Connection, filed: &Filed) -> rusqlite::Result<HashMap<i64, Vec<Src>>> {
    let mut out: HashMap<i64, Vec<Src>> = HashMap::new();
    let mut stmt = conn.prepare("SELECT id, ts_unix_ms, kind, ref_id FROM topic_source WHERE kind != 'note' ORDER BY id")?;
    let mut rows = stmt.query([])?;
    let mut members = filed.0.iter().peekable();
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        while members.next_if(|m| m.0 < id).is_some() {}
        if members.peek().is_none_or(|m| m.0 != id) {
            continue;
        }
        let kind = match r.get_ref(2)?.as_str()? {
            "email" => SrcKind::Email,
            "meeting" => SrcKind::Meeting,
            "calendar_event" => SrcKind::CalendarEvent,
            "snapshot" => SrcKind::Snapshot,
            "episode" => SrcKind::Episode,
            _ => SrcKind::Other,
        };
        let src = Src { ts: r.get(1)?, id, kind, ref_id: r.get(3)? };
        while let Some(m) = members.next_if(|m| m.0 == id) {
            out.entry(m.1).or_default().push(src);
        }
    }
    for list in out.values_mut() {
        list.sort_unstable_by_key(|s| Reverse((s.ts, s.id)));
    }
    Ok(out)
}

/// Whether a source is a removed calendar event or a hidden stretch of screen work.
fn left_out(conn: &Connection, s: &Src) -> rusqlite::Result<bool> {
    let sql = match s.kind {
        SrcKind::CalendarEvent => {
            static REMOVED: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
                format!("SELECT NOT ({}) FROM items i WHERE i.id = ?1", calendar_not_removed("i"))
            });
            REMOVED.as_str()
        }
        SrcKind::Episode => "SELECT hidden = 1 FROM episodes WHERE id = ?1",
        _ => return Ok(false),
    };
    let Some(id) = s.ref_id else { return Ok(false) };
    Ok(conn.prepare_cached(sql)?.query_row([id], |r| r.get(0)).optional()?.unwrap_or(false))
}

/// What a topic's sources say, over all time.
#[derive(Default, Clone, Copy)]
struct Activity {
    /// The newest source, exactly as the topic page's 60 day rule reads it.
    newest: Option<i64>,
    last: Option<i64>,
    contact: Option<i64>,
}

fn activity(conn: &Connection, sources: &[Src], now: i64) -> rusqlite::Result<Activity> {
    let mut a = Activity { newest: sources.first().map(|s| s.ts), ..Default::default() };
    for s in sources.iter().filter(|s| s.ts <= now) {
        let contact = matches!(s.kind, SrcKind::Email | SrcKind::Meeting | SrcKind::CalendarEvent);
        if (a.last.is_some() && !contact) || left_out(conn, s)? {
            continue;
        }
        a.last = a.last.or(Some(s.ts));
        if contact {
            a.contact = Some(s.ts);
            break;
        }
    }
    Ok(a)
}

/// One thing that happened, for a mark.
struct Happened {
    at: i64,
    title: String,
    /// `topic_source.kind` and `ref_id`, for the link.
    source: Option<(&'static str, i64)>,
    /// A note's id, which is text.
    note: Option<String>,
}

/// Per topic: its filed notes, newest edit first, each once. Read from the links, as the topic
/// page's notes are, so a save, delete or Undo shows before the index has run. One query for all.
fn filed_notes(
    conn: &Connection,
    roots: &HashMap<String, String>,
    topics: &HashMap<&str, i64>,
) -> rusqlite::Result<HashMap<i64, Vec<Happened>>> {
    let mut out: HashMap<i64, Vec<Happened>> = HashMap::new();
    // Links made before and after a merge stand for one topic.
    let mut seen: HashSet<(i64, String)> = HashSet::new();
    // The title is the first line, from the redacted copy.
    let mut stmt = conn.prepare(
        "SELECT l.topic_key, i.ts_unix_ms, COALESCE(i.title, ''), n.id FROM note_topic l \
           JOIN note n ON n.id = l.note_id AND n.deleted = 0 \
           JOIN items i ON i.kind = 'note' AND i.source = ?1 AND i.external_id = n.id \
         WHERE l.present = 1 ORDER BY i.ts_unix_ms DESC, n.id",
    )?;
    let mut rows = stmt.query([crate::notes::NOTE_SOURCE])?;
    while let Some(r) = rows.next()? {
        let key: String = r.get(0)?;
        let Some(&topic) = roots.get(&key).and_then(|root| topics.get(root.as_str())) else { continue };
        let id: String = r.get(3)?;
        if seen.insert((topic, id.clone())) {
            let note = Happened { at: r.get(1)?, title: r.get(2)?, source: None, note: Some(id) };
            out.entry(topic).or_default().push(note);
        }
    }
    Ok(out)
}

/// Per topic: what happened from `start` to `now`, by kind.
fn happened(
    conn: &Connection,
    sources: &HashMap<i64, Vec<Src>>,
    start: i64,
    now: i64,
) -> rusqlite::Result<HashMap<i64, Vec<(MarkKind, Happened)>>> {
    let mut out: HashMap<i64, Vec<(MarkKind, Happened)>> = HashMap::new();
    // Meetings and calendar events per topic, by row, so each is taken once.
    let mut meetings: HashMap<i64, BTreeMap<i64, Happened>> = HashMap::new();
    let mut events: HashMap<i64, BTreeMap<i64, Happened>> = HashMap::new();
    let mut title_of = conn.prepare("SELECT title FROM topic_source WHERE id = ?1")?;
    let mut slide_of = conn.prepare(
        "SELECT mt.id, mt.start_unix_ms, mt.title FROM items i JOIN meeting mt ON mt.id = i.thread_id \
         WHERE i.id = ?1 AND i.kind = 'snapshot'",
    )?;
    for (&topic, list) in sources {
        let recent = list.iter().skip_while(|s| s.ts > now).take_while(|s| s.ts >= start);
        for s in recent {
            if left_out(conn, s)? {
                continue;
            }
            // A slide counts as its meeting.
            if s.kind == SrcKind::Snapshot {
                let of = slide_of
                    .query_row([s.ref_id], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))
                    .optional()?;
                if let Some((id, at, title)) = of.filter(|m: &(i64, i64, String)| m.1 >= start) {
                    let m = Happened { at, title, source: Some(("meeting", id)), note: None };
                    meetings.entry(topic).or_default().entry(id).or_insert(m);
                }
                continue;
            }
            let title: String = title_of.query_row([s.id], |r| r.get(0))?;
            let happened = |kind: &'static str| Happened {
                at: s.ts,
                title,
                source: s.ref_id.map(|id| (kind, id)),
                note: None,
            };
            let plain = match (s.kind, s.ref_id) {
                (SrcKind::Meeting, Some(id)) => {
                    meetings.entry(topic).or_default().insert(id, happened("meeting"));
                    continue;
                }
                (SrcKind::CalendarEvent, Some(id)) => {
                    events.entry(topic).or_default().insert(id, happened("calendar_event"));
                    continue;
                }
                // Kept as a stub: the row is gone, the meeting took place.
                (SrcKind::Meeting | SrcKind::CalendarEvent, None) => (MarkKind::Meeting, happened("meeting")),
                (SrcKind::Email, _) => (MarkKind::Email, happened("email")),
                (SrcKind::Episode, _) => (MarkKind::ScreenWork, happened("episode")),
                (SrcKind::Snapshot | SrcKind::Other, _) => continue,
            };
            out.entry(topic).or_default().push(plain);
        }
    }
    // A repeating event is filed once, for its newest occurrence: the earlier ones of the
    // week belong to the same topics.
    let mut stmt = conn.prepare(&format!(
        "SELECT i.id, i.ts_unix_ms, COALESCE(i.title, ''), i.source, i.external_id FROM items i \
         WHERE i.kind = 'calendar_event' AND i.ts_unix_ms >= ?1 AND i.ts_unix_ms <= ?2 \
           AND i.source IS NOT NULL AND i.external_id IS NOT NULL AND {}",
        calendar_not_removed("i")
    ))?;
    let mut series = conn.prepare(
        "SELECT m.topic_id FROM topic_series t JOIN topic_member m ON m.source_id = t.source_id \
           JOIN topic_seed sd ON sd.topic_id = m.topic_id \
         WHERE t.series_key = ?1 AND m.origin != 'removed' AND sd.deleted = 0 AND sd.merged_into_key IS NULL",
    )?;
    let mut rows = stmt.query([start, now])?;
    while let Some(r) = rows.next()? {
        let (id, at, title): (i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let key = calendar_series_key(&r.get::<_, String>(3)?, &r.get::<_, String>(4)?);
        for topic in series.query_map([key], |r| r.get::<_, i64>(0))? {
            let e = Happened { at, title: title.clone(), source: None, note: None };
            events.entry(topic?).or_default().entry(id).or_insert(e);
        }
    }
    for (topic, events) in events {
        let list = out.entry(topic).or_default();
        let recorded = meetings.get(&topic);
        // The same event from two calendars is one meeting too.
        let mut taken: HashSet<(i64, String)> = HashSet::new();
        for e in events.into_values() {
            let is_recorded = recorded.is_some_and(|ms| ms.values().any(|m| records(m, &e)));
            if !is_recorded && taken.insert((e.at, same_title(&e.title))) {
                list.push((MarkKind::Meeting, e));
            }
        }
    }
    for (topic, ms) in meetings {
        let list = out.entry(topic).or_default();
        list.extend(ms.into_values().map(|m| (MarkKind::Meeting, m)));
    }
    Ok(out)
}

fn same_title(t: &str) -> String {
    t.trim().to_lowercase()
}

/// Whether recording `m` is of calendar event `e`: about the same start; or the same title,
/// from half an hour before (as the schedule matches them) to an hour after, since a stored
/// event has no end.
fn records(m: &Happened, e: &Happened) -> bool {
    let after = m.at - e.at;
    after.abs() <= 15 * MIN_MS
        || (same_title(&m.title) == same_title(&e.title) && (-30 * MIN_MS..60 * MIN_MS).contains(&after))
}

/// Merges a topic's marks of one kind on one day.
#[derive(Default)]
struct Marks(BTreeMap<(NaiveDate, MarkKind), (i64, Happened, Option<DueState>)>);

impl Default for Happened {
    fn default() -> Self {
        Happened { at: i64::MIN, title: String::new(), source: None, note: None }
    }
}

impl Marks {
    fn add(&mut self, day: NaiveDate, kind: MarkKind, h: Happened) {
        let e = self.0.entry((day, kind)).or_default();
        e.0 += 1;
        if h.at > e.1.at {
            e.1 = h;
        }
    }

    fn finish(self, conn: &Connection) -> rusqlite::Result<Vec<ThreadMark>> {
        let mut out = Vec::with_capacity(self.0.len());
        for ((day, kind), (count, h, tone)) in self.0 {
            out.push(ThreadMark {
                day: day.to_string(),
                kind,
                count,
                at_unix_ms: h.at,
                title: h.title,
                open: match h.source {
                    Some((kind, id)) => open_target(conn, kind, Some(id))?,
                    None => None,
                },
                note_id: h.note,
                tone,
            });
        }
        out.sort_by_key(|m| (m.at_unix_ms, m.kind));
        Ok(out)
    }
}

/// Every seed key to the key of the live topic it belongs to (following `merged_into_key`).
pub(crate) fn root_keys(conn: &Connection) -> rusqlite::Result<HashMap<String, String>> {
    let mut stmt = conn.prepare("SELECT key, merged_into_key FROM topic_seed")?;
    let into: HashMap<String, Option<String>> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = HashMap::with_capacity(into.len());
    for start in into.keys() {
        let mut at = start;
        // Bounded: a merge cycle (opposite merges on two devices) is broken at seed time.
        for _ in 0..into.len() {
            match into.get(at) {
                Some(Some(next)) => at = next,
                _ => break,
            }
        }
        out.insert(start.clone(), at.clone());
    }
    Ok(out)
}

/// The newest activity of a client can be on another computer: some kinds (email, slides) are
/// never sent, others only as the sync choices allow, and what is filed under a topic is
/// worked out on each computer. True when anything here came from another device.
/// (A topic page that came from one is stored without this device's own publish time. This
/// device's next page replaces it and carries the answer on.)
fn has_other_device(store: &Store) -> rusqlite::Result<bool> {
    let Some(own) = store.own_device_id() else {
        // No sync identity, so nothing can have come from elsewhere.
        return Ok(false);
    };
    store.conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM meeting WHERE device_id != ?1) \
           OR EXISTS (SELECT 1 FROM items WHERE local_seq IS NOT NULL AND device_id < ?1) \
           OR EXISTS (SELECT 1 FROM items WHERE local_seq IS NOT NULL AND device_id > ?1) \
           OR EXISTS (SELECT 1 FROM topic_page_snapshot \
                      WHERE own_published_at_unix_ms IS NOT published_at_unix_ms \
                        OR json_extract(payload, '$.threads.quiet_here_only') = 1)",
        params![own],
        |r| r.get(0),
    )
}

/// What a client's status and place in the list are worked out from: on a computer from its
/// own store, on a phone from the summary a computer sent.
struct Facts {
    /// The counted items' dates, earliest first, without those still to check.
    due: Vec<NaiveDate>,
    /// Counted items each way.
    you_owe: i64,
    owed_to_you: i64,
    last_activity: Option<i64>,
    /// The next meeting's start.
    next_meeting: Option<i64>,
    /// Another device may hold activity that is missing here.
    other_device: bool,
}

struct Judged {
    status: ThreadStatus,
    overdue: i64,
    /// The earliest date from today on.
    due: Option<NaiveDate>,
    quiet_days: Option<i64>,
    quiet_here_only: bool,
    /// Whether it is a row at all.
    qualifies: bool,
    /// The group in the list, then the date within it.
    group: u8,
    near: i64,
}

/// The status and order rules. Nothing else decides either.
fn judge<Tz: TimeZone>(tz: &Tz, now: i64, f: &Facts) -> Judged {
    let today = day_of(tz, now);
    let overdue = f.due.iter().filter(|d| date_state(**d, today) == DueState::Overdue).count();
    let due = f.due.get(overdue).copied();
    let due_soon = due.is_some_and(|d| date_state(d, today) == DueState::DueSoon);
    let idle_days = f.last_activity.map(|t| (today - day_of(tz, t)).num_days());
    // Nothing filed here at all says something only when another computer may know more.
    let idle = idle_days.map_or(f.other_device, |d| d >= QUIET_DAYS);
    let status = if overdue > 0 {
        ThreadStatus::Overdue
    } else if due_soon {
        ThreadStatus::DueSoon
    } else if f.owed_to_you > 0 && f.you_owe == 0 {
        ThreadStatus::Waiting
    } else if idle && f.next_meeting.is_none() {
        ThreadStatus::Quiet
    } else {
        ThreadStatus::OnTrack
    };
    let quiet = status == ThreadStatus::Quiet;
    let group = match status {
        ThreadStatus::Overdue => 0,
        ThreadStatus::DueSoon => 1,
        _ if f.next_meeting.is_some_and(|m| day_of(tz, m) == today) => 2,
        ThreadStatus::Waiting => 3,
        ThreadStatus::OnTrack => 4,
        ThreadStatus::Quiet => 5,
    };
    let due_at = due.map(|d| day_start(tz, d));
    // The date that put the row in its group; else whichever comes first.
    let near = match group {
        0 => f.due.first().map(|d| day_start(tz, *d)),
        1 => due_at,
        2 => f.next_meeting,
        _ => due_at.into_iter().chain(f.next_meeting).min(),
    };
    Judged {
        status,
        overdue: overdue as i64,
        due,
        quiet_days: idle_days.filter(|_| quiet),
        quiet_here_only: quiet && f.other_device,
        qualifies: f.last_activity.is_some_and(|t| now - t <= OLDER_DAYS * DAY_MS)
            || f.next_meeting.is_some()
            || f.you_owe + f.owed_to_you > 0,
        group,
        near: near.unwrap_or(i64::MAX),
    }
}

/// Every named topic's row. `only`: build the marks of just this topic (the detail).
fn build<Tz: TimeZone>(
    store: &Store,
    tz: &Tz,
    (start, end, now): (i64, i64, i64),
    only: Option<i64>,
) -> rusqlite::Result<Vec<Built>> {
    let conn = &store.conn;
    let topics = store.live_topic_refs()?;
    if topics.is_empty() {
        return Ok(vec![]);
    }
    let today = day_of(tz, now);
    let roots = root_keys(conn)?;
    let mut steps: HashMap<String, Vec<LoadedStep>> = HashMap::new();
    for s in load_steps(conn, None)? {
        if let Some(root) = roots.get(&s.topic_key) {
            steps.entry(root.clone()).or_default().push(s);
        }
    }
    let excluded: HashSet<String> = conn
        .prepare("SELECT topic_key FROM client_control WHERE exclude_hosted != 0")?
        .query_map([], |r| r.get::<_, String>(0))?
        .filter_map(|k| k.map(|k| roots.get(&k).cloned()).transpose())
        .collect::<rusqlite::Result<_>>()?;
    let filed = Filed::load(conn, &topics.iter().map(|t| t.0.topic_id).collect())?;
    let sources = sources(conn, &filed)?;
    let mut happened = happened(conn, &sources, start, now)?;
    let events = upcoming_events_until(conn, now, end, MAX_EVENTS)?;
    let mut coming: HashMap<i64, Vec<usize>> = HashMap::new();
    for (n, of) in topics_of_events(conn, &events, &filed)?.into_iter().enumerate() {
        for t in of {
            coming.entry(t).or_default().push(n);
        }
    }
    let mut notes = match notes_on() {
        true => {
            let by_key = topics.iter().map(|t| (t.0.key.as_str(), t.0.topic_id)).collect();
            filed_notes(conn, &roots, &by_key)?
        }
        false => HashMap::new(),
    };
    let other_device = has_other_device(store)?;
    let (first_day, last_day) = (day_of(tz, start), day_of(tz, end - 1));

    let mut out = Vec::with_capacity(topics.len());
    for (topic, kind) in topics {
        let id = topic.topic_id;
        let act = activity(conn, sources.get(&id).map_or(&[], Vec::as_slice), now)?;
        // As the topic page's `stale`: no members here yet is not stale.
        let active = !act.newest.is_some_and(|t| now - t > OLDER_DAYS * DAY_MS);
        let mut steps = steps.remove(&topic.key).unwrap_or_default();
        count_steps(&mut steps, active, today);
        let open = steps.iter().filter(|s| s.view.status == "open").count() as i64;
        let counted: Vec<LoadedStep> = steps.into_iter().filter(|s| s.view.counted).collect();
        let n = |dir: &str| counted.iter().filter(|s| s.view.direction == dir).count() as i64;
        let (you_owe, owed_to_you) = (n("mine"), n("owed"));
        let to_review = if active { open - counted.len() as i64 } else { 0 };
        let mine: &[usize] = coming.get(&id).map_or(&[], Vec::as_slice);
        let next_meeting = mine.first().map(|&n| &events[n]).map(|e| ThreadMeeting {
            title: e.title.clone(),
            start_unix_ms: e.ts,
            event_id: e.external_id.as_deref().map(|x| event_id_of(x).to_string()),
        });
        // A note is the person's own work, not contact with the client. Like the topic page, it
        // does not bring a stale topic's steps back (`act.newest`).
        let notes = notes.remove(&id).unwrap_or_default();
        let last_activity = act.last.max(notes.iter().map(|n| n.at).find(|&at| at <= now));
        let facts = Facts {
            due: trusted_dates(&counted),
            you_owe,
            owed_to_you,
            last_activity,
            next_meeting: next_meeting.as_ref().map(|m| m.start_unix_ms),
            other_device,
        };
        let judged = judge(tz, now, &facts);

        let mut marks = Marks::default();
        if only.is_none_or(|t| t == id) {
            for (kind, h) in happened.remove(&id).unwrap_or_default() {
                marks.add(day_of(tz, h.at), kind, h);
            }
            for h in notes.into_iter().filter(|n| (start..=now).contains(&n.at)) {
                marks.add(day_of(tz, h.at), MarkKind::Note, h);
            }
            for e in mine.iter().map(|&n| &events[n]) {
                let h = Happened { at: e.ts, title: e.title.clone(), source: None, note: None };
                marks.add(day_of(tz, e.ts), MarkKind::NextMeeting, h);
            }
        }
        let mut due_marks: Vec<ThreadMark> = Vec::new();
        for (day, items) in due_by_day(&counted, first_day, last_day) {
            let first = items[0];
            let tone = match first.view.due_state {
                DueState::Check => DueState::Later,
                s => s,
            };
            due_marks.push(ThreadMark {
                day: day.to_string(),
                kind: MarkKind::Due,
                count: items.len() as i64,
                at_unix_ms: day_start(tz, day),
                title: first.view.text.clone(),
                open: first.open_target(conn)?,
                note_id: None,
                tone: Some(tone),
            });
        }
        let mut marks = marks.finish(conn)?;
        marks.extend(due_marks);
        marks.sort_by_key(|m| (m.at_unix_ms, m.kind));

        out.push(Built {
            qualifies: judged.qualifies,
            order: (judged.group, judged.near, topic.name.to_lowercase(), topic.key.clone()),
            row: ThreadRow {
                excluded: excluded.contains(&topic.key),
                topic,
                kind,
                status: judged.status,
                overdue: judged.overdue,
                due_date: judged.due.map(|d| d.to_string()),
                quiet_days: judged.quiet_days,
                quiet_here_only: judged.quiet_here_only,
                you_owe,
                owed_to_you,
                to_review,
                next_meeting,
                last_contact_unix_ms: act.contact,
                last_activity_unix_ms: last_activity,
                marks,
            },
            counted,
        });
    }
    Ok(out)
}

fn step_day(s: &LoadedStep) -> Option<NaiveDate> {
    s.view.due_date.as_deref()?.parse().ok()
}

/// The dates of counted items that need no check, earliest first.
fn trusted_dates(counted: &[LoadedStep]) -> Vec<NaiveDate> {
    let trusted = |s: &&LoadedStep| s.view.due_state != DueState::Check;
    let mut out: Vec<NaiveDate> = counted.iter().filter(trusted).filter_map(step_day).collect();
    out.sort_unstable();
    out
}

/// Counted items by due day within the window; a trusted date before one still to check, then
/// the newest first.
fn due_by_day(
    counted: &[LoadedStep],
    first: NaiveDate,
    last: NaiveDate,
) -> BTreeMap<NaiveDate, Vec<&LoadedStep>> {
    let mut out: BTreeMap<NaiveDate, Vec<&LoadedStep>> = BTreeMap::new();
    for s in counted {
        if let Some(d) = step_day(s).filter(|d| (first..=last).contains(d)) {
            out.entry(d).or_default().push(s);
        }
    }
    for items in out.values_mut() {
        // Stable, and `counted` is newest first.
        items.sort_by_key(|s| s.view.due_state == DueState::Check);
    }
    out
}

impl Store {
    /// Home's Clients tab. `start` is local midnight seven days ago, `end` the local end of
    /// the day seven days ahead.
    pub fn client_threads(
        &self,
        start_unix_ms: i64,
        end_unix_ms: i64,
        now_unix_ms: i64,
    ) -> rusqlite::Result<ClientThreads> {
        #[cfg(any(debug_assertions, feature = "dev-switches"))]
        if made_up::wanted() {
            return Ok(made_up::rows());
        }
        self.client_threads_in(&Local, start_unix_ms, end_unix_ms, now_unix_ms)
    }

    pub(crate) fn client_threads_in<Tz: TimeZone>(
        &self,
        tz: &Tz,
        start: i64,
        end: i64,
        now: i64,
    ) -> rusqlite::Result<ClientThreads> {
        let mut built = build(self, tz, (start, end, now), None)?;
        let named_topics = built.len() as i64;
        built.retain(|b| b.qualifies);
        built.sort_by(|a, b| a.order.cmp(&b.order));
        Ok(ClientThreads { named_topics, rows: built.into_iter().map(|b| b.row).collect() })
    }

    /// Every named topic's summary by topic key, as this computer knows it.
    pub(super) fn thread_summaries_in<Tz: TimeZone>(
        &self,
        tz: &Tz,
        now: i64,
    ) -> rusqlite::Result<HashMap<String, ThreadSummary>> {
        let end = day_start(tz, day_of(tz, now) + Days::new(WINDOW_DAYS + 1));
        let other_device = has_other_device(self)?;
        // From now on: no marks of the past week, which a summary does not carry.
        let built = build(self, tz, (now, end, now), None)?;
        Ok(built
            .into_iter()
            .map(|Built { row, counted, .. }| {
                let dates = trusted_dates(&counted).into_iter().take(SUMMARY_DATES);
                let summary = ThreadSummary {
                    you_owe: row.you_owe,
                    owed_to_you: row.owed_to_you,
                    due_dates: dates.map(|d| d.to_string()).collect(),
                    excluded: row.excluded,
                    last_activity_unix_ms: row.last_activity_unix_ms,
                    quiet_here_only: other_device,
                    next_meeting: row
                        .next_meeting
                        .map(|m| PhoneMeeting { title: m.title, start_unix_ms: m.start_unix_ms }),
                };
                (row.topic.key, summary)
            })
            .collect())
    }

    /// The phones' Clients list, from the topic pages computers sent. Status and order are
    /// worked out at `now_unix_ms`, so "Due" and "Quiet" stay right between syncs.
    pub fn client_threads_phone(&self, now_unix_ms: i64) -> rusqlite::Result<PhoneThreads> {
        self.client_threads_phone_in(&Local, now_unix_ms)
    }

    pub(crate) fn client_threads_phone_in<Tz: TimeZone>(
        &self,
        tz: &Tz,
        now: i64,
    ) -> rusqlite::Result<PhoneThreads> {
        let snaps = self.topic_page_snapshots()?;
        let mut rows: Vec<_> = snaps.into_iter().filter_map(|s| phone_row(tz, now, s)).collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(PhoneThreads { rows: rows.into_iter().map(|r| r.1).collect() })
    }

    /// One client, opened. `None` unless `topic_id` is (or was merged into) a named topic.
    pub fn client_thread_detail(
        &self,
        topic_id: i64,
        now_unix_ms: i64,
    ) -> rusqlite::Result<Option<ClientThreadDetail>> {
        #[cfg(any(debug_assertions, feature = "dev-switches"))]
        if made_up::wanted() {
            return Ok(made_up::detail(topic_id));
        }
        self.client_thread_detail_in(&Local, topic_id, now_unix_ms)
    }

    pub(crate) fn client_thread_detail_in<Tz: TimeZone>(
        &self,
        tz: &Tz,
        topic_id: i64,
        now: i64,
    ) -> rusqlite::Result<Option<ClientThreadDetail>> {
        let Some(topic) = self.live_topic_ref(topic_id)? else { return Ok(None) };
        let today = day_of(tz, now);
        let window = (
            day_start(tz, today - Days::new(WINDOW_DAYS)),
            day_start(tz, today + Days::new(WINDOW_DAYS + 1)),
            now,
        );
        let built = build(self, tz, window, Some(topic.topic_id))?;
        let Some(Built { row, mut counted, .. }) =
            built.into_iter().find(|b| b.row.topic.topic_id == topic.topic_id)
        else {
            return Ok(None);
        };
        counted.sort_by_key(|s| {
            let trusted = s.view.due_state != DueState::Check;
            (step_day(s).filter(|_| trusted).unwrap_or(NaiveDate::MAX), Reverse(s.view.asked_at_unix_ms))
        });
        let items = |dir: &str| -> rusqlite::Result<Vec<ThreadItem>> {
            counted
                .iter()
                .filter(|s| s.view.direction == dir)
                .map(|s| {
                    Ok(ThreadItem {
                        key: s.view.key.clone(),
                        text: s.view.text.clone(),
                        direction: s.view.direction.clone(),
                        due_date: s.view.due_date.clone(),
                        due_state: s.view.due_state,
                        source_kind: s.view.source_kind.clone(),
                        source_title: s.view.source_title.clone(),
                        open: s.open_target(&self.conn)?,
                        asked_at_unix_ms: s.view.asked_at_unix_ms,
                    })
                })
                .collect()
        };
        Ok(Some(ClientThreadDetail { you_owe: items("mine")?, owed_to_you: items("owed")?, row }))
    }
}

#[cfg(test)]
#[path = "threads_tests.rs"]
mod tests;

#[cfg(all(test, any(debug_assertions, feature = "dev-switches")))]
#[path = "threads_made_up_tests.rs"]
mod made_up_tests;
