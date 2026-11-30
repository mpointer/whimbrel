//! Custom routines: a routine the person writes (docs/superpowers/specs/2026-11-29-custom-routines-design.md).
//!
//! The `routine` row holds what every routine has (name, time, switch, model). This module keeps the
//! person's own part in `routine_custom`, keyed by the routine's id and by a `uid` that is the same on
//! every device: the instructions, the cadence, what it reads, the window, whether it notifies and
//! whether it may propose a Gmail draft. A delete is soft (`deleted_at_unix_ms`), so sync can carry it
//! as a tombstone and past results keep their routine.
//!
//! What is enforced here, not in a shell:
//! * at most [`MAX_CUSTOM_ROUTINES`] live custom routines are created on a device (definitions pulled
//!   from another device are kept even past it: a routine the person wrote is never removed by the app);
//! * the name and instructions are bounded ([`MAX_NAME_CHARS`], [`MAX_INSTRUCTIONS_CHARS`]);
//! * captured notes and Gmail are off unless chosen ([`default_sources`]);
//! * auto-approve is never on (the definition does not carry it, and `Store::set_routine_auto_approve`
//!   refuses it).

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};

use crate::{
    json_to_sql_error, model_pref_is_valid, now_unix_ms, sync_outbox, AppliedRoutineRun, Meeting, MeetingStatus,
    NewOutboxOperation, OutboxOperationKind, RoutineTemplate, Store, OUTBOX_CONNECTOR, OUTBOX_ROW_TYPE_ROUTINE_DEF,
};

/// Most live custom routines one device creates (owner decision 3, 2026-11-29).
pub const MAX_CUSTOM_ROUTINES: usize = 10;
/// Longest name, in characters.
pub const MAX_NAME_CHARS: usize = 60;
/// Longest instructions, in characters.
pub const MAX_INSTRUCTIONS_CHARS: usize = 2_000;
/// A definition pulled from another device dated further ahead than this is dated now plus this, so a
/// wrong clock cannot make it win every later edit.
const SYNCED_DEF_MAX_FUTURE_MS: i64 = 5 * 60 * 1000;
/// Most runs held while their routine's definition has not arrived; older ones are dropped.
const MAX_HELD_RUNS: i64 = 500;
/// kv key: `enqueue_routine_def_sync_backfill` has run on this database.
const DEF_SYNC_BACKFILLED_KEY: &str = "routine_def_sync_backfilled";

/// When a custom routine runs. The time of day is the routine's `schedule_hhmm`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CustomCadence {
    /// Every day at the time.
    Daily,
    /// On these weekdays at the time: ISO numbers, 1 is Monday and 7 is Sunday.
    Weekdays { days: Vec<u8> },
    /// Once a week on this weekday (ISO number) at the time.
    Weekly { day: u8 },
    /// Once after each meeting whose summary is stored; reads that meeting only.
    AfterMeeting,
}

/// A source a custom routine may read. Each is something the app already stores.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize, schemars::JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum CustomSource {
    /// Meetings and their summaries.
    Meetings,
    /// What was said in meetings.
    Transcripts,
    /// Calendar events.
    Calendar,
    /// Earlier routine results.
    RoutineResults,
    /// Screen activity: episode summaries and captures.
    CapturedNotes,
    /// Gmail threads (Limited Use data).
    Gmail,
}

impl CustomSource {
    pub const ALL: [CustomSource; 6] = [
        CustomSource::Meetings,
        CustomSource::Transcripts,
        CustomSource::Calendar,
        CustomSource::RoutineResults,
        CustomSource::CapturedNotes,
        CustomSource::Gmail,
    ];
}

/// What a new routine reads when the caller names nothing: captured notes and Gmail stay off unless
/// chosen (owner decision 5).
pub fn default_sources() -> Vec<CustomSource> {
    vec![CustomSource::Meetings, CustomSource::Transcripts, CustomSource::Calendar, CustomSource::RoutineResults]
}

/// How far back a run reads. An after-meeting routine reads its meeting only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CustomWindow {
    /// Since this routine's last run (at most a week back).
    #[default]
    SinceLastRun,
    LastDay,
    LastWeek,
}

/// The person's own part of a custom routine, as `Routine::custom` carries it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CustomRoutine {
    pub uid: String,
    pub instructions: String,
    pub cadence: CustomCadence,
    pub sources: Vec<CustomSource>,
    pub window: CustomWindow,
    pub notify: bool,
    /// May propose an email draft. It waits in Pending Approvals, the person opens it in Gmail and
    /// sends it themselves; Whimbrel never sends it and saves nothing to Gmail.
    pub propose_gmail_draft: bool,
    pub updated_at_unix_ms: i64,
}

impl CustomRoutine {
    pub fn reads(&self, source: CustomSource) -> bool {
        self.sources.contains(&source)
    }
}

fn yes() -> bool {
    true
}

fn default_schedule() -> String {
    "09:00".to_string()
}

/// What a shell sends to create or edit a custom routine.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, schemars::JsonSchema)]
pub struct CustomRoutineInput {
    pub name: String,
    pub instructions: String,
    pub cadence: CustomCadence,
    /// `HH:MM`. Ignored for [`CustomCadence::AfterMeeting`].
    #[serde(default = "default_schedule")]
    pub schedule_hhmm: String,
    /// `None` reads [`default_sources`].
    #[serde(default)]
    pub sources: Option<Vec<CustomSource>>,
    #[serde(default)]
    pub window: CustomWindow,
    #[serde(default = "yes")]
    pub notify: bool,
    #[serde(default)]
    pub propose_gmail_draft: bool,
    #[serde(default = "yes")]
    pub enabled: bool,
}

/// Why a custom routine was not saved. `code()` is the stable string a shell localizes from.
#[derive(Debug)]
pub enum CustomRoutineError {
    /// [`MAX_CUSTOM_ROUTINES`] live custom routines already exist.
    Limit,
    NameEmpty,
    NameTooLong,
    InstructionsEmpty,
    InstructionsTooLong,
    /// `schedule_hhmm` is not `HH:MM`.
    BadTime,
    /// No weekday, or a weekday outside 1 to 7.
    BadDays,
    /// Nothing to read.
    NoSources,
    /// No live custom routine has this id.
    NotFound,
    Db(rusqlite::Error),
}

impl CustomRoutineError {
    pub fn code(&self) -> &'static str {
        match self {
            CustomRoutineError::Limit => "limit_reached",
            CustomRoutineError::NameEmpty => "name_empty",
            CustomRoutineError::NameTooLong => "name_too_long",
            CustomRoutineError::InstructionsEmpty => "instructions_empty",
            CustomRoutineError::InstructionsTooLong => "instructions_too_long",
            CustomRoutineError::BadTime => "bad_time",
            CustomRoutineError::BadDays => "bad_days",
            CustomRoutineError::NoSources => "no_sources",
            CustomRoutineError::NotFound => "not_found",
            CustomRoutineError::Db(_) => "db",
        }
    }
}

impl std::fmt::Display for CustomRoutineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CustomRoutineError::Db(e) => write!(f, "db: {e}"),
            other => f.write_str(other.code()),
        }
    }
}

impl std::error::Error for CustomRoutineError {}

impl From<rusqlite::Error> for CustomRoutineError {
    fn from(e: rusqlite::Error) -> Self {
        CustomRoutineError::Db(e)
    }
}

/// A custom routine's definition on the wire (`routine_def`). It carries no auto-approve: that is never on.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct AppliedRoutineDef {
    pub uid: String,
    pub name: String,
    pub instructions: String,
    pub cadence: CustomCadence,
    pub schedule_hhmm: String,
    pub sources: Vec<CustomSource>,
    pub window: CustomWindow,
    pub notify: bool,
    pub propose_gmail_draft: bool,
    pub enabled: bool,
    pub model_pref: String,
    pub created_at_unix_ms: i64,
    pub updated_at_unix_ms: i64,
    /// A tombstone: the routine was deleted. A delete is final.
    #[serde(default)]
    pub deleted: bool,
}

pub(crate) fn ensure_custom_routine_tables(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS routine_custom (
            routine_id INTEGER PRIMARY KEY REFERENCES routine(id),
            uid TEXT NOT NULL UNIQUE,
            instructions TEXT NOT NULL,
            cadence_json TEXT NOT NULL,
            sources_json TEXT NOT NULL,
            window TEXT NOT NULL,
            notify INTEGER NOT NULL DEFAULT 1,
            propose_gmail_draft INTEGER NOT NULL DEFAULT 0,
            updated_at_unix_ms INTEGER NOT NULL,
            deleted_at_unix_ms INTEGER
        );
        -- Once per routine and meeting: an after-meeting routine never runs twice for one call,
        -- whether its summary is regenerated or a copy of the call arrives from another device.
        CREATE TABLE IF NOT EXISTS routine_custom_meeting_run (
            uid TEXT NOT NULL,
            meeting_id INTEGER NOT NULL,
            ran_at_unix_ms INTEGER NOT NULL,
            PRIMARY KEY (uid, meeting_id)
        );
        -- Runs pulled before their routine's definition, filed once it arrives.
        CREATE TABLE IF NOT EXISTS routine_run_held_for_def (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            uid TEXT NOT NULL,
            origin_device_id TEXT NOT NULL,
            source_run_id INTEGER NOT NULL,
            payload_json TEXT NOT NULL,
            UNIQUE (origin_device_id, source_run_id)
        );",
    )
}

fn window_str(w: CustomWindow) -> &'static str {
    match w {
        CustomWindow::SinceLastRun => "since_last_run",
        CustomWindow::LastDay => "last_day",
        CustomWindow::LastWeek => "last_week",
    }
}

fn window_from(s: &str) -> CustomWindow {
    match s {
        "last_day" => CustomWindow::LastDay,
        "last_week" => CustomWindow::LastWeek,
        _ => CustomWindow::SinceLastRun,
    }
}

fn valid_hhmm(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 5
        && b[2] == b':'
        && s[..2].parse::<u32>().is_ok_and(|h| h < 24)
        && s[3..].parse::<u32>().is_ok_and(|m| m < 60)
        && b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit)
}

/// The cadence with its days sorted and deduplicated, or why it is not valid.
fn normalized_cadence(c: &CustomCadence) -> Result<CustomCadence, CustomRoutineError> {
    match c {
        CustomCadence::Weekdays { days } => {
            let mut days: Vec<u8> = days.clone();
            days.sort_unstable();
            days.dedup();
            if days.is_empty() || days.iter().any(|d| !(1..=7).contains(d)) {
                return Err(CustomRoutineError::BadDays);
            }
            Ok(CustomCadence::Weekdays { days })
        }
        CustomCadence::Weekly { day } if !(1..=7).contains(day) => Err(CustomRoutineError::BadDays),
        other => Ok(other.clone()),
    }
}

fn normalized_sources(sources: &[CustomSource]) -> Vec<CustomSource> {
    let mut s = sources.to_vec();
    s.sort_unstable();
    s.dedup();
    s
}

/// The validated, normalized parts of an input.
struct Checked {
    name: String,
    instructions: String,
    cadence: CustomCadence,
    schedule_hhmm: String,
    sources: Vec<CustomSource>,
}

fn check(input: &CustomRoutineInput) -> Result<Checked, CustomRoutineError> {
    let name = input.name.trim().to_string();
    if name.is_empty() {
        return Err(CustomRoutineError::NameEmpty);
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(CustomRoutineError::NameTooLong);
    }
    let instructions = input.instructions.trim().to_string();
    if instructions.is_empty() {
        return Err(CustomRoutineError::InstructionsEmpty);
    }
    if instructions.chars().count() > MAX_INSTRUCTIONS_CHARS {
        return Err(CustomRoutineError::InstructionsTooLong);
    }
    let cadence = normalized_cadence(&input.cadence)?;
    let schedule_hhmm = if cadence == CustomCadence::AfterMeeting {
        "00:00".to_string()
    } else if valid_hhmm(input.schedule_hhmm.trim()) {
        input.schedule_hhmm.trim().to_string()
    } else {
        return Err(CustomRoutineError::BadTime);
    };
    let sources = normalized_sources(input.sources.as_deref().unwrap_or(&default_sources()));
    if sources.is_empty() {
        return Err(CustomRoutineError::NoSources);
    }
    Ok(Checked { name, instructions, cadence, schedule_hhmm, sources })
}

fn new_uid() -> String {
    let bytes: [u8; 16] = rand::random();
    hex::encode(bytes)
}

fn kv_get(conn: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    conn.query_row("SELECT value FROM kv_meta WHERE key = ?1", [key], |r| r.get(0)).optional()
}

fn kv_put(conn: &Connection, key: &str, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )?;
    Ok(())
}

/// Reads one `routine_custom` row's part (columns: uid, instructions, cadence_json, sources_json,
/// window, notify, propose_gmail_draft, updated_at_unix_ms). `None` when a JSON column is unreadable.
fn part_from_row(r: &rusqlite::Row, at: usize) -> rusqlite::Result<Option<CustomRoutine>> {
    let cadence_json: String = r.get(at + 2)?;
    let sources_json: String = r.get(at + 3)?;
    let window: String = r.get(at + 4)?;
    let (Ok(cadence), Ok(sources)) = (
        serde_json::from_str::<CustomCadence>(&cadence_json),
        serde_json::from_str::<Vec<CustomSource>>(&sources_json),
    ) else {
        return Ok(None);
    };
    Ok(Some(CustomRoutine {
        uid: r.get(at)?,
        instructions: r.get(at + 1)?,
        cadence,
        sources,
        window: window_from(&window),
        notify: r.get::<_, i64>(at + 5)? != 0,
        propose_gmail_draft: r.get::<_, i64>(at + 6)? != 0,
        updated_at_unix_ms: r.get(at + 7)?,
    }))
}

const PART_COLUMNS: &str =
    "rc.uid, rc.instructions, rc.cadence_json, rc.sources_json, rc.window, rc.notify, rc.propose_gmail_draft, rc.updated_at_unix_ms";

impl Store {
    /// Every live (not deleted) custom routine's part, by routine id.
    pub(crate) fn live_custom_routine_parts(&self) -> rusqlite::Result<HashMap<i64, CustomRoutine>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT rc.routine_id, {PART_COLUMNS} FROM routine_custom rc WHERE rc.deleted_at_unix_ms IS NULL"
        ))?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, part_from_row(r, 1)?)))?;
        let mut out = HashMap::new();
        for row in rows {
            let (id, part) = row?;
            if let Some(part) = part {
                out.insert(id, part);
            }
        }
        Ok(out)
    }

    /// Whether routine `id` is a custom routine (deleted or not).
    pub fn routine_is_custom(&self, id: i64) -> rusqlite::Result<bool> {
        Ok(self
            .conn
            .query_row("SELECT template FROM routine WHERE id = ?1", [id], |r| r.get::<_, String>(0))
            .optional()?
            .as_deref()
            == Some(RoutineTemplate::Custom.as_str()))
    }

    /// The live custom routine with `id`, with its part.
    pub fn custom_routine(&self, id: i64) -> rusqlite::Result<Option<crate::Routine>> {
        Ok(self.list_routines()?.into_iter().find(|r| r.id == id && r.custom.is_some()))
    }

    /// How many live custom routines this device has.
    pub fn live_custom_routine_count(&self) -> rusqlite::Result<usize> {
        self.conn.query_row(
            "SELECT COUNT(*) FROM routine_custom rc JOIN routine r ON r.id = rc.routine_id \
             WHERE rc.deleted_at_unix_ms IS NULL",
            [],
            |r| r.get::<_, i64>(0).map(|n| n.max(0) as usize),
        )
    }

    /// The local routine id for a custom routine's `uid`, deleted or not.
    pub fn custom_routine_id_by_uid(&self, uid: &str) -> rusqlite::Result<Option<i64>> {
        self.conn
            .query_row("SELECT routine_id FROM routine_custom WHERE uid = ?1", [uid], |r| r.get(0))
            .optional()
    }

    /// Creates a custom routine and queues its definition for sync. Refused past
    /// [`MAX_CUSTOM_ROUTINES`] live custom routines. Returns the routine's id.
    pub fn insert_custom_routine(&self, input: &CustomRoutineInput) -> Result<i64, CustomRoutineError> {
        let c = check(input)?;
        let tx = self.conn.unchecked_transaction()?;
        let live: i64 = tx.query_row(
            "SELECT COUNT(*) FROM routine_custom WHERE deleted_at_unix_ms IS NULL",
            [],
            |r| r.get(0),
        )?;
        if live as usize >= MAX_CUSTOM_ROUTINES {
            return Err(CustomRoutineError::Limit);
        }
        let now = now_unix_ms();
        tx.execute(
            "INSERT INTO routine (name, template, schedule_hhmm, enabled, auto_approve_write_actions, created_at_unix_ms) \
             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            params![c.name, RoutineTemplate::Custom.as_str(), c.schedule_hhmm, input.enabled as i64, now],
        )?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO routine_custom (routine_id, uid, instructions, cadence_json, sources_json, window, notify, propose_gmail_draft, updated_at_unix_ms) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                new_uid(),
                c.instructions,
                serde_json::to_string(&c.cadence).map_err(json_to_sql_error)?,
                serde_json::to_string(&c.sources).map_err(json_to_sql_error)?,
                window_str(input.window),
                input.notify as i64,
                input.propose_gmail_draft as i64,
                now,
            ],
        )?;
        self.enqueue_routine_def_tx(&tx, id)?;
        tx.commit()?;
        Ok(id)
    }

    /// Edits a live custom routine; changes apply from its next run. Its model is set with
    /// `set_routine_model_pref`, as for every routine.
    pub fn update_custom_routine(&self, id: i64, input: &CustomRoutineInput) -> Result<(), CustomRoutineError> {
        let c = check(input)?;
        let tx = self.conn.unchecked_transaction()?;
        let live: bool = tx
            .query_row(
                "SELECT 1 FROM routine_custom WHERE routine_id = ?1 AND deleted_at_unix_ms IS NULL",
                [id],
                |_| Ok(true),
            )
            .optional()?
            .unwrap_or(false);
        if !live {
            return Err(CustomRoutineError::NotFound);
        }
        let now = now_unix_ms();
        tx.execute(
            "UPDATE routine SET name = ?1, schedule_hhmm = ?2, enabled = ?3 WHERE id = ?4",
            params![c.name, c.schedule_hhmm, input.enabled as i64, id],
        )?;
        tx.execute(
            "UPDATE routine_custom SET instructions = ?1, cadence_json = ?2, sources_json = ?3, window = ?4, \
             notify = ?5, propose_gmail_draft = ?6, updated_at_unix_ms = MAX(updated_at_unix_ms + 1, ?7) WHERE routine_id = ?8",
            params![
                c.instructions,
                serde_json::to_string(&c.cadence).map_err(json_to_sql_error)?,
                serde_json::to_string(&c.sources).map_err(json_to_sql_error)?,
                window_str(input.window),
                input.notify as i64,
                input.propose_gmail_draft as i64,
                now,
                id,
            ],
        )?;
        self.enqueue_routine_def_tx(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a custom routine: it stops and leaves the list, its past results stay, and every device
    /// deletes it. A built-in routine cannot be deleted (`NotFound`).
    pub fn delete_custom_routine(&self, id: i64) -> Result<(), CustomRoutineError> {
        let tx = self.conn.unchecked_transaction()?;
        let now = now_unix_ms();
        let changed = tx.execute(
            "UPDATE routine_custom SET deleted_at_unix_ms = ?1, updated_at_unix_ms = MAX(updated_at_unix_ms + 1, ?1) \
             WHERE routine_id = ?2 AND deleted_at_unix_ms IS NULL",
            params![now, id],
        )?;
        if changed == 0 {
            return Err(CustomRoutineError::NotFound);
        }
        tx.execute("UPDATE routine SET enabled = 0 WHERE id = ?1", [id])?;
        self.enqueue_routine_def_tx(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// After a shared setter (switch, time, model) changed routine `id`: when it is a live custom
    /// routine, its definition is dated now and queued for sync. A built-in is left alone.
    pub(crate) fn touch_custom_routine_tx(&self, tx: &rusqlite::Transaction<'_>, id: i64) -> rusqlite::Result<()> {
        let changed = tx.execute(
            "UPDATE routine_custom SET updated_at_unix_ms = MAX(updated_at_unix_ms + 1, ?1) \
             WHERE routine_id = ?2 AND deleted_at_unix_ms IS NULL",
            params![now_unix_ms(), id],
        )?;
        if changed > 0 {
            self.enqueue_routine_def_tx(tx, id)?;
        }
        Ok(())
    }

    /// The wire definition of custom routine `id` (a tombstone when deleted).
    fn routine_def_tx(tx: &rusqlite::Transaction<'_>, id: i64) -> rusqlite::Result<Option<AppliedRoutineDef>> {
        tx.query_row(
            &format!(
                "SELECT r.name, r.schedule_hhmm, r.enabled, r.model_pref, r.created_at_unix_ms, rc.deleted_at_unix_ms, {PART_COLUMNS} \
                 FROM routine r JOIN routine_custom rc ON rc.routine_id = r.id WHERE r.id = ?1"
            ),
            [id],
            |r| {
                let Some(part) = part_from_row(r, 6)? else {
                    return Ok(None);
                };
                Ok(Some(AppliedRoutineDef {
                    uid: part.uid,
                    name: r.get(0)?,
                    instructions: part.instructions,
                    cadence: part.cadence,
                    schedule_hhmm: r.get(1)?,
                    sources: part.sources,
                    window: part.window,
                    notify: part.notify,
                    propose_gmail_draft: part.propose_gmail_draft,
                    enabled: r.get::<_, i64>(2)? != 0,
                    model_pref: r.get(3)?,
                    created_at_unix_ms: r.get(4)?,
                    updated_at_unix_ms: part.updated_at_unix_ms,
                    deleted: r.get::<_, Option<i64>>(5)?.is_some(),
                }))
            },
        )
        .optional()
        .map(Option::flatten)
    }

    /// Queues custom routine `id`'s definition for sync, in the caller's transaction. A store with no
    /// device id queues nothing (the backfill sends it later).
    fn enqueue_routine_def_tx(&self, tx: &rusqlite::Transaction<'_>, id: i64) -> rusqlite::Result<()> {
        let Some(own) = self.own_device_id.borrow().clone() else {
            return Ok(());
        };
        let Some(def) = Self::routine_def_tx(tx, id)? else {
            return Ok(());
        };
        let local_seq = Self::next_local_seq_tx(tx)?;
        sync_outbox::enqueue_outbox_tx(
            tx,
            NewOutboxOperation {
                device_id: own,
                local_seq,
                row_type: OUTBOX_ROW_TYPE_ROUTINE_DEF.to_string(),
                aggregate_type: "routine_def".to_string(),
                aggregate_id: def.uid.clone(),
                operation_kind: OutboxOperationKind::Upsert,
                payload_json: serde_json::to_string(&def).map_err(json_to_sql_error)?,
                connector: OUTBOX_CONNECTOR.to_string(),
            },
            now_unix_ms(),
        )?;
        Ok(())
    }

    /// Queues every custom routine's definition (tombstones too) for sync, once per database: ones
    /// written before this device had a device id. Sync calls it once every peer announces
    /// `routines_capability`. Without a device id nothing is queued and nothing is recorded.
    pub fn enqueue_routine_def_sync_backfill(&self) -> rusqlite::Result<()> {
        if self.own_device_id().is_none() || self.routine_def_sync_backfilled()? {
            return Ok(());
        }
        let tx = self.conn.unchecked_transaction()?;
        let ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT routine_id FROM routine_custom ORDER BY routine_id")?;
            let rows = stmt.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            rows
        };
        for id in ids {
            self.enqueue_routine_def_tx(&tx, id)?;
        }
        kv_put(&tx, DEF_SYNC_BACKFILLED_KEY, "1")?;
        tx.commit()
    }

    /// Whether `enqueue_routine_def_sync_backfill` has run on this database.
    pub fn routine_def_sync_backfilled(&self) -> rusqlite::Result<bool> {
        Ok(kv_get(&self.conn, DEF_SYNC_BACKFILLED_KEY)?.is_some())
    }

    /// Applies a definition pulled from another device: the later edit wins, a delete is final, and the
    /// limit does not apply (a routine the person wrote is never removed by the app). Peer-controlled
    /// text is bounded on the way in; a definition with an unreadable cadence is dropped. Runs that
    /// arrived before it are filed. Returns the local routine id, or `None` when dropped.
    pub fn apply_synced_routine_def(&self, def: &AppliedRoutineDef) -> rusqlite::Result<Option<i64>> {
        let uid = def.uid.trim();
        if uid.is_empty() || uid.len() > 64 {
            return Ok(None);
        }
        let Ok(cadence) = normalized_cadence(&def.cadence) else {
            return Ok(None);
        };
        let name: String = def.name.trim().chars().take(MAX_NAME_CHARS).collect();
        let name = if name.is_empty() { "Routine".to_string() } else { name };
        let instructions: String = def.instructions.trim().chars().take(MAX_INSTRUCTIONS_CHARS).collect();
        let schedule = if cadence == CustomCadence::AfterMeeting || !valid_hhmm(&def.schedule_hhmm) {
            "00:00".to_string()
        } else {
            def.schedule_hhmm.clone()
        };
        let sources = normalized_sources(&def.sources);
        let model_pref = if model_pref_is_valid(def.model_pref.trim()) { def.model_pref.trim().to_string() } else { "default".to_string() };
        let now = now_unix_ms();
        let updated_at = def.updated_at_unix_ms.min(now + SYNCED_DEF_MAX_FUTURE_MS);
        let deleted_at = def.deleted.then_some(updated_at);
        let cadence_json = serde_json::to_string(&cadence).map_err(json_to_sql_error)?;
        let sources_json = serde_json::to_string(&sources).map_err(json_to_sql_error)?;

        let tx = self.conn.unchecked_transaction()?;
        let local: Option<(i64, i64, bool)> = tx
            .query_row(
                "SELECT routine_id, updated_at_unix_ms, deleted_at_unix_ms IS NOT NULL FROM routine_custom WHERE uid = ?1",
                [uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        let id = match local {
            None => {
                tx.execute(
                    "INSERT INTO routine (name, template, schedule_hhmm, enabled, auto_approve_write_actions, model_pref, created_at_unix_ms) \
                     VALUES (?1, ?2, ?3, ?4, 0, ?5, ?6)",
                    params![
                        name,
                        RoutineTemplate::Custom.as_str(),
                        schedule,
                        (def.enabled && !def.deleted) as i64,
                        model_pref,
                        def.created_at_unix_ms.min(now)
                    ],
                )?;
                let id = tx.last_insert_rowid();
                tx.execute(
                    "INSERT INTO routine_custom (routine_id, uid, instructions, cadence_json, sources_json, window, notify, propose_gmail_draft, updated_at_unix_ms, deleted_at_unix_ms) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        id,
                        uid,
                        instructions,
                        cadence_json,
                        sources_json,
                        window_str(def.window),
                        def.notify as i64,
                        def.propose_gmail_draft as i64,
                        updated_at,
                        deleted_at
                    ],
                )?;
                id
            }
            Some((id, _, true)) => id, // a delete is final
            Some((id, local_updated, false)) => {
                if def.deleted {
                    tx.execute(
                        "UPDATE routine_custom SET deleted_at_unix_ms = ?1, updated_at_unix_ms = MAX(updated_at_unix_ms, ?1) WHERE routine_id = ?2",
                        params![updated_at, id],
                    )?;
                    tx.execute("UPDATE routine SET enabled = 0 WHERE id = ?1", [id])?;
                } else if updated_at > local_updated {
                    tx.execute(
                        "UPDATE routine SET name = ?1, schedule_hhmm = ?2, enabled = ?3, model_pref = ?4, auto_approve_write_actions = 0 WHERE id = ?5",
                        params![name, schedule, def.enabled as i64, model_pref, id],
                    )?;
                    tx.execute(
                        "UPDATE routine_custom SET instructions = ?1, cadence_json = ?2, sources_json = ?3, window = ?4, notify = ?5, \
                         propose_gmail_draft = ?6, updated_at_unix_ms = ?7 WHERE routine_id = ?8",
                        params![
                            instructions,
                            cadence_json,
                            sources_json,
                            window_str(def.window),
                            def.notify as i64,
                            def.propose_gmail_draft as i64,
                            updated_at,
                            id
                        ],
                    )?;
                }
                id
            }
        };
        tx.commit()?;
        self.file_runs_held_for(uid, id)?;
        Ok(Some(id))
    }

    /// Keeps a pulled custom run whose routine has not arrived yet (its definition waits for every
    /// device to update). The oldest are dropped past [`MAX_HELD_RUNS`].
    pub(crate) fn hold_custom_run_for_def(&self, origin_device_id: &str, run: &AppliedRoutineRun) -> rusqlite::Result<()> {
        let Some(uid) = run.routine_uid.as_deref() else {
            return Ok(());
        };
        self.conn.execute(
            "INSERT INTO routine_run_held_for_def (uid, origin_device_id, source_run_id, payload_json) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT(origin_device_id, source_run_id) DO UPDATE SET payload_json = excluded.payload_json",
            params![uid, origin_device_id, run.source_run_id, serde_json::to_string(run).map_err(json_to_sql_error)?],
        )?;
        self.conn.execute(
            "DELETE FROM routine_run_held_for_def WHERE id NOT IN (SELECT id FROM routine_run_held_for_def ORDER BY id DESC LIMIT ?1)",
            [MAX_HELD_RUNS],
        )?;
        Ok(())
    }

    fn file_runs_held_for(&self, uid: &str, routine_id: i64) -> rusqlite::Result<()> {
        let held: Vec<(i64, String, String)> = {
            let mut stmt =
                self.conn.prepare("SELECT id, origin_device_id, payload_json FROM routine_run_held_for_def WHERE uid = ?1 ORDER BY id")?;
            let rows = stmt.query_map([uid], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
            rows
        };
        for (held_id, origin, payload) in held {
            if let Ok(run) = serde_json::from_str::<AppliedRoutineRun>(&payload) {
                self.file_synced_routine_run(&origin, &run, routine_id)?;
            }
            self.conn.execute("DELETE FROM routine_run_held_for_def WHERE id = ?1", [held_id])?;
        }
        Ok(())
    }

    /// The meetings an after-meeting routine `uid` should run for now: completed, with a summary
    /// stored, ended at or after `not_before_unix_ms`, at most `limit`, oldest first. One call recorded
    /// on several devices counts once (its best copy stands for it), and a call is left out when any
    /// copy of it already has a run of this routine.
    pub fn custom_after_meeting_due(
        &self,
        uid: &str,
        not_before_unix_ms: i64,
        now_unix_ms: i64,
        limit: usize,
    ) -> rusqlite::Result<Vec<Meeting>> {
        // A meeting that ended in the window started at most a day before it.
        let found = self.meetings_starting_between(not_before_unix_ms - 24 * 60 * 60 * 1000, now_unix_ms)?;
        let ran: std::collections::HashSet<i64> = {
            let mut stmt = self.conn.prepare("SELECT meeting_id FROM routine_custom_meeting_run WHERE uid = ?1")?;
            let rows = stmt.query_map([uid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
            rows
        };
        let mut out: Vec<Meeting> = crate::copies::group_copies(found)
            .into_iter()
            .filter(|g| !ran.contains(&g.meeting.id) && !g.also_recorded.iter().any(|c| ran.contains(&c.id)))
            .map(|g| g.meeting)
            .filter(|m| {
                m.status == MeetingStatus::Completed
                    && m.end_unix_ms.is_some_and(|end| end >= not_before_unix_ms && end <= now_unix_ms)
                    && m.summary_tldr.as_deref().is_some_and(|t| !t.trim().is_empty())
            })
            .collect();
        out.sort_by_key(|m| m.end_unix_ms);
        out.truncate(limit);
        Ok(out)
    }

    /// Records that after-meeting routine `uid` ran for `meeting_ids` (one call's copies). Returns
    /// whether any was new.
    pub fn mark_custom_meeting_run(&self, uid: &str, meeting_ids: &[i64], ran_at_unix_ms: i64) -> rusqlite::Result<bool> {
        let mut any = false;
        for id in meeting_ids {
            any |= self.conn.execute(
                "INSERT OR IGNORE INTO routine_custom_meeting_run (uid, meeting_id, ran_at_unix_ms) VALUES (?1, ?2, ?3)",
                params![uid, id, ran_at_unix_ms],
            )? > 0;
        }
        Ok(any)
    }

    /// The template of the routine that owns run `run_id`, when this build knows it.
    pub fn routine_template_for_run(&self, run_id: i64) -> rusqlite::Result<Option<RoutineTemplate>> {
        Ok(self
            .conn
            .query_row(
                "SELECT r.template FROM routine_run rr JOIN routine r ON r.id = rr.routine_id WHERE rr.id = ?1",
                [run_id],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|t| RoutineTemplate::from_str(&t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{NewMeeting, NewRoutineRun, RunStatus};

    fn input(name: &str) -> CustomRoutineInput {
        CustomRoutineInput {
            name: name.to_string(),
            instructions: "List what I promised people this week.".to_string(),
            cadence: CustomCadence::Weekly { day: 5 },
            schedule_hhmm: "16:00".to_string(),
            sources: None,
            window: CustomWindow::LastWeek,
            notify: true,
            propose_gmail_draft: false,
            enabled: true,
        }
    }

    fn outbox(store: &Store, row_type: &str) -> Vec<AppliedRoutineDef> {
        let mut stmt = store.conn.prepare("SELECT payload_json FROM sync_outbox WHERE row_type = ?1 ORDER BY local_seq").unwrap();
        let rows = stmt.query_map([row_type], |r| r.get::<_, String>(0)).unwrap();
        rows.map(|p| serde_json::from_str(&p.unwrap()).unwrap()).collect()
    }

    fn def(store: &Store, id: i64) -> AppliedRoutineDef {
        let tx = store.conn.unchecked_transaction().unwrap();
        Store::routine_def_tx(&tx, id).unwrap().unwrap()
    }

    #[test]
    fn a_custom_routine_round_trips_with_captured_notes_and_gmail_off_by_default() {
        let store = Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let id = store.insert_custom_routine(&input("Weekly promises")).unwrap();
        let r = store.custom_routine(id).unwrap().unwrap();
        assert_eq!(r.template, RoutineTemplate::Custom);
        assert_eq!(r.name, "Weekly promises");
        assert_eq!(r.schedule_hhmm, "16:00");
        assert!(r.enabled && !r.auto_approve_write_actions);
        let c = r.custom.unwrap();
        assert_eq!(c.cadence, CustomCadence::Weekly { day: 5 });
        assert_eq!(c.window, CustomWindow::LastWeek);
        assert!(!c.reads(CustomSource::CapturedNotes) && !c.reads(CustomSource::Gmail));
        assert!(c.reads(CustomSource::Meetings) && c.reads(CustomSource::Transcripts));
        assert_eq!(c.uid.len(), 32);
        // Built-ins carry no custom part, and their JSON has no `custom` key.
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == RoutineTemplate::DailyBrief).unwrap();
        assert!(brief.custom.is_none());
        assert!(!serde_json::to_string(&brief).unwrap().contains("custom"));
    }

    #[test]
    fn a_custom_routine_is_never_auto_approved() {
        let store = Store::open_in_memory().unwrap();
        let id = store.insert_custom_routine(&input("Drafts")).unwrap();
        assert!(store.set_routine_auto_approve(id, true).is_err(), "refused");
        store.set_routine_auto_approve(id, false).unwrap();
        // Even a column set behind the store's back reads as off.
        store.conn.execute("UPDATE routine SET auto_approve_write_actions = 1 WHERE id = ?1", [id]).unwrap();
        assert!(!store.custom_routine(id).unwrap().unwrap().auto_approve_write_actions);
        assert!(!serde_json::to_string(&def(&store, id)).unwrap().contains("auto_approve"));
    }

    #[test]
    fn insert_routine_refuses_the_custom_template() {
        let store = Store::open_in_memory().unwrap();
        let r = store.insert_routine(&crate::NewRoutine {
            name: "x".into(),
            template: RoutineTemplate::Custom,
            schedule_hhmm: "09:00".into(),
            enabled: true,
        });
        assert!(r.is_err());
    }

    #[test]
    fn the_limit_is_ten_live_custom_routines_and_a_delete_frees_a_place() {
        let store = Store::open_in_memory().unwrap();
        let ids: Vec<i64> = (0..MAX_CUSTOM_ROUTINES).map(|i| store.insert_custom_routine(&input(&format!("R{i}"))).unwrap()).collect();
        assert!(matches!(store.insert_custom_routine(&input("eleventh")), Err(CustomRoutineError::Limit)));
        store.delete_custom_routine(ids[0]).unwrap();
        store.insert_custom_routine(&input("eleventh")).unwrap();
        assert_eq!(store.live_custom_routine_count().unwrap(), MAX_CUSTOM_ROUTINES);
    }

    #[test]
    fn names_instructions_times_and_days_are_checked() {
        let store = Store::open_in_memory().unwrap();
        let mut long_name = input(&"n".repeat(MAX_NAME_CHARS + 1));
        assert!(matches!(store.insert_custom_routine(&long_name), Err(CustomRoutineError::NameTooLong)));
        long_name.name = "é".repeat(MAX_NAME_CHARS);
        store.insert_custom_routine(&long_name).expect("60 characters, not bytes");
        let mut i = input("x");
        i.instructions = "a".repeat(MAX_INSTRUCTIONS_CHARS + 1);
        assert!(matches!(store.insert_custom_routine(&i), Err(CustomRoutineError::InstructionsTooLong)));
        i.instructions = "   ".into();
        assert!(matches!(store.insert_custom_routine(&i), Err(CustomRoutineError::InstructionsEmpty)));
        let mut t = input("x");
        t.schedule_hhmm = "25:00".into();
        assert!(matches!(store.insert_custom_routine(&t), Err(CustomRoutineError::BadTime)));
        let mut d = input("x");
        d.cadence = CustomCadence::Weekdays { days: vec![] };
        assert!(matches!(store.insert_custom_routine(&d), Err(CustomRoutineError::BadDays)));
        d.cadence = CustomCadence::Weekdays { days: vec![8] };
        assert!(matches!(store.insert_custom_routine(&d), Err(CustomRoutineError::BadDays)));
        d.cadence = CustomCadence::Weekdays { days: vec![5, 1, 1] };
        let id = store.insert_custom_routine(&d).unwrap();
        assert_eq!(store.custom_routine(id).unwrap().unwrap().custom.unwrap().cadence, CustomCadence::Weekdays { days: vec![1, 5] });
        let mut s = input("x");
        s.sources = Some(vec![]);
        assert!(matches!(store.insert_custom_routine(&s), Err(CustomRoutineError::NoSources)));
        let mut m = input("x");
        m.cadence = CustomCadence::AfterMeeting;
        m.schedule_hhmm = "not a time".into();
        let id = store.insert_custom_routine(&m).expect("an after-meeting routine has no time");
        assert_eq!(store.custom_routine(id).unwrap().unwrap().schedule_hhmm, "00:00");
    }

    #[test]
    fn a_delete_leaves_the_list_keeps_past_results_and_cannot_touch_a_built_in() {
        let store = Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let id = store.insert_custom_routine(&input("Gone")).unwrap();
        store
            .insert_routine_run(&NewRoutineRun { routine_id: id, ran_at_unix_ms: 1, status: RunStatus::Success, output_summary: "kept".into(), output_json: "{}".into() })
            .unwrap();
        store.delete_custom_routine(id).unwrap();
        assert!(store.list_routines().unwrap().iter().all(|r| r.id != id));
        assert_eq!(store.recent_routine_runs(id, 5).unwrap().len(), 1, "past results stay");
        assert!(matches!(store.delete_custom_routine(id), Err(CustomRoutineError::NotFound)));
        assert!(matches!(store.update_custom_routine(id, &input("back")), Err(CustomRoutineError::NotFound)));
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == RoutineTemplate::DailyBrief).unwrap();
        assert!(matches!(store.delete_custom_routine(brief.id), Err(CustomRoutineError::NotFound)));
    }

    #[test]
    fn edits_and_shared_setters_queue_the_definition_but_a_built_in_queues_nothing() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        store.seed_builtin_routines().unwrap();
        let id = store.insert_custom_routine(&input("Synced")).unwrap();
        let mut edited = input("Synced, edited");
        edited.sources = Some(vec![CustomSource::Gmail, CustomSource::Meetings]);
        store.update_custom_routine(id, &edited).unwrap();
        store.set_routine_enabled(id, false).unwrap();
        store.set_routine_model_pref(id, "anthropic/claude-x").unwrap();
        store.update_routine_schedule(id, "07:15").unwrap();
        let brief = store.list_routines().unwrap().into_iter().find(|r| r.template == RoutineTemplate::DailyBrief).unwrap();
        store.set_routine_enabled(brief.id, false).unwrap();
        store.delete_custom_routine(id).unwrap();
        let sent = outbox(&store, OUTBOX_ROW_TYPE_ROUTINE_DEF);
        assert_eq!(sent.len(), 6, "insert, edit, switch, model, time, delete; nothing for the built-in");
        assert!(sent.windows(2).all(|w| w[1].updated_at_unix_ms > w[0].updated_at_unix_ms), "each later");
        assert_eq!(sent[1].sources, vec![CustomSource::Meetings, CustomSource::Gmail]);
        assert!(!sent[2].enabled);
        assert_eq!(sent[3].model_pref, "anthropic/claude-x");
        assert_eq!(sent[4].schedule_hhmm, "07:15");
        assert!(sent[5].deleted && !sent[4].deleted);
        assert!(sent.iter().all(|d| d.uid == sent[0].uid));
    }

    #[test]
    fn no_device_id_queues_nothing_until_the_backfill() {
        let store = Store::open_in_memory().unwrap();
        let id = store.insert_custom_routine(&input("Early")).unwrap();
        let gone = store.insert_custom_routine(&input("Early, deleted")).unwrap();
        store.delete_custom_routine(gone).unwrap();
        assert!(outbox(&store, OUTBOX_ROW_TYPE_ROUTINE_DEF).is_empty());
        store.enqueue_routine_def_sync_backfill().unwrap();
        assert!(!store.routine_def_sync_backfilled().unwrap(), "no device id: nothing recorded");
        store.set_own_device_id("dev-a");
        store.enqueue_routine_def_sync_backfill().unwrap();
        store.enqueue_routine_def_sync_backfill().unwrap();
        let sent = outbox(&store, OUTBOX_ROW_TYPE_ROUTINE_DEF);
        assert_eq!(sent.len(), 2, "once, tombstone included");
        assert_eq!(sent[0].uid, def(&store, id).uid);
        assert!(sent[1].deleted);
    }

    fn wire(uid: &str, name: &str, updated: i64) -> AppliedRoutineDef {
        AppliedRoutineDef {
            uid: uid.into(),
            name: name.into(),
            instructions: "Do it.".into(),
            cadence: CustomCadence::Daily,
            schedule_hhmm: "08:00".into(),
            sources: vec![CustomSource::Meetings],
            window: CustomWindow::LastDay,
            notify: true,
            propose_gmail_draft: true,
            enabled: true,
            model_pref: "default".into(),
            created_at_unix_ms: 1,
            updated_at_unix_ms: updated,
            deleted: false,
        }
    }

    #[test]
    fn a_pulled_definition_lands_the_later_edit_wins_and_a_delete_is_final() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-b");
        let id = store.apply_synced_routine_def(&wire("u1", "From the Mac", 100)).unwrap().unwrap();
        let r = store.custom_routine(id).unwrap().unwrap();
        assert_eq!((r.name.as_str(), r.schedule_hhmm.as_str()), ("From the Mac", "08:00"));
        assert!(r.custom.as_ref().unwrap().propose_gmail_draft && !r.auto_approve_write_actions);
        assert!(outbox(&store, OUTBOX_ROW_TYPE_ROUTINE_DEF).is_empty(), "a pulled definition is not sent back");
        // An older edit loses, a later one wins.
        store.apply_synced_routine_def(&wire("u1", "Stale", 50)).unwrap();
        assert_eq!(store.custom_routine(id).unwrap().unwrap().name, "From the Mac");
        store.apply_synced_routine_def(&wire("u1", "Renamed", 200)).unwrap();
        assert_eq!(store.custom_routine(id).unwrap().unwrap().name, "Renamed");
        // A delete, then a later edit: still deleted.
        store.apply_synced_routine_def(&AppliedRoutineDef { deleted: true, ..wire("u1", "Renamed", 300) }).unwrap();
        store.apply_synced_routine_def(&wire("u1", "Back?", 400)).unwrap();
        assert!(store.custom_routine(id).unwrap().is_none());
        // A tombstone for a routine never seen is kept, so an older edit cannot bring it in.
        store.apply_synced_routine_def(&AppliedRoutineDef { deleted: true, ..wire("u2", "Never", 300) }).unwrap();
        store.apply_synced_routine_def(&wire("u2", "Never", 100)).unwrap();
        assert!(store.list_routines().unwrap().iter().all(|r| r.custom.as_ref().is_none_or(|c| c.uid != "u2")));
    }

    #[test]
    fn a_pulled_definition_is_bounded_and_the_limit_does_not_drop_it() {
        let store = Store::open_in_memory().unwrap();
        for i in 0..MAX_CUSTOM_ROUTINES {
            store.insert_custom_routine(&input(&format!("Local {i}"))).unwrap();
        }
        let mut big = wire("u-big", &"N".repeat(500), i64::MAX);
        big.instructions = "I".repeat(50_000);
        big.model_pref = "evil/".into();
        big.schedule_hhmm = "junk".into();
        let id = store.apply_synced_routine_def(&big).unwrap().unwrap();
        let r = store.custom_routine(id).unwrap().unwrap();
        assert_eq!(r.name.chars().count(), MAX_NAME_CHARS);
        assert_eq!(r.custom.as_ref().unwrap().instructions.chars().count(), MAX_INSTRUCTIONS_CHARS);
        assert_eq!(r.model_pref, "default");
        assert_eq!(r.schedule_hhmm, "00:00");
        assert!(r.custom.unwrap().updated_at_unix_ms <= now_unix_ms() + SYNCED_DEF_MAX_FUTURE_MS);
        assert_eq!(store.live_custom_routine_count().unwrap(), MAX_CUSTOM_ROUTINES + 1, "kept past the limit");
        assert!(matches!(store.insert_custom_routine(&input("twelfth")), Err(CustomRoutineError::Limit)));
        let bad = AppliedRoutineDef { cadence: CustomCadence::Weekly { day: 9 }, ..wire("u-bad", "x", 1) };
        assert_eq!(store.apply_synced_routine_def(&bad).unwrap(), None);
    }

    fn custom_run(uid: Option<&str>, source_run_id: i64) -> AppliedRoutineRun {
        AppliedRoutineRun {
            source_run_id,
            template: "custom".into(),
            ran_at_unix_ms: 1_000,
            status: RunStatus::Success,
            output_summary: "You promised Ana the deck.".into(),
            output_json: "{}".into(),
            routine_uid: uid.map(str::to_string),
        }
    }

    #[test]
    fn a_custom_run_is_filed_by_uid_and_waits_for_its_definition() {
        let store = Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let other = store.apply_synced_routine_def(&wire("u-other", "Other", 1)).unwrap().unwrap();
        // Arrives before its routine: held, not filed under a built-in or another custom routine.
        assert_eq!(store.apply_synced_routine_run("dev-a", &custom_run(Some("u1"), 7)).unwrap(), None);
        assert_eq!(store.apply_synced_routine_run("dev-a", &custom_run(None, 8)).unwrap(), None, "no uid: dropped");
        let all: i64 = store.conn.query_row("SELECT COUNT(*) FROM routine_run", [], |r| r.get(0)).unwrap();
        assert_eq!(all, 0);
        let id = store.apply_synced_routine_def(&wire("u1", "Promises", 2)).unwrap().unwrap();
        let runs = store.recent_routine_runs(id, 5).unwrap();
        assert_eq!(runs.len(), 1, "filed once the routine arrived");
        assert!(store.recent_routine_runs(other, 5).unwrap().is_empty());
        // A later copy of the same run updates it.
        store.apply_synced_routine_run("dev-a", &AppliedRoutineRun { output_summary: "updated".into(), ..custom_run(Some("u1"), 7) }).unwrap();
        let runs = store.recent_routine_runs(id, 5).unwrap();
        assert_eq!((runs.len(), runs[0].output_summary.as_str()), (1, "updated"));
    }

    #[test]
    fn a_local_custom_run_is_sent_with_its_uid() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let id = store.insert_custom_routine(&input("Sent")).unwrap();
        store
            .insert_routine_run(&NewRoutineRun { routine_id: id, ran_at_unix_ms: 5, status: RunStatus::Success, output_summary: "s".into(), output_json: "{}".into() })
            .unwrap();
        let payload: String = store
            .conn
            .query_row("SELECT payload_json FROM sync_outbox WHERE row_type = 'routine_run'", [], |r| r.get(0))
            .unwrap();
        let run: AppliedRoutineRun = serde_json::from_str(&payload).unwrap();
        assert_eq!(run.template, "custom");
        assert_eq!(run.routine_uid.as_deref(), Some(def(&store, id).uid.as_str()));
    }

    #[test]
    fn an_older_build_reading_a_custom_run_drops_it() {
        // An older build knows no "custom" template: `RoutineTemplate::from_str` is its whole check, and
        // the run carries the template string. Simulated by a template no build knows.
        let store = Store::open_in_memory().unwrap();
        store.seed_builtin_routines().unwrap();
        let run = AppliedRoutineRun { template: "custom_v9".into(), ..custom_run(Some("u1"), 1) };
        assert_eq!(store.apply_synced_routine_run("dev-a", &run).unwrap(), None);
        let all: i64 = store.conn.query_row("SELECT COUNT(*) FROM routine_run", [], |r| r.get(0)).unwrap();
        assert_eq!(all, 0, "not filed under the Daily Brief");
    }

    #[test]
    fn reopening_with_another_schema_stamp_keeps_custom_routines() {
        // Going back a version reruns that build's own idempotent migrations (any other stamp does);
        // the new tables are left as they are.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("custom.sqlite");
        let id = {
            let store = Store::open(&path, std::path::Path::new("")).unwrap();
            store.insert_custom_routine(&input("Survives")).unwrap()
        };
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "user_version", 12345).unwrap();
        }
        let store = Store::open(&path, std::path::Path::new("")).unwrap();
        assert_eq!(store.custom_routine(id).unwrap().unwrap().name, "Survives");
    }

    fn meeting(store: &Store, device: &str, start: i64, end: i64, title: &str, summary: Option<&str>) -> i64 {
        let id = store
            .insert_meeting(&NewMeeting {
                device_id: device.into(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.into(),
                attendees: vec![],
                trigger: crate::MeetingTrigger::Manual,
                audio_path: None,
                status: MeetingStatus::Recording,
            })
            .unwrap();
        store.complete_meeting(id, end, None).unwrap();
        if let Some(s) = summary {
            store.update_meeting_summary(id, s, &[], &[], &[], "p", "m").unwrap();
        }
        id
    }

    #[test]
    fn after_meeting_runs_once_per_call_only_for_summarized_meetings_ended_since_it_was_made() {
        let store = Store::open_in_memory().unwrap();
        let hour = 60 * 60 * 1000;
        let t0 = 1_800_000_000_000;
        let before = meeting(&store, "d1", t0 - 3 * hour, t0 - 2 * hour, "Before", Some("old"));
        let no_summary = meeting(&store, "d1", t0 + hour, t0 + 2 * hour, "Unsummarized", None);
        let call = meeting(&store, "d1", t0 + 3 * hour, t0 + 4 * hour, "Pricing", Some("Agreed pricing"));
        // The same call recorded on another device.
        let copy = meeting(&store, "d2", t0 + 3 * hour, t0 + 4 * hour, "Pricing", Some("Agreed pricing"));
        let due = store.custom_after_meeting_due("u1", t0, t0 + 5 * hour, 5).unwrap();
        assert_eq!(due.len(), 1, "one call, not two copies; not the one before, not the unsummarized one");
        assert!([call, copy].contains(&due[0].id));
        assert!(![before, no_summary].contains(&due[0].id));
        assert!(store.mark_custom_meeting_run("u1", &[due[0].id], t0 + 5 * hour).unwrap());
        assert!(store.custom_after_meeting_due("u1", t0, t0 + 6 * hour, 5).unwrap().is_empty(), "a copy does not run it again");
        // A regenerated summary does not run it again either.
        store.update_meeting_summary(call, "Agreed pricing, again", &[], &[], &[], "p", "m").unwrap();
        assert!(store.custom_after_meeting_due("u1", t0, t0 + 6 * hour, 5).unwrap().is_empty());
        // Another routine has its own record.
        assert_eq!(store.custom_after_meeting_due("u2", t0, t0 + 6 * hour, 5).unwrap().len(), 1);
        // A summary arriving later (here, written later) makes the meeting due then.
        store.update_meeting_summary(no_summary, "Late summary", &[], &[], &[], "p", "m").unwrap();
        let due = store.custom_after_meeting_due("u1", t0, t0 + 6 * hour, 5).unwrap();
        assert_eq!(due.iter().map(|m| m.id).collect::<Vec<_>>(), vec![no_summary]);
    }
}
