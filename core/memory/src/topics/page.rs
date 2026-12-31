//! The topic page: one seed topic's role, key date or step to lead with, next meeting, and
//! steps (You owe, Owed to you, Done, Older); the topic list; and the lookups that tie a
//! meeting, a calendar event or free text to a topic.

use std::collections::{HashMap, HashSet};

use chrono::{Local, NaiveDate, TimeZone};
use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::{Deserialize, Serialize};

use super::aliases::{alias_hits, live_seeds};
use super::entities::parse_addresses;
use super::index::calendar_series_key;
use super::owed::{assess, DueState, OwedItem};
use super::read::{
    members, next_event_in, open_target, series_topic, upcoming_events, OpenTarget, TopicMember,
    UpcomingEvent, UpcomingEvents,
};
use super::steps::{bulk_email_items, completed_items, primary_topic_for_source};
use crate::Store;

const DAY_MS: i64 = 86_400_000;
/// A topic with nothing newer than this is stale.
pub(super) const OLDER_DAYS: i64 = 60;
const RECENT: usize = 20;
/// An edited topic within this distance (in signal space) lends its wording.
const NEAREST: f64 = 0.25;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicRef {
    pub topic_id: i64,
    pub key: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicListEntry {
    pub topic: TopicRef,
    pub kind: Option<String>,
    pub next_meeting_unix_ms: Option<i64>,
    pub open_mine: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StepView {
    pub key: String,
    pub text: String,
    pub direction: String,
    pub source_kind: String,
    pub source_title: String,
    pub from_screen: bool,
    pub open: Option<OpenTarget>,
    pub asked_at_unix_ms: i64,
    pub due_date: Option<String>,
    pub status: String,
    pub confirmed: bool,
    pub note: Option<String>,
    pub closed_by: Option<String>,
    /// When the step row last changed (for a done step, about when it was done).
    pub updated_at_unix_ms: i64,
    /// Counts on Home (see `owed`). An open step of an active topic that does not is
    /// "To review".
    pub counted: bool,
    pub due_state: DueState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SummaryLead {
    Date {
        label: String,
        date: String,
    },
    Step {
        text: String,
        due_date: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NextMeeting {
    pub title: String,
    pub start_unix_ms: i64,
    /// (email domain, attendees), largest first.
    /// Attendees other than Mike, by email domain.
    pub attendees_by_org: Vec<(String, i64)>,
    /// Attendees whose address is exactly one of Mike's (case-insensitive).
    pub me: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleView {
    pub text: String,
    pub edited: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TopicPage {
    pub topic: TopicRef,
    pub kind: Option<String>,
    pub role: RoleView,
    pub lead: Option<SummaryLead>,
    pub next_meeting: Option<NextMeeting>,
    pub you_owe: Vec<StepView>,
    pub owed_to_you: Vec<StepView>,
    pub done: Vec<StepView>,
    pub older: Vec<StepView>,
    /// The first 20 members, newest first.
    pub recent: Vec<TopicMember>,
    pub recent_total: i64,
    /// The first 20 notes filed here, newest edit first. Phone snapshots leave them out.
    pub notes: Vec<crate::notes::NoteSummary>,
    pub notes_total: i64,
}

/// A role edit as it travels between devices (`topic_role` sync rows).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TopicRolePayload {
    pub topic_key: String,
    pub text: String,
    pub signals: Vec<f64>,
    pub deleted: bool,
    pub updated_at_unix_ms: i64,
}

fn role_payload(conn: &Connection, topic_key: &str) -> rusqlite::Result<Option<TopicRolePayload>> {
    conn.query_row(
        "SELECT topic_key, text, signals, deleted, updated_at_unix_ms FROM topic_role WHERE topic_key = ?1",
        [topic_key],
        |r| {
            let signals: String = r.get(2)?;
            Ok(TopicRolePayload {
                topic_key: r.get(0)?,
                text: r.get(1)?,
                signals: serde_json::from_str(&signals).unwrap_or_default(),
                deleted: r.get(3)?,
                updated_at_unix_ms: r.get(4)?,
            })
        },
    )
    .optional()
}

/// Queues the stored role edit for `topic_key` for sync, in the caller's transaction.
pub(crate) fn enqueue_role_row(
    store: &Store,
    tx: &Transaction<'_>,
    topic_key: &str,
) -> rusqlite::Result<()> {
    match role_payload(tx, topic_key)? {
        Some(p) => store.enqueue_topic_page_outbox(
            tx,
            crate::OUTBOX_ROW_TYPE_TOPIC_ROLE,
            p.topic_key.clone(),
            &p,
        ),
        None => Ok(()),
    }
}

fn local_day(ms: i64) -> NaiveDate {
    Local
        .timestamp_millis_opt(ms)
        .single()
        .map(|d| d.date_naive())
        .unwrap_or_default()
}

/// The live seed topic `topic_id` is (or was merged into), with its kind.
fn live_topic(
    conn: &Connection,
    topic_id: i64,
) -> rusqlite::Result<Option<(TopicRef, Option<String>)>> {
    conn.query_row(
        "SELECT t.id, s.key, t.name, s.kind FROM topic t JOIN topic_seed s ON s.topic_id = t.id \
         WHERE t.id = (SELECT COALESCE(merged_into, id) FROM topic WHERE id = ?1) \
           AND t.merged_into IS NULL AND s.deleted = 0 AND s.merged_into_key IS NULL",
        [topic_id],
        |r| {
            Ok((
                TopicRef {
                    topic_id: r.get(0)?,
                    key: r.get(1)?,
                    name: r.get(2)?,
                },
                r.get(3)?,
            ))
        },
    )
    .optional()
}

pub(crate) fn topic_ref(conn: &Connection, topic_id: i64) -> rusqlite::Result<Option<TopicRef>> {
    Ok(live_topic(conn, topic_id)?.map(|(t, _)| t))
}

/// `key` plus every seed key whose `merged_into_key` chain ends at it: their steps, dates
/// and roles belong to this topic.
fn merged_keys(conn: &Connection, key: &str) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn
        .prepare("SELECT key, merged_into_key FROM topic_seed WHERE merged_into_key IS NOT NULL")?;
    let links: HashMap<String, String> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = vec![key.to_string()];
    for start in links.keys() {
        let mut at = start;
        // Bounded: a merge cycle (opposite merges on two devices) is broken at seed time.
        for _ in 0..links.len() {
            match links.get(at) {
                Some(next) => at = next,
                None => break,
            }
        }
        if at == key {
            out.push(start.clone());
        }
    }
    Ok(out)
}

fn keys_json(keys: &[String]) -> String {
    serde_json::to_string(keys).unwrap_or_default()
}

/// A step row with what listing, counting and linking it need.
pub(super) struct LoadedStep {
    /// `open`, `counted` and `due_state` are not filled in yet.
    pub view: StepView,
    pub topic_key: String,
    /// The person edited it.
    edited: bool,
    /// For a closed step, about when it closed. Not always `updated_at`: a meeting step can
    /// read as done because its action item was checked off later.
    closed_at_unix_ms: i64,
    /// The source's kind and row, when it is on this device and not a stub.
    source: Option<(String, Option<i64>)>,
}

impl LoadedStep {
    /// A link to the source; none when it is not on this device (or is a stub).
    pub(super) fn open_target(&self, conn: &Connection) -> rusqlite::Result<Option<OpenTarget>> {
        match &self.source {
            Some((kind, ref_id)) => open_target(conn, kind, *ref_id),
            None => Ok(None),
        }
    }
}

/// Steps of the topics `keys` (all topics when `None`), newest first, dismissed ones
/// included. Left out: the `none` direction, and open steps from bulk mail nobody confirmed.
/// An open meeting step whose action item is checked off here reads as done.
pub(super) fn load_steps(
    conn: &Connection,
    keys: Option<&[String]>,
) -> rusqlite::Result<Vec<LoadedStep>> {
    let of = match keys {
        Some(_) => "st.topic_key IN (SELECT value FROM json_each(?1))",
        None => "?1 IS NULL",
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT st.key, st.text, st.direction, st.source_kind, st.source_title, st.asked_at_unix_ms, \
           st.due_date, st.status, st.confirmed, st.note, st.closed_by, st.updated_at_unix_ms, \
           st.origin = 'user', st.topic_key, s.kind, s.ref_id, s.stub \
         FROM topic_step st LEFT JOIN topic_source s ON s.id = st.source_id \
         WHERE {of} AND st.direction != 'none' \
         ORDER BY st.asked_at_unix_ms DESC, st.key"
    ))?;
    type Src = (Option<String>, Option<i64>, Option<bool>);
    let rows: Vec<(LoadedStep, Src)> = stmt
        .query_map([keys.map(keys_json)], |r| {
            let kind: String = r.get(3)?;
            let updated: i64 = r.get(11)?;
            let view = StepView {
                key: r.get(0)?,
                text: r.get(1)?,
                direction: r.get(2)?,
                from_screen: kind == "episode",
                source_kind: kind,
                source_title: r.get(4)?,
                open: None,
                asked_at_unix_ms: r.get(5)?,
                due_date: r.get(6)?,
                status: r.get(7)?,
                confirmed: r.get(8)?,
                note: r.get(9)?,
                closed_by: r.get(10)?,
                updated_at_unix_ms: updated,
                counted: false,
                due_state: DueState::None,
            };
            let step = LoadedStep {
                view,
                topic_key: r.get(13)?,
                edited: r.get(12)?,
                closed_at_unix_ms: updated,
                source: None,
            };
            Ok((step, (r.get(14)?, r.get(15)?, r.get(16)?)))
        })?
        .collect::<rusqlite::Result<_>>()?;
    // What the open steps' emails and meetings say, read once for all of them.
    let refs = |kind: &str, unconfirmed: bool| -> Vec<i64> {
        rows.iter()
            .filter(|(s, _)| s.view.status == "open" && !(unconfirmed && s.view.confirmed))
            .filter(|(_, src)| src.0.as_deref() == Some(kind))
            .filter_map(|(_, src)| src.1)
            .collect()
    };
    let bulk = bulk_email_items(conn, &refs("email", true))?;
    let checked_off = completed_items(conn, &refs("meeting", false))?;
    let mut out = Vec::with_capacity(rows.len());
    for (mut s, (kind, ref_id, stub)) in rows {
        if s.view.status == "open" {
            match (kind.as_deref(), ref_id) {
                // Read from bulk mail before it was skipped. Nothing is deleted.
                (Some("email"), Some(id)) if !s.view.confirmed && bulk.contains(&id) => continue,
                (Some("meeting"), Some(id)) if s.view.source_kind == "meeting" => {
                    let hash = s.view.key.rsplit_once("#h").map(|(_, h)| h.to_string());
                    if let Some(at) = hash.and_then(|h| checked_off.get(&(id, h))) {
                        s.view.status = "done".into();
                        s.closed_at_unix_ms = s.closed_at_unix_ms.max(*at);
                    }
                }
                _ => {}
            }
        }
        if let (Some(kind), Some(false)) = (kind, stub) {
            s.source = Some((kind, ref_id));
        }
        out.push(s);
    }
    Ok(out)
}

/// Fills in `counted` and `due_state` over all of one topic's steps, merged keys included.
/// `active`: the topic is not [`stale`]; `today` is the local date.
pub(super) fn count_steps(steps: &mut [LoadedStep], active: bool, today: NaiveDate) {
    let items: Vec<OwedItem> = steps
        .iter()
        .map(|s| OwedItem {
            text: &s.view.text,
            direction: &s.view.direction,
            status: &s.view.status,
            source_kind: &s.view.source_kind,
            due_date: s.view.due_date.as_deref(),
            confirmed: s.view.confirmed,
            edited: s.edited,
            asked_at_unix_ms: s.view.asked_at_unix_ms,
            updated_at_unix_ms: s.closed_at_unix_ms,
        })
        .collect();
    let assessed = assess(&items, active, today);
    for (s, a) in steps.iter_mut().zip(assessed) {
        s.view.counted = a.counted;
        s.view.due_state = a.due_state;
    }
}

/// The topic's visible steps (nothing dismissed), newest first, counted and linked.
pub(super) fn steps(
    conn: &Connection,
    keys: &[String],
    active: bool,
    today: NaiveDate,
) -> rusqlite::Result<Vec<StepView>> {
    let mut rows = load_steps(conn, Some(keys))?;
    count_steps(&mut rows, active, today);
    rows.retain(|s| s.view.status != "dismissed");
    rows.into_iter()
        .map(|mut s| {
            s.view.open = s.open_target(conn)?;
            Ok(s.view)
        })
        .collect()
}

/// The topic's newest member is over 60 days old: its open steps are "Older". A topic with
/// no members here yet (steps pulled before indexing) is not.
fn stale(conn: &Connection, topic_id: i64, now_ms: i64) -> rusqlite::Result<bool> {
    let last: Option<i64> = conn.query_row(
        "SELECT MAX(s.ts_unix_ms) FROM topic_member m JOIN topic_source s ON s.id = m.source_id \
         WHERE m.topic_id = ?1 AND m.origin != 'removed' AND s.kind != 'note'",
        [topic_id],
        |r| r.get(0),
    )?;
    Ok(last.is_some_and(|t| now_ms - t > OLDER_DAYS * DAY_MS))
}

/// (email domain, attendees) of a calendar item, largest first, then by domain, leaving out
/// attendees whose address is one of `mine` (lowercase); those are counted in the second value.
fn attendees_by_org(
    conn: &Connection,
    item_id: Option<i64>,
    mine: &HashSet<String>,
) -> rusqlite::Result<(Vec<(String, i64)>, i64)> {
    let actors: Option<String> = match item_id {
        Some(id) => conn
            .query_row("SELECT actors FROM items WHERE id = ?1", [id], |r| r.get(0))
            .optional()?
            .flatten(),
        None => None,
    };
    let mut counts: HashMap<String, i64> = HashMap::new();
    let mut me = 0;
    let list: Vec<String> = actors
        .and_then(|a| serde_json::from_str(&a).ok())
        .unwrap_or_default();
    for a in list.iter().flat_map(|a| parse_addresses(a)) {
        if mine.contains(&a.email.to_lowercase()) {
            me += 1;
        } else if let Some((_, domain)) = a.email.rsplit_once('@') {
            *counts.entry(domain.to_lowercase()).or_default() += 1;
        }
    }
    let mut out: Vec<(String, i64)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Ok((out, me))
}

/// One key date in `topic_extraction.dates`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyDate {
    pub date: String,
    pub label: String,
}

/// The earliest of the topic's key dates (from today on) and its open mine steps' due dates;
/// else the newest open mine step. The next meeting is shown beside it, not as a candidate.
/// `client_threads`: only steps that count on Home, and a date still to check is left out.
fn lead(
    conn: &Connection,
    keys: &[String],
    you_owe: &[StepView],
    now_ms: i64,
    client_threads: bool,
) -> rusqlite::Result<Option<SummaryLead>> {
    let today = local_day(now_ms).to_string();
    let mut stmt = conn.prepare(
        "SELECT dates FROM topic_extraction WHERE topic_key IN (SELECT value FROM json_each(?1))",
    )?;
    let mut dates: Vec<(String, String)> = Vec::new();
    for json in stmt.query_map([keys_json(keys)], |r| r.get::<_, String>(0))? {
        let found: Vec<KeyDate> = serde_json::from_str(&json?).unwrap_or_default();
        dates.extend(found.into_iter().map(|d| (d.date, d.label)));
    }
    let date = dates.into_iter().filter(|(d, _)| *d >= today).min();
    let due_date =
        |s: &StepView| s.due_date.clone().filter(|_| !client_threads || s.due_state != DueState::Check);
    // `you_owe` is newest first.
    let mut steps = you_owe.iter().filter(|s| !client_threads || s.counted).peekable();
    let newest = steps.peek().copied();
    let due = steps
        .filter_map(|s| due_date(s).map(|d| (d, s)))
        .min_by(|a, b| a.0.cmp(&b.0));
    let step = |s: &StepView| SummaryLead::Step {
        text: s.text.clone(),
        due_date: due_date(s),
    };
    Ok(match (date, due) {
        (Some((d, _)), Some((due, s))) if due < d => Some(step(s)),
        (Some((date, label)), _) => Some(SummaryLead::Date { label, date }),
        (None, Some((_, s))) => Some(step(s)),
        (None, None) => newest.map(step),
    })
}

/// `[share of topic emails from me, share with me in To, min(mine steps, 5) / 5,
/// share of topic meetings with a mine step]`.
fn role_signals(
    conn: &Connection,
    topic_id: i64,
    keys: &[String],
    me: &HashSet<String>,
) -> rusqlite::Result<[f64; 4]> {
    let mut stmt = conn.prepare(
        "SELECT i.actors FROM topic_member m JOIN topic_source s ON s.id = m.source_id \
           JOIN items i ON i.id = s.ref_id \
         WHERE m.topic_id = ?1 AND m.origin != 'removed' AND s.kind = 'email'",
    )?;
    let emails: Vec<Option<String>> = stmt
        .query_map([topic_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mine = |xs: &[String]| {
        xs.iter()
            .flat_map(|x| parse_addresses(x))
            .any(|a| me.contains(&a.email.to_lowercase()))
    };
    let (mut from, mut to) = (0, 0);
    for a in &emails {
        // actors: [From, To...]
        let list: Vec<String> = a
            .as_deref()
            .and_then(|a| serde_json::from_str(a).ok())
            .unwrap_or_default();
        if mine(&list[..list.len().min(1)]) {
            from += 1;
        }
        if list.len() > 1 && mine(&list[1..]) {
            to += 1;
        }
    }
    let share = |n: i64, d: i64| if d == 0 { 0.0 } else { n as f64 / d as f64 };
    let mine_steps: i64 = conn.query_row(
        "SELECT COUNT(*) FROM topic_step WHERE topic_key IN (SELECT value FROM json_each(?1)) \
         AND direction = 'mine' AND status != 'dismissed'",
        [keys_json(keys)],
        |r| r.get(0),
    )?;
    let (meetings, with_mine): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(EXISTS (SELECT 1 FROM topic_step st WHERE st.source_id = s.id \
           AND st.direction = 'mine' AND st.status != 'dismissed')), 0) \
         FROM topic_member m JOIN topic_source s ON s.id = m.source_id \
         WHERE m.topic_id = ?1 AND m.origin != 'removed' AND s.kind = 'meeting'",
        [topic_id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    let n = emails.len() as i64;
    Ok([
        share(from, n),
        share(to, n),
        mine_steps.min(5) as f64 / 5.0,
        share(with_mine, meetings),
    ])
}

/// Mike's edit for the topic; else the wording of the nearest edited topic (within 0.25);
/// else a rule on the signals.
fn infer_role(conn: &Connection, key: &str, s: [f64; 4]) -> rusqlite::Result<RoleView> {
    let mut stmt = conn.prepare(
        "SELECT topic_key, text, signals FROM topic_role WHERE deleted = 0 ORDER BY topic_key",
    )?;
    let rows: Vec<(String, String, String)> = stmt
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if let Some((_, text, _)) = rows.iter().find(|r| r.0 == key) {
        return Ok(RoleView {
            text: text.clone(),
            edited: true,
        });
    }
    let nearest = rows
        .iter()
        .filter_map(|(_, text, sig)| {
            let v: [f64; 4] = serde_json::from_str(sig).ok()?;
            let d = v
                .iter()
                .zip(s)
                .map(|(a, b)| (a - b).powi(2))
                .sum::<f64>()
                .sqrt();
            (d <= NEAREST).then_some((d, text))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let text = match nearest {
        Some((_, t)) => t.clone(),
        None if s[0] >= 0.3 || s[2] >= 0.4 => "lead".into(),
        None if s[1] >= 0.3 || s[3] > 0.0 => "supporting".into(),
        None => "kept informed".into(),
    };
    Ok(RoleView {
        text,
        edited: false,
    })
}

impl Store {
    /// Mike's addresses, lowercased, from `self_identity`.
    fn my_addresses(&self) -> rusqlite::Result<HashSet<String>> {
        Ok(self
            .self_identity()?
            .into_iter()
            .filter(|x| x.contains('@'))
            .map(|x| x.to_lowercase())
            .collect())
    }

    /// Live topic `topic_id` as a `TopicRef`, a merged topic followed to the topic it became;
    /// `None` for an unknown or dead topic.
    pub fn live_topic_ref(&self, topic_id: i64) -> rusqlite::Result<Option<TopicRef>> {
        topic_ref(&self.conn, topic_id)
    }

    /// The primary topic of the meeting's source.
    pub fn topic_for_meeting(&self, meeting_id: i64) -> rusqlite::Result<Option<TopicRef>> {
        let sid: Option<i64> = self
            .conn
            .query_row(
                "SELECT id FROM topic_source WHERE kind = 'meeting' AND ref_id = ?1",
                [meeting_id],
                |r| r.get(0),
            )
            .optional()?;
        match sid {
            Some(sid) => match primary_topic_for_source(&self.conn, sid)? {
                Some((id, _)) => topic_ref(&self.conn, id),
                None => Ok(None),
            },
            None => Ok(None),
        }
    }

    /// The topic item (`topic_source.kind`, `topic_source.ref_id`) an Ask citation of `kind`
    /// belongs to, as the topic index keys it. `kind` is the `llm::ContextItemRef` tag.
    /// `transcript` and `snapshot` ids are `items` ids (what citations carry): a transcript
    /// line is its meeting, a snapshot is its own `snapshot` item. `episode` is itself. A
    /// `capture` is its `capture` source if one exists, else the episode whose item range holds
    /// it. A `thread` (a `threads` id) is its first indexed email. A routine run, or a row that
    /// is missing (a live or foreign id), is `None`.
    pub fn topic_item_for_citation(
        &self,
        kind: &str,
        id: i64,
    ) -> rusqlite::Result<Option<(String, i64)>> {
        let has_source = |k: &str, r: i64| -> rusqlite::Result<bool> {
            Ok(self
                .conn
                .query_row(
                    "SELECT 1 FROM topic_source WHERE kind = ?1 AND ref_id = ?2",
                    params![k, r],
                    |_| Ok(()),
                )
                .optional()?
                .is_some())
        };
        let one = |sql: &str, p: &[&dyn rusqlite::ToSql]| -> rusqlite::Result<Option<i64>> {
            self.conn.query_row(sql, p, |r| r.get(0)).optional()
        };
        match kind {
            "transcript" => Ok(one(
                "SELECT thread_id FROM items WHERE id = ?1 AND kind = 'transcript' AND thread_id IS NOT NULL",
                &[&id],
            )?
            .map(|m| ("meeting".to_string(), m))),
            "snapshot" => Ok(one(
                "SELECT id FROM items WHERE id = ?1 AND kind = 'snapshot'",
                &[&id],
            )?
            .map(|i| ("snapshot".to_string(), i))),
            "episode" => Ok(one("SELECT id FROM episodes WHERE id = ?1", &[&id])?
                .map(|e| ("episode".to_string(), e))),
            "capture" => {
                if has_source("capture", id)? {
                    return Ok(Some(("capture".to_string(), id)));
                }
                Ok(one(
                    "SELECT e.id FROM episodes e JOIN items i ON i.device_id = e.device_id \
                     WHERE i.id = ?1 AND i.kind = 'capture' \
                       AND i.id BETWEEN e.start_item_id AND e.end_item_id \
                     ORDER BY e.id LIMIT 1",
                    &[&id],
                )?
                .map(|e| ("episode".to_string(), e)))
            }
            "thread" => Ok(one(
                "SELECT i.id FROM threads t JOIN items i ON i.kind = 'email' \
                   AND json_extract(i.refs, '$.gmail_thread_id') = t.external_thread_id \
                   AND json_extract(i.refs, '$.account_email') = t.account_email \
                 JOIN topic_source s ON s.kind = 'email' AND s.ref_id = i.id \
                 WHERE t.id = ?1 ORDER BY i.id LIMIT 1",
                &[&id],
            )?
            .map(|i| ("email".to_string(), i))),
            _ => Ok(None),
        }
    }

    /// The live topic holding the `topic_source` (`kind`, `ref_id`): a non-removed member,
    /// preferring the user's own filing, then a seed's, with a merged topic followed to the
    /// topic it became.
    pub fn live_topic_of_item(&self, kind: &str, ref_id: i64) -> rusqlite::Result<Option<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.topic_id FROM topic_source s JOIN topic_member m ON m.source_id = s.id \
             WHERE s.kind = ?1 AND s.ref_id = ?2 AND m.origin != 'removed' \
             ORDER BY CASE m.origin WHEN 'user' THEN 0 WHEN 'seed' THEN 1 WHEN 'jev' THEN 2 ELSE 3 END, \
                      m.topic_id",
        )?;
        let ids = stmt
            .query_map(params![kind, ref_id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            if let Some(t) = topic_ref(&self.conn, id)? {
                return Ok(Some(t.topic_id));
            }
        }
        Ok(None)
    }

    /// Whether the `topic_source` (`kind`, `ref_id`) is a non-removed member of live topic
    /// `topic_id`, whichever topic it prefers: every topic holding it counts, each merged topic
    /// followed to the topic it became (as [`Store::live_topic_of_item`] does). A `topic_id`
    /// merged away resolves to its survivor; an unknown or dead one holds nothing.
    pub fn item_in_topic(&self, kind: &str, ref_id: i64, topic_id: i64) -> rusqlite::Result<bool> {
        let Some(want) = topic_ref(&self.conn, topic_id)? else { return Ok(false) };
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT m.topic_id FROM topic_source s JOIN topic_member m ON m.source_id = s.id \
             WHERE s.kind = ?1 AND s.ref_id = ?2 AND m.origin != 'removed'",
        )?;
        let ids = stmt
            .query_map(params![kind, ref_id], |r| r.get::<_, i64>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for id in ids {
            if topic_ref(&self.conn, id)?.is_some_and(|t| t.topic_id == want.topic_id) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The key of live topic `topic_id` (its seed's key), a merged topic followed to the topic it
    /// became; `None` for an unknown or dead topic.
    pub fn topic_key(&self, topic_id: i64) -> rusqlite::Result<Option<String>> {
        Ok(topic_ref(&self.conn, topic_id)?.map(|t| t.key))
    }

    /// A calendar event's topic: its series' primary topic (Apple or Google ids), else the
    /// first seed topic its title names.
    pub fn topic_for_calendar_event(
        &self,
        event_id: &str,
        title: &str,
    ) -> rusqlite::Result<Option<TopicRef>> {
        for source in ["apple_calendar", "google_calendar"] {
            if let Some((id, _)) = series_topic(&self.conn, &calendar_series_key(source, event_id))?
            {
                return topic_ref(&self.conn, id);
            }
        }
        Ok(self.topics_named_in(title)?.into_iter().next())
    }

    /// Live seed topics whose aliases appear in `text`.
    pub fn topics_named_in(&self, text: &str) -> rusqlite::Result<Vec<TopicRef>> {
        let mut out = Vec::new();
        for id in alias_hits(text, &live_seeds(&self.conn)?) {
            out.extend(topic_ref(&self.conn, id)?);
        }
        Ok(out)
    }

    /// Live seed topics by name, each with its kind: the topics the list and the phone show.
    pub(crate) fn live_topic_refs(&self) -> rusqlite::Result<Vec<(TopicRef, Option<String>)>> {
        let mut stmt = self.conn.prepare(
            "SELECT t.id, s.key, t.name, s.kind FROM topic_seed s JOIN topic t ON t.id = s.topic_id \
             WHERE s.deleted = 0 AND s.merged_into_key IS NULL AND t.merged_into IS NULL \
             ORDER BY t.name COLLATE NOCASE, t.id",
        )?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    TopicRef {
                        topic_id: r.get(0)?,
                        key: r.get(1)?,
                        name: r.get(2)?,
                    },
                    r.get(3)?,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(rows)
    }

    /// Live seed topics by name, with what the list's hint needs.
    pub fn topic_page_list(&self, now_ms: i64) -> rusqlite::Result<Vec<TopicListEntry>> {
        self.topic_page_list_in(now_ms, super::threads::enabled())
    }

    /// `only_counted`: `open_mine` is the number that counts on Home, not every open step.
    fn topic_page_list_in(
        &self,
        now_ms: i64,
        only_counted: bool,
    ) -> rusqlite::Result<Vec<TopicListEntry>> {
        let conn = &self.conn;
        let rows = self.live_topic_refs()?;
        let mut out = Vec::with_capacity(rows.len());
        // Read the coming events once for every topic, not once per topic.
        let events = upcoming_events(conn, now_ms)?;
        for (topic, kind) in rows {
            // As the page's "You owe": open mine steps of a topic active in the last 60 days.
            let open_mine = if stale(conn, topic.topic_id, now_ms)? {
                0
            } else {
                // Without the links the page needs: the list only counts.
                let mut steps = load_steps(conn, Some(&merged_keys(conn, &topic.key)?))?;
                count_steps(&mut steps, true, local_day(now_ms));
                steps
                    .iter()
                    .filter(|s| s.view.status == "open" && s.view.direction == "mine")
                    .filter(|s| s.view.counted || !only_counted)
                    .count() as i64
            };
            out.push(TopicListEntry {
                next_meeting_unix_ms: next_event_in(conn, topic.topic_id, &events)?
                    .map(|e| e.ts_unix_ms),
                topic,
                kind,
                open_mine,
            });
        }
        Ok(out)
    }

    /// `None` unless `topic_id` is (or was merged into) a live seed topic.
    pub fn topic_page(&self, topic_id: i64, now_ms: i64) -> rusqlite::Result<Option<TopicPage>> {
        self.topic_page_with_events(topic_id, now_ms, &upcoming_events(&self.conn, now_ms)?)
    }

    /// [`topic_page`](Self::topic_page) over coming events read with
    /// [`upcoming_events_at`](Self::upcoming_events_at) at the same `now_ms`, so a pass over
    /// many topics reads them once.
    pub fn topic_page_with_upcoming(
        &self,
        topic_id: i64,
        now_ms: i64,
        events: &UpcomingEvents,
    ) -> rusqlite::Result<Option<TopicPage>> {
        self.topic_page_with_events(topic_id, now_ms, &events.events)
    }

    /// [`topic_page`](Self::topic_page) over coming events already read with `upcoming_events`
    /// at the same `now_ms`, so a pass over every topic reads them once.
    pub(crate) fn topic_page_with_events(
        &self,
        topic_id: i64,
        now_ms: i64,
        events: &[UpcomingEvent],
    ) -> rusqlite::Result<Option<TopicPage>> {
        let conn = &self.conn;
        let Some((topic, kind)) = live_topic(conn, topic_id)? else {
            return Ok(None);
        };
        let keys = merged_keys(conn, &topic.key)?;
        let older_only = stale(conn, topic.topic_id, now_ms)?;
        let (mut you_owe, mut owed_to_you, mut done, mut older) = (vec![], vec![], vec![], vec![]);
        for s in steps(conn, &keys, !older_only, local_day(now_ms))? {
            match (s.status.as_str(), s.direction.as_str()) {
                ("done", _) => done.push(s),
                _ if older_only => older.push(s),
                (_, "mine") => you_owe.push(s),
                _ => owed_to_you.push(s),
            }
        }
        let mine = self.my_addresses()?;
        let next_meeting = match next_event_in(conn, topic.topic_id, events)? {
            Some(ev) => {
                let (attendees_by_org, me) = attendees_by_org(conn, ev.ref_id, &mine)?;
                Some(NextMeeting {
                    title: ev.title,
                    start_unix_ms: ev.ts_unix_ms,
                    attendees_by_org,
                    me,
                })
            }
            None => None,
        };
        let lead = lead(conn, &keys, &you_owe, now_ms, super::threads::enabled())?;
        let signals = role_signals(conn, topic.topic_id, &keys, &mine)?;
        let role = infer_role(conn, &topic.key, signals)?;
        let members = members(conn, topic.topic_id)?;
        let (notes, notes_total) = self.notes_of_topic(&topic.key, RECENT)?;
        Ok(Some(TopicPage {
            notes,
            notes_total,
            recent_total: members.len() as i64,
            recent: members.into_iter().take(RECENT).collect(),
            role,
            lead,
            next_meeting,
            you_owe,
            owed_to_you,
            done,
            older,
            topic,
            kind,
        }))
    }

    /// Stores Mike's wording of his role with the topic's current signals (which is how it
    /// teaches the nearest topics). Empty text goes back to inferred; the row stays so the
    /// latest write wins across devices.
    pub fn set_topic_role(&self, topic_key: &str, text: &str) -> rusqlite::Result<()> {
        let conn = &self.conn;
        let topic_id: i64 = conn.query_row(
            "SELECT topic_id FROM topic_seed WHERE key = ?1",
            [topic_key],
            |r| r.get(0),
        )?;
        let signals = role_signals(
            conn,
            topic_id,
            &merged_keys(conn, topic_key)?,
            &self.my_addresses()?,
        )?;
        let text = text.trim();
        let tx = conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO topic_role (topic_key, text, signals, deleted, updated_at_unix_ms) VALUES (?1, ?2, ?3, ?4, ?5) \
             ON CONFLICT(topic_key) DO UPDATE SET text = excluded.text, signals = excluded.signals, \
             deleted = excluded.deleted, updated_at_unix_ms = MAX(excluded.updated_at_unix_ms, updated_at_unix_ms + 1)",
            params![
                topic_key,
                text,
                serde_json::to_string(&signals).unwrap_or_default(),
                text.is_empty(),
                crate::now_unix_ms()
            ],
        )?;
        enqueue_role_row(self, &tx, topic_key)?;
        tx.commit()
    }

    /// Applies a role edit pulled from another device: last write wins (`incoming_wins`).
    /// Never enqueued.
    pub fn apply_synced_topic_role(&self, p: &TopicRolePayload) -> rusqlite::Result<()> {
        let tx = self.conn.unchecked_transaction()?;
        let wins = match role_payload(&tx, &p.topic_key)? {
            Some(l) => super::incoming_wins(p, p.updated_at_unix_ms, &l, l.updated_at_unix_ms),
            None => true,
        };
        if wins {
            tx.execute(
                "INSERT OR REPLACE INTO topic_role (topic_key, text, signals, deleted, updated_at_unix_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    p.topic_key,
                    p.text,
                    serde_json::to_string(&p.signals).unwrap_or_default(),
                    p.deleted,
                    p.updated_at_unix_ms
                ],
            )?;
        }
        tx.commit()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-11-08 12:00 UTC: the same calendar day in every zone from -11 to +11.
    const NOW: i64 = 1_794_139_200_000;

    fn sql(s: &Store, q: &str, p: impl rusqlite::Params) -> i64 {
        s.conn.execute(q, p).unwrap();
        s.conn.last_insert_rowid()
    }

    fn seed(s: &Store, name: &str) -> TopicRef {
        let t = s.create_seed_topic(name, &[], None).unwrap();
        TopicRef {
            topic_id: t.topic_id,
            key: t.key,
            name: t.name,
        }
    }

    /// A topic_source of `kind` filed on `topic` with `origin`.
    fn filed(s: &Store, topic: i64, kind: &str, ref_id: Option<i64>, ts: i64, origin: &str) -> i64 {
        let sid = sql(
            s,
            "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms) VALUES (?1, ?2, ?3, 't', 0)",
            params![kind, ref_id, ts],
        );
        sql(
            s,
            "INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, ?2, ?3)",
            params![topic, sid, origin],
        );
        sid
    }

    fn step(s: &Store, key: &str, topic_key: &str, dir: &str, status: &str, sid: Option<i64>) {
        sql(
            s,
            "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, \
             asked_at_unix_ms, status, updated_at_unix_ms, source_id) VALUES (?1, ?2, 'email:x', 'email', 'SOW', ?1, ?3, ?4, ?5, 0, ?6)",
            params![key, topic_key, dir, NOW - DAY_MS, status, sid],
        );
    }

    fn keys(v: &[StepView]) -> Vec<&str> {
        v.iter().map(|s| s.key.as_str()).collect()
    }

    fn event(s: &Store, ext: &str, ts: i64, title: &str, actors: &[&str]) -> i64 {
        sql(
            s,
            "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, external_id) \
             VALUES ('d', 'calendar_event', 'google_calendar', ?1, ?2, ?3, '', ?4)",
            params![ts, serde_json::to_string(actors).unwrap(), title, ext],
        )
    }

    #[test]
    fn page_splits_you_owe_owed_done_and_older() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        let sid = filed(&s, t.topic_id, "email", None, NOW - DAY_MS, "seed");
        step(&s, "mine", &t.key, "mine", "open", Some(sid));
        step(&s, "owed", &t.key, "owed", "open", Some(sid));
        step(&s, "done", &t.key, "mine", "done", Some(sid));
        step(&s, "none", &t.key, "none", "open", Some(sid));
        step(&s, "gone", &t.key, "mine", "dismissed", Some(sid));
        // An open meeting step whose action item was checked off here is done.
        let mid = sql(&s, "INSERT INTO meeting (device_id, start_unix_ms, title, attendees, trigger, status) VALUES ('d', 1, 'Sync', '[]', 'manual', 'done')", []);
        sql(&s, "INSERT INTO meeting_action_item (meeting_id, text, completed, order_index, source, created_unix_ms, updated_unix_ms) VALUES (?1, 'Send the SOW.', 1, 0, 'llm', 0, 0)", [mid]);
        let msid = filed(
            &s,
            t.topic_id,
            "meeting",
            Some(mid),
            NOW - 2 * DAY_MS,
            "seed",
        );
        let mkey = format!(
            "meeting:x#h{}",
            super::super::step_text::step_hash("Send the SOW.")
        );
        sql(
            &s,
            "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, \
             asked_at_unix_ms, status, updated_at_unix_ms, source_id) VALUES (?1, ?2, 'meeting:x', 'meeting', 'Sync', 'Send the SOW.', 'mine', 0, 'open', 0, ?3)",
            params![mkey, t.key, msid],
        );

        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(keys(&p.you_owe), vec!["mine"]);
        assert_eq!(keys(&p.owed_to_you), vec!["owed"]);
        assert_eq!(keys(&p.done), vec!["done", mkey.as_str()]);
        assert!(p.older.is_empty());
        assert_eq!(p.recent_total, 2);

        // Newest member 61 days old: open steps are Older; done stays Done.
        let old = seed(&s, "Beta");
        let osid = filed(&s, old.topic_id, "email", None, NOW - 61 * DAY_MS, "seed");
        step(&s, "o_mine", &old.key, "mine", "open", Some(osid));
        step(&s, "o_owed", &old.key, "owed", "open", Some(osid));
        step(&s, "o_done", &old.key, "mine", "done", Some(osid));
        let p = s.topic_page(old.topic_id, NOW).unwrap().unwrap();
        assert!(p.you_owe.is_empty() && p.owed_to_you.is_empty());
        assert_eq!(keys(&p.older), vec!["o_mine", "o_owed"]);
        assert_eq!(keys(&p.done), vec!["o_done"]);
    }

    #[test]
    fn open_steps_read_from_bulk_mail_are_not_listed() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        let item = sql(
            &s,
            "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, refs, external_id) \
             VALUES ('d', 'email', 'gmail', 1, json_array('News <news@x.com>'), 'n', '', '{\"list_unsubscribe\":true}', 'x')",
            [],
        );
        let sid = filed(&s, t.topic_id, "email", Some(item), NOW - DAY_MS, "seed");
        step(&s, "junk", &t.key, "mine", "open", Some(sid));
        step(&s, "kept", &t.key, "mine", "open", Some(sid));
        step(&s, "finished", &t.key, "mine", "done", Some(sid));
        sql(&s, "UPDATE topic_step SET confirmed = 1 WHERE key = 'kept'", []);
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(keys(&p.you_owe), vec!["kept"]);
        assert_eq!(keys(&p.done), vec!["finished"]);
        assert_eq!(s.topic_page_list(NOW).unwrap()[0].open_mine, 1);
    }

    #[test]
    fn counted_steps_and_the_list_number() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        filed(&s, t.topic_id, "email", None, NOW - DAY_MS, "seed");
        let set = |key: &str, what: &str| {
            sql(&s, &format!("UPDATE topic_step SET {what} WHERE key = ?1"), [key]);
        };
        step(&s, "send plan", &t.key, "mine", "open", None);
        step(&s, "call dana", &t.key, "mine", "open", None);
        set("call dana", "due_date = '2026-11-01'");
        step(&s, "book room", &t.key, "mine", "open", None);
        set("book room", "source_kind = 'episode', due_date = '2026-11-01'");
        step(&s, "review draft", &t.key, "owed", "open", None);
        s.apply_step_action("review draft", &super::super::steps::StepAction::Edit {
            text: "review draft".into(),
            due_date: Some("2026-11-10".into()),
        })
        .unwrap();
        // Dismissed: not listed, and its older twin does not count.
        step(&s, "sign form", &t.key, "mine", "dismissed", None);
        set("sign form", "updated_at_unix_ms = 9000000000000");
        step(&s, "sign form.", &t.key, "mine", "open", None);
        set("sign form.", "source_kind = 'meeting'");

        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        let states = |v: &[StepView]| -> Vec<(String, bool, DueState)> {
            v.iter().map(|s| (s.key.clone(), s.counted, s.due_state)).collect()
        };
        assert_eq!(states(&p.you_owe), vec![
            ("book room".into(), true, DueState::Check),
            ("call dana".into(), true, DueState::Overdue),
            ("send plan".into(), false, DueState::None),
            ("sign form.".into(), false, DueState::None),
        ]);
        assert_eq!(states(&p.owed_to_you), vec![("review draft".into(), true, DueState::DueSoon)]);
        // Before client threads: every open step. With them: the counted ones.
        assert!(super::super::threads::RELEASED);
        assert_eq!(s.topic_page_list_in(NOW, false).unwrap()[0].open_mine, 4);
        assert_eq!(s.topic_page_list_in(NOW, true).unwrap()[0].open_mine, 2);

        // The Summary line. Off: the earliest date of any open step. On: never a date still to check,
        // nor a step that is under To review.
        let lead_of = |on: bool, owe: &[StepView]| {
            match lead(&s.conn, std::slice::from_ref(&t.key), owe, NOW, on).unwrap() {
                Some(SummaryLead::Step { text, due_date }) => Some((text, due_date)),
                None => None,
                other => panic!("{other:?}"),
            }
        };
        let date = || Some("2026-11-01".to_string());
        assert_eq!(lead_of(false, &p.you_owe[..1]), Some(("book room".into(), date())));
        assert_eq!(lead_of(true, &p.you_owe[..1]), Some(("book room".into(), None)));
        assert_eq!(lead_of(true, &p.you_owe), Some(("call dana".into(), date())));
        assert_eq!(lead_of(false, &p.you_owe[2..]), Some(("send plan".into(), None)));
        assert_eq!(lead_of(true, &p.you_owe[2..]), None);

        // The topic goes stale: everything is Older and nothing counts.
        let later = NOW + 61 * DAY_MS;
        let p = s.topic_page(t.topic_id, later).unwrap().unwrap();
        assert_eq!(p.older.len(), 5);
        assert!(p.older.iter().all(|s| !s.counted));
        assert_eq!(s.topic_page_list_in(later, true).unwrap()[0].open_mine, 0);
    }

    #[test]
    fn copies_on_merged_topics_count_once() {
        let s = Store::open_in_memory().unwrap();
        let (keep, gone) = (seed(&s, "Maximus"), seed(&s, "Max"));
        for t in [&keep, &gone] {
            filed(&s, t.topic_id, "email", None, NOW - DAY_MS, "jev");
        }
        step(&s, "send the plan", &keep.key, "mine", "open", None);
        step(&s, "Send the plan.", &gone.key, "mine", "open", None);
        sql(&s, "UPDATE topic_step SET confirmed = 1", []);
        assert_eq!(s.topic_page_list_in(NOW, true).unwrap().len(), 2);
        s.merge_topics(keep.topic_id, gone.topic_id).unwrap();
        let list = s.topic_page_list_in(NOW, true).unwrap();
        assert_eq!((list.len(), list[0].open_mine), (1, 1));
        assert_eq!(s.topic_page_list_in(NOW, false).unwrap()[0].open_mine, 2);
    }

    #[test]
    fn merged_seed_steps_show_on_the_survivor() {
        let s = Store::open_in_memory().unwrap();
        let keep = seed(&s, "Maximus");
        let gone = seed(&s, "Max");
        let gone2 = seed(&s, "MX program");
        // `jev` members: a merge re-matches `seed` members, dropping them until the next pass.
        filed(&s, keep.topic_id, "email", None, NOW - DAY_MS, "jev");
        filed(&s, gone.topic_id, "email", None, NOW - DAY_MS, "jev");
        filed(&s, gone2.topic_id, "email", None, NOW - DAY_MS, "jev");
        step(&s, "a", &gone.key, "mine", "open", None);
        step(&s, "b", &gone2.key, "owed", "open", None);
        // gone2 -> gone, then gone -> keep: a chain of two.
        s.merge_topics(gone.topic_id, gone2.topic_id).unwrap();
        s.merge_topics(keep.topic_id, gone.topic_id).unwrap();
        let p = s.topic_page(keep.topic_id, NOW).unwrap().unwrap();
        assert_eq!(keys(&p.you_owe), vec!["a"]);
        assert_eq!(keys(&p.owed_to_you), vec!["b"]);
        // A merged id opens the survivor.
        let p = s.topic_page(gone.topic_id, NOW).unwrap().unwrap();
        assert_eq!(p.topic.key, keep.key);
        let list = s.topic_page_list(NOW).unwrap();
        // Not confirmed, so it is under To review and does not count.
        assert_eq!((list.len(), list[0].open_mine), (1, 0));
        sql(&s, "UPDATE topic_step SET confirmed = 1", []);
        assert_eq!(s.topic_page_list(NOW).unwrap()[0].open_mine, 1);
    }

    #[test]
    fn step_whose_source_is_gone_renders_without_link() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        filed(&s, t.topic_id, "email", None, NOW - DAY_MS, "seed");
        // A step pulled from another device whose source is not here.
        step(&s, "pulled", &t.key, "mine", "open", None);
        sql(
            &s,
            "UPDATE topic_step SET source_kind = 'episode' WHERE key = 'pulled'",
            [],
        );
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(keys(&p.you_owe), vec!["pulled"]);
        assert_eq!(p.you_owe[0].open, None);
        assert!(p.you_owe[0].from_screen);
        assert_eq!(p.you_owe[0].source_title, "SOW");
        // Pulled before this device has any member of the topic: still "You owe".
        let u = seed(&s, "Beta");
        step(&s, "early", &u.key, "mine", "open", None);
        let p = s.topic_page(u.topic_id, NOW).unwrap().unwrap();
        assert_eq!(keys(&p.you_owe), vec!["early"]);
    }

    fn mail(s: &Store, topic: i64, from: &str, to: &str) {
        let it = sql(
            s,
            "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, refs, external_id) \
             VALUES ('d', 'email', 'gmail', ?1, json_array(?2, ?3), 'News', 'b', '{}', ?2 || ?3 || random())",
            params![NOW - DAY_MS, from, to],
        );
        filed(s, topic, "email", Some(it), NOW - DAY_MS, "seed");
    }

    #[test]
    fn email_with_me_in_neither_from_nor_to_infers_kept_informed() {
        let s = Store::open_in_memory().unwrap();
        s.insert_connector_account("gmail", "mike@acme.com", true, 0, 0)
            .unwrap();
        let t = seed(&s, "Maximus");
        mail(&s, t.topic_id, "Pat <pat@x.com>", "list@x.com, ann@x.com");
        mail(&s, t.topic_id, "Pat <pat@x.com>", "team@x.com");
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(
            p.role,
            RoleView {
                text: "kept informed".into(),
                edited: false
            }
        );
        // Mike sends one of three: a third from me is "lead".
        mail(&s, t.topic_id, "Mike <MIKE@acme.com>", "pat@x.com");
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(p.role.text, "lead");
        // Mike in To on another topic: "supporting".
        let u = seed(&s, "Beta");
        mail(&s, u.topic_id, "Pat <pat@x.com>", "x@x.com, mike@acme.com");
        let p = s.topic_page(u.topic_id, NOW).unwrap().unwrap();
        assert_eq!(p.role.text, "supporting");
    }

    #[test]
    fn lead_is_the_nearest_date_or_due() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        filed(&s, t.topic_id, "email", None, NOW - DAY_MS, "seed");
        sql(
            &s,
            "INSERT INTO topic_extraction (source_key, topic_key, dates, model, extracted_at_unix_ms, updated_at_unix_ms) \
             VALUES ('email:x', ?1, ?2, 'm', 0, 0)",
            params![
                t.key,
                r#"[{"date":"2026-11-01","label":"kickoff"},{"date":"2026-11-14","label":"SOW due"}]"#
            ],
        );
        let tomorrow = NOW + DAY_MS;
        event(&s, "q1", tomorrow, "Maximus QBR", &[]);
        step(&s, "later", &t.key, "mine", "open", None);
        sql(
            &s,
            "UPDATE topic_step SET due_date = '2026-11-20' WHERE key = 'later'",
            [],
        );
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(
            p.lead,
            Some(SummaryLead::Date {
                label: "SOW due".into(),
                date: "2026-11-14".into()
            })
        );
        let nm = p.next_meeting.unwrap();
        assert_eq!(
            (nm.title.as_str(), nm.start_unix_ms),
            ("Maximus QBR", tomorrow)
        );
        // A due date before the key date leads.
        sql(
            &s,
            "UPDATE topic_step SET due_date = '2026-11-10' WHERE key = 'later'",
            [],
        );
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(
            p.lead,
            Some(SummaryLead::Step {
                text: "later".into(),
                due_date: Some("2026-11-10".into())
            })
        );
        // No dates at all: the newest open mine step that counts.
        let u = seed(&s, "Beta");
        filed(&s, u.topic_id, "email", None, NOW - DAY_MS, "seed");
        step(&s, "u1", &u.key, "mine", "open", None);
        assert_eq!(s.topic_page(u.topic_id, NOW).unwrap().unwrap().lead, None, "still to review");
        sql(&s, "UPDATE topic_step SET confirmed = 1 WHERE key = 'u1'", []);
        let p = s.topic_page(u.topic_id, NOW).unwrap().unwrap();
        assert_eq!(
            p.lead,
            Some(SummaryLead::Step {
                text: "u1".into(),
                due_date: None
            })
        );
    }

    #[test]
    fn list_next_meetings_match_each_topic_page() {
        let s = Store::open_in_memory().unwrap();
        let a = seed(&s, "Maximus");
        let b = seed(&s, "Greensky");
        let c = seed(&s, "Realti");
        filed(&s, a.topic_id, "email", None, NOW - DAY_MS, "seed");
        filed(&s, b.topic_id, "email", None, NOW - DAY_MS, "seed");
        event(&s, "m1", NOW + DAY_MS / 2, "Maximus QBR", &[]);
        event(&s, "g1", NOW + DAY_MS * 3 / 2, "Greensky sync", &[]);
        event(&s, "x1", NOW + DAY_MS, "Lunch", &[]);
        let list = s.topic_page_list(NOW).unwrap();
        for t in [&a, &b, &c] {
            let from_list = list
                .iter()
                .find(|e| e.topic.topic_id == t.topic_id)
                .unwrap()
                .next_meeting_unix_ms;
            let from_page = s
                .topic_page(t.topic_id, NOW)
                .unwrap()
                .unwrap()
                .next_meeting
                .map(|m| m.start_unix_ms);
            assert_eq!(from_list, from_page, "{}", t.name);
        }
        let ts = |t: &TopicRef| {
            list.iter()
                .find(|e| e.topic.topic_id == t.topic_id)
                .unwrap()
                .next_meeting_unix_ms
        };
        assert_eq!(ts(&a), Some(NOW + DAY_MS / 2));
        assert_eq!(ts(&b), Some(NOW + DAY_MS * 3 / 2));
        assert_eq!(ts(&c), None);
    }

    #[test]
    fn future_event_matches_by_series_then_alias() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        // A past occurrence of a weekly series, filed on Maximus (title does not name it).
        let past = event(
            &s,
            "abc_20261105T150000Z#1",
            NOW - 3 * DAY_MS,
            "Weekly sync",
            &[],
        );
        let sid = filed(
            &s,
            t.topic_id,
            "calendar_event",
            Some(past),
            NOW - 3 * DAY_MS,
            "jev",
        );
        sql(
            &s,
            "INSERT INTO topic_series (series_key, source_id) VALUES (?1, ?2)",
            params![
                calendar_series_key("google_calendar", "abc_20261105T150000Z#1"),
                sid
            ],
        );
        let found = s
            .topic_for_calendar_event("abc_20261112T150000Z#2", "Weekly sync")
            .unwrap();
        assert_eq!(found, Some(t.clone()));
        assert_eq!(
            s.topic_for_calendar_event("one-off", "Maximus QBR")
                .unwrap(),
            Some(t.clone())
        );
        assert_eq!(
            s.topic_for_calendar_event("one-off", "Lunch").unwrap(),
            None
        );
        assert_eq!(
            s.topics_named_in("re: maximus pricing").unwrap(),
            vec![t.clone()]
        );
        // The next occurrence is the topic's next meeting, with no attendee in common.
        let next = event(
            &s,
            "abc_20261112T150000Z#2",
            NOW + DAY_MS,
            "Weekly sync",
            &[],
        );
        let _ = next;
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(p.next_meeting.unwrap().start_unix_ms, NOW + DAY_MS);
        let list = s.topic_page_list(NOW).unwrap();
        assert_eq!(list[0].next_meeting_unix_ms, Some(NOW + DAY_MS));
    }

    fn remove_event(s: &Store, item: i64) {
        sql(
            s,
            "UPDATE items SET flags = '{\"removed\":true,\"changed_at\":9}' WHERE id = ?1",
            params![item],
        );
    }

    #[test]
    fn topic_snapshot_next_meeting_skips_removed() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        let first = event(&s, "a1", NOW + DAY_MS, "Maximus QBR", &[]);
        event(&s, "a2", NOW + DAY_MS * 3 / 2, "Maximus follow-up", &[]);
        assert_eq!(
            s.topic_page(t.topic_id, NOW).unwrap().unwrap().next_meeting.unwrap().start_unix_ms,
            NOW + DAY_MS
        );
        remove_event(&s, first);
        let p = s.topic_page(t.topic_id, NOW).unwrap().unwrap();
        assert_eq!(p.next_meeting.unwrap().start_unix_ms, NOW + DAY_MS * 3 / 2);
        assert_eq!(
            s.topic_page_list(NOW).unwrap()[0].next_meeting_unix_ms,
            Some(NOW + DAY_MS * 3 / 2)
        );
        let snap = s.build_topic_page_snapshot(t.topic_id, "Mac", NOW).unwrap().unwrap();
        assert_eq!(snap.next_meeting.unwrap().start_unix_ms, NOW + DAY_MS * 3 / 2);
    }

    #[test]
    fn topic_members_skip_a_removed_calendar_row_indexed_before_the_mark() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        let item = event(&s, "m1", NOW - DAY_MS, "Maximus sync", &[]);
        filed(&s, t.topic_id, "calendar_event", Some(item), NOW - DAY_MS, "auto");
        assert_eq!(super::super::read::members(&s.conn, t.topic_id).unwrap().len(), 1);
        remove_event(&s, item);
        assert!(super::super::read::members(&s.conn, t.topic_id).unwrap().is_empty());
    }

    #[test]
    fn attendees_split_by_domain() {
        let s = Store::open_in_memory().unwrap();
        let t = seed(&s, "Maximus");
        event(
            &s,
            "q1",
            NOW + DAY_MS,
            "Maximus QBR",
            &[
                "Cy <cy@gov.org>",
                "Ann <ann@acme.com>",
                "bob@ACME.com",
                "Room 4",
            ],
        );
        let nm = s
            .topic_page(t.topic_id, NOW)
            .unwrap()
            .unwrap()
            .next_meeting
            .unwrap();
        assert_eq!(
            nm.attendees_by_org,
            vec![("acme.com".to_string(), 2), ("gov.org".to_string(), 1)]
        );
    }

    #[test]
    fn next_meeting_counts_me_by_exact_address() {
        let s = Store::open_in_memory().unwrap();
        s.set_self_names(&["Mike".into(), "Mike@Acme.com".into()])
            .unwrap();
        let t = seed(&s, "Maximus");
        event(
            &s,
            "q1",
            NOW + DAY_MS,
            "Maximus QBR",
            &["Mike <mike@ACME.com>", "Ann <ann@acme.com>", "cy@gov.org"],
        );
        let nm = s
            .topic_page(t.topic_id, NOW)
            .unwrap()
            .unwrap()
            .next_meeting
            .unwrap();
        // A coworker on Mike's domain is not "me".
        assert_eq!(nm.me, 1);
        assert_eq!(
            nm.attendees_by_org,
            vec![("acme.com".to_string(), 1), ("gov.org".to_string(), 1)]
        );
    }

    #[test]
    fn role_edit_wins_and_teaches_the_nearest_topic() {
        let s = Store::open_in_memory().unwrap();
        let a = seed(&s, "Maximus");
        let b = seed(&s, "Beta");
        s.set_topic_role(&a.key, "lead consultant").unwrap();
        let ra = s.topic_page(a.topic_id, NOW).unwrap().unwrap().role;
        assert_eq!(
            ra,
            RoleView {
                text: "lead consultant".into(),
                edited: true
            }
        );
        let rb = s.topic_page(b.topic_id, NOW).unwrap().unwrap().role;
        assert_eq!(
            rb,
            RoleView {
                text: "lead consultant".into(),
                edited: false
            }
        );
        // Clearing the edit goes back to inferred; the row stays.
        s.set_topic_role(&a.key, " ").unwrap();
        let ra = s.topic_page(a.topic_id, NOW).unwrap().unwrap().role;
        assert_eq!(ra.text, "kept informed");
        assert!(!ra.edited);
        let n: i64 = s
            .conn
            .query_row(
                "SELECT COUNT(*) FROM topic_role WHERE deleted = 1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn primary_topic_prefers_seed_over_jev_over_auto() {
        let s = Store::open_in_memory().unwrap();
        let (a, j, sd) = (seed(&s, "Alpha"), seed(&s, "Juno"), seed(&s, "Sigma"));
        let mid = sql(&s, "INSERT INTO meeting (device_id, start_unix_ms, title, attendees, trigger, status) VALUES ('d', 1, 'Sync', '[]', 'manual', 'done')", []);
        let sid = filed(&s, a.topic_id, "meeting", Some(mid), 1, "auto");
        for (t, o) in [(&j, "jev"), (&sd, "seed")] {
            sql(
                &s,
                "INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, ?2, ?3)",
                params![t.topic_id, sid, o],
            );
        }
        assert_eq!(s.topic_for_meeting(mid).unwrap(), Some(sd.clone()));
        sql(
            &s,
            "UPDATE topic_member SET origin = 'removed' WHERE topic_id = ?1",
            [sd.topic_id],
        );
        assert_eq!(s.topic_for_meeting(mid).unwrap(), Some(j.clone()));
        sql(
            &s,
            "UPDATE topic_member SET origin = 'removed' WHERE topic_id = ?1",
            [j.topic_id],
        );
        assert_eq!(s.topic_for_meeting(mid).unwrap(), Some(a));
        assert_eq!(s.topic_for_meeting(mid + 1).unwrap(), None);
    }

    #[test]
    fn an_item_is_in_every_live_topic_holding_it_not_only_its_preferred_one() {
        let s = Store::open_in_memory().unwrap();
        let (t, u, v) = (seed(&s, "Tea"), seed(&s, "Umber"), seed(&s, "Vale"));
        let sid = filed(&s, t.topic_id, "meeting", Some(7), 1, "seed");
        sql(&s, "INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, ?2, 'user')", params![u.topic_id, sid]);
        assert_eq!(s.live_topic_of_item("meeting", 7).unwrap(), Some(u.topic_id), "U is preferred");
        assert!(s.item_in_topic("meeting", 7, t.topic_id).unwrap(), "still in T");
        assert!(s.item_in_topic("meeting", 7, u.topic_id).unwrap());
        assert!(!s.item_in_topic("meeting", 7, v.topic_id).unwrap());
        assert!(!s.item_in_topic("meeting", 8, t.topic_id).unwrap(), "an item not indexed");
        assert!(!s.item_in_topic("episode", 7, t.topic_id).unwrap(), "the kind counts");
        filed(&s, v.topic_id, "meeting", Some(9), 1, "removed");
        assert!(!s.item_in_topic("meeting", 9, v.topic_id).unwrap(), "a removed member is not in the topic");

        // T merged into V: the item is in V, and T's old id resolves to V.
        s.merge_topics(v.topic_id, t.topic_id).unwrap();
        assert!(s.item_in_topic("meeting", 7, v.topic_id).unwrap());
        assert!(s.item_in_topic("meeting", 7, t.topic_id).unwrap());
        assert!(!s.item_in_topic("meeting", 9, t.topic_id).unwrap(), "the removed tombstone stays out");
    }

    #[test]
    fn a_topics_key_is_its_live_seed_key_following_merges() {
        let s = Store::open_in_memory().unwrap();
        let (t, v) = (seed(&s, "Tea"), seed(&s, "Vale"));
        assert_eq!(s.topic_key(t.topic_id).unwrap(), Some(t.key.clone()));
        assert_eq!(s.topic_key(999_999).unwrap(), None);
        s.merge_topics(v.topic_id, t.topic_id).unwrap();
        assert_eq!(s.topic_key(t.topic_id).unwrap(), Some(v.key.clone()));
    }
}
