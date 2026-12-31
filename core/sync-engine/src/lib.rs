//! Settings sync engine: pushes/pulls field-level, last-writer-wins
//! settings to/from an account's Turso data-plane database
//! (docs/superpowers/specs/2026-07-30-sync-data-layer-design.md). Owns its
//! own async runtime and exposes only synchronous, blocking functions —
//! the same "own the async, expose sync at the boundary" pattern
//! core/mcp-host already uses for its own async dependency (rmcp/tokio).
//!
//! Settings VALUES are opaque strings to this crate — Swift is the only
//! source of truth for what a field means and how to encode/decode its
//! real type (a provider enum, an Int, a Bool, a Set<String>). This crate
//! only does last-writer-wins comparison, encryption, and Turso I/O.
//!
//! A separate crate from core/sync (not a module added to it): core/sync
//! is documented as pure cryptographic primitives that touch no network
//! and no disk. This crate is the opposite — all I/O, no crypto of its
//! own — so it depends on core/sync rather than blurring that boundary.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine as _};
use libsql::{params, Builder, Connection, Database};
use memory;
use serde::{Deserialize, Serialize};
use sync::GroupKey;
use tokio::runtime::Runtime;

mod content;
mod kind_backfill;
mod outbox;
mod restore_flush;
#[cfg(test)]
mod restore_tests;
#[cfg(test)]
mod meeting_edit_tests;
#[cfg(test)]
mod notes_tests;
#[cfg(test)]
mod restore_refusal_tests;
#[cfg(test)]
mod scan_order_tests;
#[cfg(test)]
mod catch_up_tests;
#[cfg(test)]
mod new_library_tests;
mod slice_backfill;
mod tls;
pub use kind_backfill::{
    kind_backfill_percent, kind_backfill_step, BackfillStop, KindBackfillProgress,
};
/// Below this much of a runner backfill's total budget left, no new step starts (nor, in the runner's `backfill`
/// command, the slice pass after the kind pass).
pub const BACKFILL_MIN_STEP_REMAINING: Duration = kind_backfill::MIN_STEP_REMAINING;
pub use content::{
    ensure_content_schema, last_pull_stats_json, more_to_pull, pull_content, push_content,
    seal_client_cleanup, take_forgotten_meeting_files, PullOptions,
};
pub use outbox::{dispatch_outbox, OutboxDispatchSummary};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SettingsField {
    pub value: String,
    pub updated_at_unix_ms: i64,
    #[serde(default)]
    pub is_deleted: bool,
}

#[derive(Debug, Clone)]
pub enum SyncEngineError {
    Connection(String),
    Query(String),
    Crypto,
}

impl std::fmt::Display for SyncEngineError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SyncEngineError::Connection(msg) => write!(f, "settings sync connection failed: {msg}"),
            SyncEngineError::Query(msg) => write!(f, "settings sync query failed: {msg}"),
            SyncEngineError::Crypto => write!(f, "settings sync encrypt/decrypt failed"),
        }
    }
}

impl std::error::Error for SyncEngineError {}

fn runtime() -> &'static Runtime {
    static RUNTIME: OnceLock<Runtime> = OnceLock::new();
    RUNTIME.get_or_init(|| Runtime::new().expect("failed to create tokio runtime"))
}

/// `sync_settings`/`sync_content` are called from Swift's single serial
/// `CoreMemoryStore.accessQueue` (deliberately, so a Turso write can't race a
/// local DB write against the same store handle — see ContentSyncCoordinator.swift's
/// comment on why this isn't `Task.detached`). That means a hung network call here
/// blocks EVERY local read/write in the app, not just sync, for as long as the hang
/// lasts. This timeout bounds that: a slow/unreachable Turso endpoint fails the sync
/// round (already handled gracefully by both callers) instead of freezing the app.
const SYNC_TIMEOUT: Duration = Duration::from_secs(30);

/// Runs `fut` under `duration`, turning a timeout into a `SyncEngineError` instead of
/// hanging forever. Shared by `sync_settings` and `sync_content` (both call this with
/// `SYNC_TIMEOUT`) rather than duplicated inline in each, so this fix lives in one
/// place. `label` distinguishes which one timed out in the returned error message.
async fn with_timeout<T>(
    duration: Duration,
    label: &str,
    fut: impl std::future::Future<Output = Result<T, SyncEngineError>>,
) -> Result<T, SyncEngineError> {
    tokio::time::timeout(duration, fut)
        .await
        .unwrap_or_else(|_| {
            Err(SyncEngineError::Connection(format!(
                "{label} timed out after {}s",
                duration.as_secs()
            )))
        })
}

struct RemoteHandle {
    turso_url: String,
    turso_token: String,
    db: Database,
}

/// Counts real connector builds (cache misses) in `remote_connection`, so a
/// test can assert the cache is actually being hit rather than silently
/// rebuilding on every call.
#[cfg(test)]
static REMOTE_BUILD_COUNT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Connects to the account's Turso data-plane database, reusing a single
/// cached `Database`/HTTPS connector across every sync call instead of
/// rebuilding one on each ~60s tick (`ContentSyncCoordinator`/
/// `SettingsSyncCoordinator` in the macOS app). Rebuilt only when
/// `turso_url`/`turso_token` change (e.g. re-auth).
///
/// The connector is `tls::https_connector` (rustls 0.23): OS roots on desktop and
/// iOS, bundled Mozilla roots on Android, and a failed OS-store read falls back to
/// the bundled roots instead of panicking as libsql's own hyper-rustls 0.25
/// connector did. The build still runs inside `tokio::spawn`, so any panic in
/// libsql's builder comes back as an ordinary `Err` instead of unwinding into an
/// `extern "C"` caller.
async fn remote_connection(
    turso_url: &str,
    turso_token: &str,
) -> Result<Connection, SyncEngineError> {
    static CACHE: OnceLock<Mutex<Option<RemoteHandle>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(None));

    if let Some(handle) = cache.lock().unwrap().as_ref() {
        if handle.turso_url == turso_url && handle.turso_token == turso_token {
            return handle
                .db
                .connect()
                .map_err(|e| SyncEngineError::Connection(e.to_string()));
        }
    }

    #[cfg(test)]
    REMOTE_BUILD_COUNT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    let url = turso_url.to_string();
    let token = turso_token.to_string();
    let db = tokio::spawn(async move {
        Builder::new_remote(url, token)
            .connector(tls::https_connector())
            .build()
            .await
    })
    .await
    .map_err(|e| SyncEngineError::Connection(format!("connector setup panicked: {e}")))?
    .map_err(|e| SyncEngineError::Connection(e.to_string()))?;

    let conn = db
        .connect()
        .map_err(|e| SyncEngineError::Connection(e.to_string()))?;
    *cache.lock().unwrap() = Some(RemoteHandle {
        turso_url: turso_url.to_string(),
        turso_token: turso_token.to_string(),
        db,
    });
    Ok(conn)
}

const MAX_FUTURE_SKEW_MS: i64 = 5 * 60 * 1000; // 5 minutes

pub(crate) fn now_unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Pushes every field in `local_fields` whose `updated_at_unix_ms` is
/// strictly newer than what's currently stored for that `field_key`
/// (a compare-and-set UPSERT — a stale push cannot clobber a newer
/// remote value), then pulls every `settings_field` row strictly newer
/// than what `local_fields` already has, decrypts it, and returns it as
/// a delta — only the fields the caller needs to apply locally, not the
/// full remote state.
pub async fn sync_settings_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    local_fields: &HashMap<String, SettingsField>,
) -> Result<HashMap<String, SettingsField>, SyncEngineError> {
    ensure_schema(conn).await?;
    // One read compares every field (perf review item 9): it returns the relay's newer rows, and says
    // which local fields the relay is missing or holds older. Only those are pushed, in one batch. A
    // field already on the relay is not sent again, and a relay that lost a field gets it back this round.
    let (delta, to_push) = pull_delta(conn, group_key, local_fields).await?;
    push_fields(conn, group_key, local_fields, &to_push).await?;
    Ok(delta)
}

/// Connects to the account's Turso data-plane database over the network
/// and delegates to `sync_settings_with_connection` (public so tests, here and in the
/// cloud runner, can run it against a local database). The only function in
/// this crate that actually touches the network — everything else is
/// tested locally via `Builder::new_local`.
pub fn sync_settings(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    local_fields: &HashMap<String, SettingsField>,
) -> Result<HashMap<String, SettingsField>, SyncEngineError> {
    runtime().block_on(with_timeout(SYNC_TIMEOUT, "settings sync", async {
        let conn = remote_connection(turso_url, turso_token).await?;
        sync_settings_with_connection(&conn, group_key, local_fields).await
    }))
}

/// Runs one content-sync round trip against the account's Turso data-plane database:
/// pushes this device's unpushed rows, then pulls and applies any peer devices' new
/// rows directly into `store` (docs/superpowers/plans/2026-07-30-sync-content-data-layer.md).
/// Unlike `sync_settings`, there is no delta returned — everything is applied inside
/// this call via `memory::Store`'s public API.
pub fn sync_content(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
) -> Result<(), SyncEngineError> {
    // Before connecting: it needs only the group key and the local epoch, so a round that never reaches the
    // relay still leaves no raw calendar id behind.
    content::seal_client_cleanup(store, group_key, device_id);
    let phase = Mutex::new("connect");
    let set = |p: &'static str| *phase.lock().unwrap() = p;
    // Before connecting: the timeout covers the connect too, and the backfill step measures its room from here.
    let started = std::time::Instant::now();
    content::round_peers::begin(device_id);
    let result = runtime().block_on(with_timeout(SYNC_TIMEOUT, "content sync", async {
        let conn = remote_connection(turso_url, turso_token).await?;
        content_round_from(&conn, group_key, store, device_id, &set, started).await
    }));
    content::round_peers::end();
    finish_round(store, &result, *phase.lock().unwrap());
    result
}

/// One `sync_content` round after connecting; `set` names the phase it is in. Tests only: it takes its own clock
/// after the connect, so no production caller may use it (`sync_content` times from before the connect).
#[cfg(test)]
async fn content_round(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    set: &dyn Fn(&'static str),
) -> Result<(), SyncEngineError> {
    content_round_from(
        conn,
        group_key,
        store,
        device_id,
        set,
        std::time::Instant::now(),
    )
    .await
}

/// [`content_round`] for a round whose `SYNC_TIMEOUT` clock started at `round_started` (before the connect).
async fn content_round_from(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    set: &dyn Fn(&'static str),
    round_started: std::time::Instant,
) -> Result<(), SyncEngineError> {
    set("schema");
    content::ensure_content_schema(conn).await?;
    // Also here (already done before connecting in `sync_content`), for rounds driven on a connection.
    content::seal_client_cleanup(store, group_key, device_id);
    // A restored library first sends what its former self had not pushed (backups, section 17.7).
    restore_flush::flush_former_self(conn, group_key, store).await?;
    set("push");
    content::push_content(conn, group_key, store, device_id).await?;
    set("pull");
    content::pull_content(conn, group_key, store, device_id).await?;
    // docs/adr/0001 slice 2: the outbox delivers alongside the legacy scan above
    // (same keys, same plaintext). It runs after the pull so that if its pass overruns the
    // shared SYNC_TIMEOUT, inbound data has already been applied — a backlog can
    // slow the outbox down, never starve the pull.
    // "Remove this device" requests made here go on the relay before the outbox pass counts the devices still to
    // update. Desktop rounds only: the pull-only round never publishes a removal.
    content::publish_retired_devices(conn, group_key, store, device_id).await;
    set("outbox");
    // The outbox stops OUTBOX_SPARE before the round's timeout; what it did not send goes next round.
    let round_end = tokio::time::Instant::from_std(round_started) + SYNC_TIMEOUT;
    outbox::dispatch_outbox_until(
        conn,
        group_key,
        store,
        device_id,
        now_unix_ms(),
        Some(round_end - OUTBOX_SPARE),
    )
    .await?;
    // Last: a tombstone this device just enqueued is on the relay before its meeting's server rows go, and
    // a peer's tombstone for this device's meeting pulled above is cleaned up this round. Best effort and
    // time-boxed: it never fails the round, and it gets only what is left of the round (none left: next round).
    set("forgotten cleanup");
    if let Some(left) = time_left(round_end) {
        let _ = tokio::time::timeout(
            left,
            content::delete_forgotten_meeting_rows(conn, group_key, store, device_id),
        )
        .await;
    }
    // The same for a client delete's items (its own, or a peer's tombstone naming this device's rows).
    if let Some(left) = time_left(round_end) {
        let _ = tokio::time::timeout(
            left,
            content::delete_forgotten_client_rows(conn, store, device_id),
        )
        .await;
    }
    set("kind backfill");
    run_kind_backfill(conn, group_key, store, device_id, round_started).await;
    Ok(())
}

/// What a desktop round keeps back from its outbox for the steps after it, so the round ends inside
/// `SYNC_TIMEOUT`.
const OUTBOX_SPARE: Duration = Duration::from_secs(3);

/// Time to give a best-effort step before `round_end`, keeping a second spare; `None` when under that.
fn time_left(round_end: tokio::time::Instant) -> Option<Duration> {
    round_end
        .checked_duration_since(tokio::time::Instant::now())
        .and_then(|d| d.checked_sub(Duration::from_secs(1)))
        .filter(|d| !d.is_zero())
}

/// How long one desktop round spends on the `kind_tag` backfill. Short on purpose: the step runs on the thread that
/// serialises every local store call (the Mac's access queue, the Windows store actor), so it is throttled to this
/// once per round rather than a long burst.
const KIND_BACKFILL_BUDGET: Duration = Duration::from_secs(2);

#[cfg(test)]
thread_local! {
    /// Tests: the backfill budget of a round.
    static TEST_BACKFILL_BUDGET: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
    /// Tests: this round's pull has more to pull (the real flag is process-wide, so parallel tests would race on it).
    static TEST_MORE_TO_PULL: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn pull_has_more() -> bool {
    #[cfg(test)]
    if let Some(b) = TEST_MORE_TO_PULL.with(|c| c.get()) {
        return b;
    }
    more_to_pull()
}

fn kind_backfill_budget() -> Duration {
    #[cfg(test)]
    if let Some(b) = TEST_BACKFILL_BUDGET.with(|c| c.get()) {
        return b;
    }
    KIND_BACKFILL_BUDGET
}

/// Whether a round `elapsed` into its [`SYNC_TIMEOUT`] still has room for a backfill step: its budget, its hang
/// backstop and 2 s to spare. A step that cannot finish inside the timeout does not start, so the backfill never
/// turns an otherwise good round into a timeout.
fn kind_backfill_fits(elapsed: Duration, budget: Duration) -> bool {
    // `elapsed` runs from before the connect, which the same timeout covers.
    const SPARE: Duration = Duration::from_secs(2);
    elapsed + budget + kind_backfill::BACKSTOP_SLACK + SPARE <= SYNC_TIMEOUT
}

/// The last thing a desktop round does: one bounded `kind_tag` backfill step (docs/superpowers/specs/
/// 2026-11-17-items-kind-tag-design.md). Best effort: an error is logged and the round carries on.
async fn run_kind_backfill(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    round_started: std::time::Instant,
) {
    // This round's own pull stopped with rows still waiting (the flag is set at the end of every pull): the device is
    // catching up, and the store's serial lane is better spent on that than on the backfill.
    if pull_has_more() {
        return;
    }
    let budget = kind_backfill_budget();
    if !kind_backfill_fits(round_started.elapsed(), budget) {
        return;
    }
    match kind_backfill_step(conn, group_key, store, device_id, budget).await {
        Ok(progress) => {
            if let Err(e) = kind_backfill::record_progress(store, &progress) {
                eprintln!("[sync] kind_tag backfill progress not saved: {e}");
            }
        }
        Err(e) => eprintln!("[sync] kind_tag backfill: {e}"),
    }
}

/// [`sync_content`] for a peer that only pulls (the iPhone in M4.0, which has nothing to
/// push): no `push_content`, no `dispatch_outbox`, and the pull takes [`PullOptions`]
/// (its capture window). Its only relay write is its capability markers at `local_seq` 0
/// (`content::PULL_ONLY_MARKERS`). Same timeout and last-error recording as `sync_content`.
pub fn sync_content_pull_only(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
) -> Result<(), SyncEngineError> {
    // Before connecting, as in `sync_content`.
    content::seal_client_cleanup(store, group_key, device_id);
    let phase = Mutex::new("connect");
    let result = runtime().block_on(with_timeout(SYNC_TIMEOUT, "content sync", async {
        let conn = remote_connection(turso_url, turso_token).await?;
        pull_only_phased(&conn, group_key, store, device_id, options, &phase).await
    }));
    finish_round(store, &result, *phase.lock().unwrap());
    result
}

/// The body of [`sync_content_pull_only`] after connecting, public so tests (here and
/// core/phone-tests' phone_meeting_count) can run it against a local database.
pub async fn pull_only_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
) -> Result<(), SyncEngineError> {
    pull_only_phased(
        conn,
        group_key,
        store,
        device_id,
        options,
        &Mutex::new("connect"),
    )
    .await
}

/// [`pull_only_with_connection`] that reports the phase it is in through `phase`, so a
/// failure is recorded against the right step (`schema` vs `pull`), as `sync_content` does.
async fn pull_only_phased(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
    phase: &Mutex<&'static str>,
) -> Result<(), SyncEngineError> {
    *phase.lock().unwrap() = "schema";
    content::ensure_content_schema(conn).await?;
    content::seal_client_cleanup(store, group_key, device_id);
    // Its only write: the markers of what it applies, so desktops count it in "N devices still need to
    // update" (client deletes). Before the pull, so a long or failed pull still announces them.
    content::announce_pull_only_markers(conn, group_key, device_id).await;
    *phase.lock().unwrap() = "pull";
    // A pull-only peer (the phone) has no skins, so it never fetches their rows.
    let pulled =
        content::pull_content_without_skins(conn, group_key, store, device_id, options).await;
    // The phone's own "update needed" line (a desktop's outbox pass stores the same count).
    content::record_pending_tombstone_devices(conn, store, device_id).await;
    pulled
}

/// What one [`runner_pull`] read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RunnerPullReport {
    /// Every allowlisted row on the relay was read: no peer had rows still waiting when the pull
    /// stopped. Its store then holds every client setting and filing the allowlist names. False when
    /// the budget ran out first (the newest rows are in, older ones are not).
    pub complete: bool,
    /// Rows applied to the store, over every round.
    pub rows_applied: usize,
    /// Every other device on the relay has announced the topics capability, so no sender is holding its
    /// client settings and filings back. While one has not, a complete pull can still lack an exclusion.
    pub exclusion_rows_published: bool,
    /// Rows fetched from the relay (applied or not) and pull rounds run, over the whole pull: what the
    /// run cost in rows read. Counts only.
    pub rows_fetched: usize,
    pub rounds: usize,
    /// Per row type (see [`PULL_TYPE_NAMES`]): rows fetched and rows applied. "Dropped" is fetched minus
    /// applied (not counted apart, so a row that was skipped, undecodable or already applied all read as
    /// dropped). The fetched counts sum to `rows_fetched`; the applied counts plus `own_results_applied`
    /// sum to `rows_applied`.
    pub by_type: [PullTypeCounts; PULL_TYPE_NAMES.len()],
    /// Of `rows_applied`: the runner's own earlier results read back after the rounds (not fetched in them).
    pub own_results_applied: usize,
    /// Why fetched rows were not applied, summed over the pull: already applied earlier, would not decrypt
    /// or decode, left out by the allowlist, outside the item window.
    pub already_applied: usize,
    pub undecodable: usize,
    pub skipped_allowlist: usize,
    pub skipped_window: usize,
    /// Of the skipped `items` rows, by reason: an added (MCP) item, a kind not granted, a Google Calendar
    /// event, outside the item window.
    pub skip_mcp: usize,
    pub skip_kind: usize,
    pub skip_google_cal: usize,
    pub skip_item_window: usize,
    /// Rows fetched but not handled in their page (a budget stopped it): fetched again by a later pass, so
    /// they count as fetched more than once. And rows deferred to the parent-meeting pass (applied there,
    /// not counted as applied). Fetched minus applied is about already_applied + undecodable +
    /// skipped_allowlist + skipped_window + refetch + deferred.
    pub refetch: usize,
    pub deferred: usize,
    /// Over every round: time fetching from the relay, time applying (live pages and gap pages), and the longest single round.
    pub fetch_ms: u64,
    pub apply_ms: u64,
    pub max_round_ms: u64,
    /// How many slice tags the `items` query carried (a per-query constant: the most any round's did). 0 without a
    /// kind restriction, when they would be too many, or on a relay without the `slice_tag` column.
    pub slice_tags: usize,
    /// Whether the relay's pull indexes served at least one query (any round): `pull_index=on|off` in the diagnostics.
    pub pull_index: bool,
}

/// Row types a pull diagnostic names. Fixed names only: a row type read from the relay that is not one of
/// these counts as "other", so no relay-supplied text is ever printed.
pub const PULL_TYPE_NAMES: [&str; 18] = [
    "items",
    "meeting",
    "capture_item",
    "transcript_segment",
    "routine_run",
    "meeting_prep",
    "tombstone",
    "marker",
    "topic_seed",
    "topic_verdict",
    "topic_other",
    "person",
    "meeting_speaker",
    "profile_suggestion",
    "live_alert",
    "provider_spend",
    "skin",
    "other",
];

/// Rows of one type in a pull: how many were fetched and how many applied.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PullTypeCounts {
    pub fetched: usize,
    pub applied: usize,
}

/// The index in [`PULL_TYPE_NAMES`] a relay `row_type` counts under: the delete rows are "tombstone", the
/// capability and bookkeeping rows "marker".
pub fn pull_type_index(row_type: &str) -> usize {
    let name = match row_type {
        "items" | "meeting" | "capture_item" | "transcript_segment" | "routine_run"
        | "meeting_prep" | "topic_seed" | "topic_verdict" | "person" | "meeting_speaker"
        | "live_alert" | "provider_spend" => row_type,
        "profile_suggestion" | "profile_suggestion_status" => "profile_suggestion",
        "skin" | "skin_image_chunk" => "skin",
        t if t.starts_with("topic_") && !t.ends_with("_capability") && t != "topic_seed_purged" => {
            "topic_other"
        }
        "meeting_forgotten" | "client_item_forgotten" | "topic_seed_purged" => "tombstone",
        t if t.ends_with("_capability")
            || t == "device_retired"
            || t == "kind_backfill_claim"
            || t == "slice_backfill_claim" =>
        {
            "marker"
        }
        _ => "other",
    };
    PULL_TYPE_NAMES
        .iter()
        .position(|n| *n == name)
        .unwrap_or(PULL_TYPE_NAMES.len() - 1)
}

/// How long the cloud runner's pull keeps starting rounds. Its store starts empty every run, so one
/// round (bounded for a phone's `SYNC_TIMEOUT`) is rarely enough; the runner has no UI waiting on it.
const RUNNER_PULL_BUDGET: Duration = Duration::from_secs(420);

/// The cloud runner's pull, before it runs its routines: into `store` (empty each run), only the row
/// types in `options.row_type_allowlist` (plus tombstones and markers, and a transcript's meeting),
/// newest first, inside `options.item_window_ms`. It announces the pull-only markers first, so no peer
/// holds rows back for it, and sends nothing else: no `push_content`, no outbox (see [`runner_dispatch`]).
/// Rounds repeat until nothing waits or [`RUNNER_PULL_BUDGET`] is spent. The store is new, so the live
/// ranges read every peer's tombstones from the start (the once-per-database catch-up is marked done, see
/// `content::mark_new_store_tombstones_read`). A pull stopped by the budget succeeds and its report says it
/// is not complete, so a run never works from rows a delete may have removed.
pub fn runner_pull(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
) -> Result<RunnerPullReport, SyncEngineError> {
    content::seal_client_cleanup(store, group_key, device_id);
    let phase = Mutex::new("connect");
    let result = runtime().block_on(with_timeout(
        RUNNER_PULL_BUDGET + SYNC_TIMEOUT,
        "runner pull",
        async {
            let conn = remote_connection(turso_url, turso_token).await?;
            runner_pull_phased(
                &conn,
                group_key,
                store,
                device_id,
                options,
                RUNNER_PULL_BUDGET,
                &phase,
            )
            .await
        },
    ));
    finish_round(
        store,
        &result.as_ref().map(|_| ()).map_err(Clone::clone),
        *phase.lock().unwrap(),
    );
    result
}

/// The body of [`runner_pull`] after connecting, public so tests can run it against a local database.
pub async fn runner_pull_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
) -> Result<RunnerPullReport, SyncEngineError> {
    runner_pull_phased(
        conn,
        group_key,
        store,
        device_id,
        options,
        RUNNER_PULL_BUDGET,
        &Mutex::new("connect"),
    )
    .await
}

async fn runner_pull_phased(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    options: &PullOptions,
    budget: Duration,
    phase: &Mutex<&'static str>,
) -> Result<RunnerPullReport, SyncEngineError> {
    *phase.lock().unwrap() = "schema";
    content::ensure_content_schema(conn).await?;
    content::seal_client_cleanup(store, group_key, device_id);
    content::announce_pull_only_markers(conn, group_key, device_id).await;
    // Before the run writes anything: this store is new, but this device has rows on the relay from earlier
    // runs. Its rows are numbered above them, and so are its run ids (a peer keys a synced run by origin
    // device and run id): every earlier run's ids are below the relay top, since `runner_dispatch` sends
    // above every run id in its store.
    let floor = content::own_top_seq(conn, device_id).await? + 1;
    store
        .raise_local_seq_floor(floor)
        .and_then(|()| store.raise_routine_run_id_floor(floor))
        .map_err(|e| SyncEngineError::Query(e.to_string()))?;
    // This store is new: see `mark_new_store_tombstones_read`.
    content::mark_new_store_tombstones_read(store)?;
    *phase.lock().unwrap() = "pull";
    let deadline = std::time::Instant::now() + budget;
    let mut settled = false;
    let mut report = RunnerPullReport::default();
    loop {
        // Each round applies tombstones and runs the owed full-text clean-up after a delete.
        let round_started = std::time::Instant::now();
        let round = content::runner_pull_round(conn, group_key, store, device_id, options).await?;
        let more = round.more;
        report.rows_applied += round.applied;
        report.rows_fetched += round.fetched;
        report.rounds += 1;
        for (total, add) in report.by_type.iter_mut().zip(round.by_type) {
            total.fetched += add.fetched;
            total.applied += add.applied;
        }
        report.already_applied += round.already_applied;
        report.undecodable += round.undecodable;
        report.skipped_allowlist += round.skipped_allowlist;
        report.skipped_window += round.skipped_window;
        report.skip_mcp += round.skip_mcp;
        report.skip_kind += round.skip_kind;
        report.skip_google_cal += round.skip_google_cal;
        report.skip_item_window += round.skip_item_window;
        report.refetch += round.refetch;
        report.deferred += round.deferred;
        report.fetch_ms += round.fetch_ms;
        report.apply_ms += round.apply_ms;
        report.max_round_ms = report
            .max_round_ms
            .max(round_started.elapsed().as_millis() as u64);
        report.slice_tags = report.slice_tags.max(round.slice_tags);
        report.pull_index |= round.pull_index;
        let caught_up = content::tombstones_caught_up(store);
        if !more && caught_up {
            // One more round retries lines read before their (held) meeting, which only a round's
            // pending pass does.
            if settled || !content::any_pending_dependency(conn, store, device_id).await? {
                report.complete = true;
                break;
            }
            settled = true;
            continue;
        }
        if std::time::Instant::now() >= deadline {
            // Defensive: the runner's store is always marked caught up, so this is not reached.
            if !caught_up {
                return Err(SyncEngineError::Query(
                    "not every device's deletes were read in time".to_string(),
                ));
            }
            // The newest rows are in; older history inside the window is left for a later run.
            break;
        }
    }
    // After the peers' rows (tombstones included), so a result a delete forgot stays forgotten.
    let own_types: Vec<&str> = match &options.row_type_allowlist {
        Some(allow) => allow.iter().map(String::as_str).collect(),
        None => vec![
            memory::OUTBOX_ROW_TYPE_ROUTINE_RUN,
            memory::OUTBOX_ROW_TYPE_MEETING_PREP,
        ],
    };
    report.own_results_applied =
        content::read_own_results(conn, group_key, store, device_id, &own_types).await?;
    report.rows_applied += report.own_results_applied;
    report.exclusion_rows_published = content::client_settings_published(conn, device_id).await?;
    content::record_pending_tombstone_devices(conn, store, device_id).await;
    Ok(report)
}

/// The cloud runner's one-time `kind_tag` backfill over the whole relay (`kind_backfill_step` in a loop, see
/// `kind_backfill::run_runner_backfill`): for at most about `total_budget`, in steps of `step_budget`. Returns where
/// it stands: `finished`, or not (budget spent, or another device's fresh claim holds the walk). A new store walks
/// again from the start and skips rows already tagged, so a later run resumes. Nothing but the tag is written back.
pub fn runner_kind_backfill(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
) -> Result<KindBackfillProgress, SyncEngineError> {
    runner_kind_backfill_observed(
        turso_url,
        turso_token,
        group_key,
        store,
        device_id,
        total_budget,
        step_budget,
        &mut |_, _| {},
    )
    .map(|(p, _)| p)
}

/// [`runner_kind_backfill`], calling `on_step(progress, steps so far)` after every step (the CLI's progress line).
/// Also returns the [`BackfillStop`]: why it stopped (finished, budget spent, or another device's claim held it).
#[allow(clippy::too_many_arguments)]
pub fn runner_kind_backfill_observed(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
    on_step: &mut dyn FnMut(&KindBackfillProgress, usize),
) -> Result<(KindBackfillProgress, BackfillStop), SyncEngineError> {
    runtime().block_on(with_timeout(
        total_budget + step_budget + kind_backfill::BACKSTOP_SLACK + SYNC_TIMEOUT,
        "runner kind backfill",
        async {
            let conn = remote_connection(turso_url, turso_token).await?;
            kind_backfill::run_runner_backfill(
                &conn,
                group_key,
                store,
                device_id,
                total_budget,
                step_budget,
                on_step,
            )
            .await
        },
    ))
}

/// The body of [`runner_kind_backfill`] after connecting, public so tests can run it against a local database.
pub async fn runner_kind_backfill_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
) -> Result<KindBackfillProgress, SyncEngineError> {
    runner_kind_backfill_observed_with_connection(
        conn,
        group_key,
        store,
        device_id,
        total_budget,
        step_budget,
        &mut |_, _| {},
    )
    .await
    .map(|(p, _)| p)
}

/// [`runner_kind_backfill_with_connection`] with the per-step callback; also returns the [`BackfillStop`] (why it stopped).
pub async fn runner_kind_backfill_observed_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
    on_step: &mut dyn FnMut(&KindBackfillProgress, usize),
) -> Result<(KindBackfillProgress, BackfillStop), SyncEngineError> {
    kind_backfill::run_runner_backfill(
        conn,
        group_key,
        store,
        device_id,
        total_budget,
        step_budget,
        on_step,
    )
    .await
}

/// The cloud runner's one-time `slice_tag` backfill over the whole relay, run by its `backfill` command after
/// [`runner_kind_backfill_observed`]: the same walk, steps, retries and stop rules over `slice_tag`, with its own
/// claim and progress keys (`slice_backfill::run_runner_slice_backfill`). The apps never run it. Nothing but the
/// tag is written back.
#[allow(clippy::too_many_arguments)]
pub fn runner_slice_backfill_observed(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
    on_step: &mut dyn FnMut(&KindBackfillProgress, usize),
) -> Result<(KindBackfillProgress, BackfillStop), SyncEngineError> {
    runtime().block_on(with_timeout(
        total_budget + step_budget + kind_backfill::BACKSTOP_SLACK + SYNC_TIMEOUT,
        "runner slice backfill",
        async {
            let conn = remote_connection(turso_url, turso_token).await?;
            slice_backfill::run_runner_slice_backfill(
                &conn,
                group_key,
                store,
                device_id,
                total_budget,
                step_budget,
                on_step,
            )
            .await
        },
    ))
}

/// The body of [`runner_slice_backfill_observed`] after connecting, public so tests can run it against a local
/// database.
pub async fn runner_slice_backfill_observed_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    total_budget: Duration,
    step_budget: Duration,
    on_step: &mut dyn FnMut(&KindBackfillProgress, usize),
) -> Result<(KindBackfillProgress, BackfillStop), SyncEngineError> {
    slice_backfill::run_runner_slice_backfill(
        conn,
        group_key,
        store,
        device_id,
        total_budget,
        step_budget,
        on_step,
    )
    .await
}

/// The cloud runner's send, after its routines ran: delivers its outbox (the `routine_run` and
/// `meeting_prep` rows the run wrote), numbered above every row this device already has on the relay
/// (its store is new each run), then removes the relay rows of anything a delete named. Never runs
/// `push_content`, so nothing pulled is sent back.
pub fn runner_dispatch(
    turso_url: &str,
    turso_token: &str,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
) -> Result<(), SyncEngineError> {
    content::seal_client_cleanup(store, group_key, device_id);
    let phase = Mutex::new("connect");
    let result = runtime().block_on(with_timeout(SYNC_TIMEOUT, "runner dispatch", async {
        let conn = remote_connection(turso_url, turso_token).await?;
        runner_dispatch_phased(&conn, group_key, store, device_id, &phase).await
    }));
    finish_round(store, &result, *phase.lock().unwrap());
    result
}

/// The body of [`runner_dispatch`] after connecting, public so tests can run it against a local database.
pub async fn runner_dispatch_with_connection(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
) -> Result<(), SyncEngineError> {
    runner_dispatch_phased(conn, group_key, store, device_id, &Mutex::new("connect")).await
}

async fn runner_dispatch_phased(
    conn: &Connection,
    group_key: &GroupKey,
    store: &memory::Store,
    device_id: &str,
    phase: &Mutex<&'static str>,
) -> Result<(), SyncEngineError> {
    *phase.lock().unwrap() = "schema";
    content::ensure_content_schema(conn).await?;
    content::seal_client_cleanup(store, group_key, device_id);
    *phase.lock().unwrap() = "outbox";
    // A relay insert at a key it already holds is ignored, and this store's counter started at 1. Above every
    // run id here too (pulled runs take ids in this store), so the relay top passes every run id this device
    // sent, which is what the next run's id floor ([`runner_pull`]) relies on.
    let top = content::own_top_seq(conn, device_id).await?;
    store
        .max_routine_run_id()
        .and_then(|max_run| store.raise_local_seq_floor(top.max(max_run) + 1))
        .map_err(|e| SyncEngineError::Query(e.to_string()))?;
    outbox::dispatch_outbox_without_scan(conn, group_key, store, device_id).await?;
    *phase.lock().unwrap() = "forgotten cleanup";
    content::delete_forgotten_meeting_rows(conn, group_key, store, device_id).await;
    content::delete_forgotten_client_rows(conn, store, device_id).await;
    Ok(())
}

static LAST_CONTENT_SYNC_ERROR: Mutex<Option<String>> = Mutex::new(None);

/// Remembers why the last `sync_content` failed (and in which phase), or clears it on
/// success. The FFI returns only a bool, so the Mac shell reads this to log the cause.
/// Records the round's outcome in memory (the shell's error line) and on disk (`sync_round`), so a
/// stall can still be read after the system log rolls over (#590). The disk record never fails a round.
fn finish_round(store: &memory::Store, result: &Result<(), SyncEngineError>, phase: &str) {
    record_content_sync_outcome(result, phase);
    let error = result
        .as_ref()
        .err()
        .map(|e| format!("{e} (during {phase})"));
    if let Err(e) = store.record_sync_round(now_unix_ms(), error.as_deref()) {
        eprintln!("[sync] could not record the round: {e}");
    }
}

fn record_content_sync_outcome(result: &Result<(), SyncEngineError>, phase: &str) {
    *LAST_CONTENT_SYNC_ERROR.lock().unwrap() = result
        .as_ref()
        .err()
        .map(|e| format!("{e} (during {phase})"));
}

/// The error recorded by the most recent `sync_content`, `None` if it succeeded.
pub fn last_content_sync_error() -> Option<String> {
    LAST_CONTENT_SYNC_ERROR.lock().unwrap().clone()
}

async fn ensure_schema(conn: &Connection) -> Result<(), SyncEngineError> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS settings_field (
            field_key TEXT PRIMARY KEY,
            ciphertext TEXT NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL,
            is_deleted INTEGER NOT NULL DEFAULT 0
        );",
    )
    .await
    .map_err(|e| SyncEngineError::Query(e.to_string()))?;
    Ok(())
}

/// Most fields in one push INSERT.
const PUSH_FIELDS_PER_INSERT: usize = 100;

/// Pushes the fields named in `keys`, in multi-row compare-and-set upserts: a stored value
/// that is as new or newer stays.
async fn push_fields(
    conn: &Connection,
    group_key: &GroupKey,
    local_fields: &HashMap<String, SettingsField>,
    keys: &[String],
) -> Result<(), SyncEngineError> {
    for chunk in keys.chunks(PUSH_FIELDS_PER_INSERT) {
        let mut values: Vec<libsql::Value> = Vec::with_capacity(chunk.len() * 4);
        let mut placeholders = Vec::with_capacity(chunk.len());
        for (i, field_key) in chunk.iter().enumerate() {
            let Some(local_field) = local_fields.get(field_key) else { continue };
            let ciphertext_base64 = encrypt_field(group_key, field_key, local_field)?;
            let p = i * 4;
            placeholders.push(format!("(?{}, ?{}, ?{}, ?{})", p + 1, p + 2, p + 3, p + 4));
            values.extend([
                libsql::Value::Text(field_key.clone()),
                libsql::Value::Text(ciphertext_base64),
                libsql::Value::Integer(local_field.updated_at_unix_ms),
                libsql::Value::Integer(local_field.is_deleted as i64),
            ]);
        }
        if placeholders.len() != chunk.len() {
            // Every key comes from `local_fields`; numbering above assumes none was skipped.
            return Err(SyncEngineError::Query("push key missing from local fields".into()));
        }
        conn.execute(
            &format!(
                "INSERT INTO settings_field (field_key, ciphertext, updated_at_unix_ms, is_deleted)
                 VALUES {}
                 ON CONFLICT(field_key) DO UPDATE SET
                    ciphertext = excluded.ciphertext,
                    updated_at_unix_ms = excluded.updated_at_unix_ms,
                    is_deleted = excluded.is_deleted
                 WHERE excluded.updated_at_unix_ms > settings_field.updated_at_unix_ms",
                placeholders.join(", ")
            ),
            libsql::params::Params::Positional(values),
        )
        .await
        .map_err(|e| SyncEngineError::Query(e.to_string()))?;
    }
    Ok(())
}

/// One read of the relay against `local_fields`: the rows newer than this device's copy, decrypted
/// (the delta to apply), and the local fields to push (missing on the relay, or older there). Only
/// the newer rows' ciphertexts come back; for the rest, the key and timestamp.
async fn pull_delta(
    conn: &Connection,
    group_key: &GroupKey,
    local_fields: &HashMap<String, SettingsField>,
) -> Result<(HashMap<String, SettingsField>, Vec<String>), SyncEngineError> {
    let local_ts: serde_json::Map<String, serde_json::Value> = local_fields
        .iter()
        .map(|(k, f)| (k.clone(), serde_json::Value::from(f.updated_at_unix_ms)))
        .collect();
    let local_ts = serde_json::Value::Object(local_ts).to_string();
    let mut rows = conn
        .query(
            "SELECT s.field_key, \
                    CASE WHEN s.updated_at_unix_ms > COALESCE(l.value, 0) THEN s.ciphertext END, \
                    s.updated_at_unix_ms, s.is_deleted \
             FROM settings_field s LEFT JOIN json_each(?1) l ON l.key = s.field_key",
            params![local_ts],
        )
        .await
        .map_err(|e| SyncEngineError::Query(e.to_string()))?;

    let now_ms = now_unix_ms();
    let mut delta = HashMap::new();
    let mut remote_ts: HashMap<String, i64> = HashMap::new();
    while let Some(row) = rows
        .next()
        .await
        .map_err(|e| SyncEngineError::Query(e.to_string()))?
    {
        let field_key: String = row
            .get(0)
            .map_err(|e| SyncEngineError::Query(e.to_string()))?;
        let ciphertext_base64: Option<String> = row
            .get(1)
            .map_err(|e| SyncEngineError::Query(e.to_string()))?;
        let updated_at_unix_ms: i64 = row
            .get(2)
            .map_err(|e| SyncEngineError::Query(e.to_string()))?;
        let is_deleted_int: i64 = row
            .get(3)
            .map_err(|e| SyncEngineError::Query(e.to_string()))?;
        let is_deleted = is_deleted_int != 0;
        remote_ts.insert(field_key.clone(), updated_at_unix_ms);

        let local_ts = local_fields
            .get(&field_key)
            .map(|f| f.updated_at_unix_ms)
            .unwrap_or(0);
        let Some(ciphertext_base64) = ciphertext_base64 else { continue };
        if updated_at_unix_ms <= local_ts {
            continue;
        }
        // A row whose timestamp is implausibly far in the future can
        // never legitimately lose a last-writer-wins comparison again —
        // reject it outright rather than letting it permanently "pin" a
        // field. This is a policy bound on plaintext metadata, not proof
        // of tampering by itself (a real device could have a
        // badly-skewed clock) — the AEAD check below is what actually
        // proves authenticity; this is defense in depth.
        if updated_at_unix_ms > now_ms + MAX_FUTURE_SKEW_MS {
            continue;
        }
        // Always attempt decryption, even for a tombstone (is_deleted)
        // row — this is what actually proves whoever wrote this exact
        // (field_key, updated_at_unix_ms, is_deleted) tuple held the
        // group key. A forged or corrupted row fails here and is
        // skipped entirely rather than being silently trusted; one bad
        // row must never abort the whole sync for every other field
        // (a future schema-version bump or a group-key rotation on
        // device revocation would otherwise permanently brick sync for
        // devices that can no longer decrypt an old row).
        let value = match decrypt_field(
            group_key,
            &field_key,
            updated_at_unix_ms,
            is_deleted,
            &ciphertext_base64,
        ) {
            Ok(plaintext) => plaintext,
            Err(_) => continue,
        };
        delta.insert(
            field_key,
            SettingsField {
                value,
                updated_at_unix_ms,
                is_deleted,
            },
        );
    }
    // Sorted, so a push's statements are the same for the same fields.
    let mut to_push: Vec<String> = local_fields
        .iter()
        .filter(|(k, f)| remote_ts.get(*k).is_none_or(|ts| *ts < f.updated_at_unix_ms))
        .map(|(k, _)| k.clone())
        .collect();
    to_push.sort();
    Ok((delta, to_push))
}

/// Canonical, unambiguous AAD binding a field's ciphertext to its own
/// field_key, updated_at_unix_ms, and is_deleted flag — not just
/// field_key alone. Without this, someone with only Turso write access
/// (no group key) could take an otherwise-authentic ciphertext and flip
/// its stored is_deleted flag or replace its stored updated_at_unix_ms,
/// and AEAD verification would still pass (a Critical finding from this
/// task's review). Length-prefixes field_key (4-byte big-endian length +
/// UTF-8 bytes) before the fixed-width timestamp/flag fields so no byte
/// sequence has two different (field_key, updated_at_unix_ms, is_deleted)
/// decompositions.
fn field_aad(field_key: &str, updated_at_unix_ms: i64, is_deleted: bool) -> Vec<u8> {
    let key_bytes = field_key.as_bytes();
    let mut aad = Vec::with_capacity(4 + key_bytes.len() + 8 + 1);
    aad.extend_from_slice(&(key_bytes.len() as u32).to_be_bytes());
    aad.extend_from_slice(key_bytes);
    aad.extend_from_slice(&updated_at_unix_ms.to_be_bytes());
    aad.push(is_deleted as u8);
    aad
}

/// A tombstone's ciphertext encrypts an empty payload — the field_key,
/// timestamp, and delete flag all authenticate it (via AAD) but no value
/// is ever encoded, so a tombstone push never contains the key material
/// it's deleting.
fn encrypt_field(
    group_key: &GroupKey,
    field_key: &str,
    field: &SettingsField,
) -> Result<String, SyncEngineError> {
    let plaintext: &[u8] = if field.is_deleted {
        &[]
    } else {
        field.value.as_bytes()
    };
    let aad = field_aad(field_key, field.updated_at_unix_ms, field.is_deleted);
    let ciphertext = sync::encrypt_payload(group_key, plaintext, &aad);
    Ok(STANDARD.encode(ciphertext))
}

fn decrypt_field(
    group_key: &GroupKey,
    field_key: &str,
    updated_at_unix_ms: i64,
    is_deleted: bool,
    ciphertext_base64: &str,
) -> Result<String, SyncEngineError> {
    let ciphertext = STANDARD
        .decode(ciphertext_base64)
        .map_err(|_| SyncEngineError::Crypto)?;
    let aad = field_aad(field_key, updated_at_unix_ms, is_deleted);
    let plaintext =
        sync::decrypt_payload(group_key, &ciphertext, &aad).map_err(|_| SyncEngineError::Crypto)?;
    String::from_utf8(plaintext).map_err(|_| SyncEngineError::Crypto)
}

#[cfg(test)]
mod tests {
    #[test]
    fn every_round_is_recorded_on_disk_with_its_phase() {
        let store = memory::Store::open_in_memory().unwrap();
        finish_round(&store, &Ok(()), "forgotten cleanup");
        finish_round(
            &store,
            &Err(SyncEngineError::Query("timed out".into())),
            "pull",
        );
        let rounds = store.recent_sync_rounds(5).unwrap();
        assert_eq!(rounds.len(), 2);
        assert!(
            rounds[0]
                .error
                .as_deref()
                .unwrap()
                .ends_with("(during pull)"),
            "{:?}",
            rounds[0].error
        );
        assert_eq!(rounds[1].error, None);
    }

    use super::*;
    use std::collections::HashMap;

    #[test]
    fn content_sync_outcome_records_error_with_phase_and_clears_on_success() {
        let failed: Result<(), SyncEngineError> = Err(SyncEngineError::Connection(
            "content sync timed out after 30s".into(),
        ));
        record_content_sync_outcome(&failed, "pull");
        let msg = last_content_sync_error().expect("error recorded");
        assert!(msg.contains("timed out after 30s"), "{msg}");
        assert!(msg.contains("during pull"), "{msg}");

        record_content_sync_outcome(&Ok(()), "outbox");
        assert_eq!(last_content_sync_error(), None);
    }

    #[tokio::test]
    async fn pull_only_schema_failure_is_attributed_to_the_schema_phase() {
        let dir = tempfile::tempdir().unwrap();
        let conn = local_connection(&dir.path().join("shared.db")).await;
        // A view named `sync_row` makes CREATE TABLE IF NOT EXISTS a no-op but the
        // following CREATE INDEX fail, so the schema step errors.
        conn.execute_batch("CREATE VIEW sync_row AS SELECT 1 AS x;")
            .await
            .unwrap();
        let store = memory::Store::open_in_memory().unwrap();
        let phase = Mutex::new("connect");
        let result = pull_only_phased(
            &conn,
            &GroupKey::generate(),
            &store,
            "dev-b",
            &PullOptions::default(),
            &phase,
        )
        .await;
        assert!(result.is_err());
        // Not LAST_CONTENT_SYNC_ERROR: that static is shared with other parallel tests.
        assert_eq!(*phase.lock().unwrap(), "schema");
    }

    async fn local_connection(path: &std::path::Path) -> Connection {
        let db = Builder::new_local(path).build().await.unwrap();
        db.connect().unwrap()
    }

    fn field(value: &str, updated_at_unix_ms: i64) -> SettingsField {
        SettingsField {
            value: value.to_string(),
            updated_at_unix_ms,
            is_deleted: false,
        }
    }

    /// `sync_settings`/`sync_content` are called from Swift's single serial
    /// `CoreMemoryStore.accessQueue`, so a hung Turso call used to block every local
    /// read/write in the app forever (the bug `with_timeout` fixes). `std::future::pending()`
    /// never resolves — the same shape as a real network call that never gets a response —
    /// so this proves `with_timeout` actually bounds the wait rather than just documenting
    /// intent to. A short duration keeps this fast; the real callers use `SYNC_TIMEOUT` (30s).
    #[tokio::test]
    async fn with_timeout_returns_an_error_instead_of_hanging_forever() {
        let result: Result<(), SyncEngineError> = with_timeout(
            Duration::from_millis(50),
            "test sync",
            std::future::pending(),
        )
        .await;

        match result {
            Err(SyncEngineError::Connection(msg)) => {
                assert!(
                    msg.contains("test sync"),
                    "error should name which sync timed out: {msg}"
                );
                assert!(
                    msg.contains("timed out"),
                    "error should say it timed out: {msg}"
                );
            }
            other => panic!("expected a Connection timeout error, got {other:?}"),
        }
    }

    /// A future that resolves well within the deadline must not be affected by
    /// `with_timeout` at all — it should return the real result, not a spurious timeout.
    #[tokio::test]
    async fn with_timeout_passes_through_a_fast_success() {
        let result: Result<i32, SyncEngineError> =
            with_timeout(Duration::from_secs(30), "test sync", async { Ok(42) }).await;
        assert_eq!(result.unwrap(), 42);
    }

    /// Perf review item 9: a round pushes only the fields the relay lacks or holds older, so an
    /// idle device sends none, and a field the relay lost goes back up on the next round.
    #[tokio::test]
    async fn a_round_pushes_only_what_the_relay_lacks_or_holds_older() {
        let dir = tempfile::tempdir().unwrap();
        let conn = local_connection(&dir.path().join("shared.db")).await;
        let group_key = GroupKey::generate();
        let mut fields = HashMap::new();
        fields.insert("a".to_string(), field("1", 1_000));
        fields.insert("b".to_string(), field("2", 1_000));
        fields.insert("c".to_string(), field("3", 1_000));
        sync_settings_with_connection(&conn, &group_key, &fields).await.unwrap();

        let (_, to_push) = pull_delta(&conn, &group_key, &fields).await.unwrap();
        assert!(to_push.is_empty(), "an idle round pushes nothing: {to_push:?}");

        fields.insert("b".to_string(), field("2b", 2_000));
        conn.execute("DELETE FROM settings_field WHERE field_key = 'c'", ()).await.unwrap();
        let (delta, to_push) = pull_delta(&conn, &group_key, &fields).await.unwrap();
        assert!(delta.is_empty());
        assert_eq!(to_push, vec!["b".to_string(), "c".to_string()]);

        sync_settings_with_connection(&conn, &group_key, &fields).await.unwrap();
        let fresh = HashMap::new();
        let (all, _) = pull_delta(&conn, &group_key, &fresh).await.unwrap();
        assert_eq!(all["b"].value, "2b");
        assert_eq!(all["c"].value, "3", "the lost field is back");
        assert_eq!(all.len(), 3);
    }

    /// Many fields go up in more than one INSERT and all arrive.
    #[tokio::test]
    async fn more_fields_than_one_insert_holds_all_arrive() {
        let dir = tempfile::tempdir().unwrap();
        let conn = local_connection(&dir.path().join("shared.db")).await;
        let group_key = GroupKey::generate();
        let fields: HashMap<String, SettingsField> = (0..PUSH_FIELDS_PER_INSERT * 2 + 5)
            .map(|i| (format!("f{i}"), field(&i.to_string(), 1_000 + i as i64)))
            .collect();
        sync_settings_with_connection(&conn, &group_key, &fields).await.unwrap();
        let (all, _) = pull_delta(&conn, &group_key, &HashMap::new()).await.unwrap();
        assert_eq!(all, fields);
    }

    #[tokio::test]
    async fn different_fields_from_two_devices_both_survive() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        // Device A pushes one field.
        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("retention.meetingDays".to_string(), field("30", 1_000));
        let a_result = sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();
        assert!(
            a_result.is_empty(),
            "nothing on the server yet for A to pull"
        );

        // Device B, starting from empty local state, pushes a different field
        // and should pull back A's field in the same round trip.
        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert("routing.localOnlyMode".to_string(), field("true", 2_000));
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        assert_eq!(b_result.len(), 1);
        assert_eq!(b_result["retention.meetingDays"].value, "30");

        // Device A syncs again (still only knows its own field) and should
        // now pull B's field back.
        let a_result_2 = sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();
        assert_eq!(a_result_2.len(), 1);
        assert_eq!(a_result_2["routing.localOnlyMode"].value, "true");
    }

    #[tokio::test]
    async fn same_field_conflict_resolves_to_later_timestamp() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert(
            "routing.preferredProvider".to_string(),
            field("anthropic", 1_000),
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert(
            "routing.preferredProvider".to_string(),
            field("openai", 2_000),
        );
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();
        // B's own value (openai, t=2000) is newer than what was on the server
        // (anthropic, t=1000) — B's push wins, nothing to pull back.
        assert!(b_result.is_empty());

        // A syncs again with its stale local state — the server now has
        // openai at t=2000, newer than A's local t=1000, so A should pull
        // openai.
        let a_result_2 = sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();
        assert_eq!(a_result_2.len(), 1);
        assert_eq!(a_result_2["routing.preferredProvider"].value, "openai");
    }

    #[tokio::test]
    async fn a_stale_push_does_not_overwrite_a_newer_remote_value() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("routing.localOnlyMode".to_string(), field("true", 5_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // B never saw A's change and pushes its own OLDER timestamp for the
        // same field — this must not clobber the server's newer value.
        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert("routing.localOnlyMode".to_string(), field("false", 1_000));
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        // B's push lost (stale); B should pull A's newer value back instead.
        assert_eq!(b_result.len(), 1);
        assert_eq!(b_result["routing.localOnlyMode"].value, "true");
    }

    #[tokio::test]
    async fn tombstone_deletes_a_previously_synced_value() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // A turns the sync toggle off — pushes a tombstone.
        let mut a_fields_deleted = HashMap::new();
        a_fields_deleted.insert(
            "apiKey.anthropic".to_string(),
            SettingsField {
                value: String::new(),
                updated_at_unix_ms: 2_000,
                is_deleted: true,
            },
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields_deleted)
            .await
            .unwrap();

        // B, which only ever saw the original real value, syncs and should
        // receive the tombstone, not the stale real key.
        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        assert_eq!(b_result.len(), 1);
        assert!(b_result["apiKey.anthropic"].is_deleted);
        assert!(b_result["apiKey.anthropic"].value.is_empty());
    }

    #[tokio::test]
    async fn a_stale_undelete_cannot_resurrect_a_tombstoned_value() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // A deletes it at t=3000.
        let mut a_deleted = HashMap::new();
        a_deleted.insert(
            "apiKey.anthropic".to_string(),
            SettingsField {
                value: String::new(),
                updated_at_unix_ms: 3_000,
                is_deleted: true,
            },
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_deleted)
            .await
            .unwrap();

        // B, offline since before the delete, still holds the real value at
        // t=1000 and pushes it again (e.g. its own didSet re-touched it
        // without B knowing about the delete) — this must not win.
        let conn_b = local_connection(&db_path).await;
        let mut b_stale = HashMap::new();
        b_stale.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_stale)
            .await
            .unwrap();

        assert_eq!(b_result.len(), 1);
        assert!(b_result["apiKey.anthropic"].is_deleted);
    }

    #[tokio::test]
    async fn pull_delta_is_empty_when_local_state_is_already_current() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn = local_connection(&db_path).await;
        let mut fields = HashMap::new();
        fields.insert("retention.captureItemDays".to_string(), field("14", 1_000));
        sync_settings_with_connection(&conn, &group_key, &fields)
            .await
            .unwrap();

        // Same connection, same local state, no changes — syncing again
        // should push nothing new and pull nothing new.
        let result = sync_settings_with_connection(&conn, &group_key, &fields)
            .await
            .unwrap();
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn wrong_group_key_fails_to_decrypt_a_pulled_field() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();
        let wrong_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("routing.localOnlyMode".to_string(), field("true", 1_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        let conn_b = local_connection(&db_path).await;
        // A real row exists remotely, but B has the wrong group key — the
        // row fails AEAD verification and is silently skipped rather than
        // erroring the whole sync (a single bad/foreign-keyed row must
        // never brick every other field).
        let result = sync_settings_with_connection(&conn_b, &wrong_key, &HashMap::new())
            .await
            .unwrap();
        assert!(result.is_empty());
    }

    #[tokio::test]
    async fn forged_tombstone_without_the_group_key_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // An attacker with Turso write access but no group key forges a
        // tombstone directly via raw SQL — no encrypt_field call, no AAD,
        // just garbage ciphertext.
        conn_a.execute(
            "UPDATE settings_field SET ciphertext = ?1, updated_at_unix_ms = ?2, is_deleted = 1 WHERE field_key = ?3",
            params!["not-real-ciphertext", 2_000_i64, "apiKey.anthropic"],
        ).await.unwrap();

        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert(
            "apiKey.anthropic".to_string(),
            field("sk-ant-real-key", 1_000),
        );
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        // The forged tombstone must fail AEAD verification and be skipped
        // entirely — B's real, still-valid local key must not be deleted.
        assert!(b_result.is_empty());
    }

    #[tokio::test]
    async fn replaying_an_old_ciphertext_with_a_forged_newer_timestamp_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("routing.localOnlyMode".to_string(), field("false", 1_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();
        let old_ciphertext: String = {
            let mut rows = conn_a.query("SELECT ciphertext FROM settings_field WHERE field_key = 'routing.localOnlyMode'", ()).await.unwrap();
            let row = rows.next().await.unwrap().unwrap();
            row.get(0).unwrap()
        };

        // The user changes the real value.
        let mut a_fields_2 = HashMap::new();
        a_fields_2.insert("routing.localOnlyMode".to_string(), field("true", 5_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields_2)
            .await
            .unwrap();

        // An attacker with Turso write access (no group key) restores the
        // OLD ciphertext under a forged, far-newer timestamp — the
        // ciphertext itself is genuinely authentic (someone with the group
        // key really did produce it), just not for this timestamp.
        conn_a.execute(
            "UPDATE settings_field SET ciphertext = ?1, updated_at_unix_ms = ?2 WHERE field_key = ?3",
            params![old_ciphertext.as_str(), 9_000_i64, "routing.localOnlyMode"],
        ).await.unwrap();

        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert("routing.localOnlyMode".to_string(), field("true", 5_000));
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        // The AAD binds updated_at_unix_ms, so replaying the old ciphertext
        // under a different timestamp fails AEAD verification — the
        // rollback must not take effect.
        assert!(b_result.is_empty());
    }

    #[tokio::test]
    async fn flipping_is_deleted_on_an_authentic_ciphertext_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("apiKey.openai".to_string(), field("sk-real-key", 1_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // An attacker flips is_deleted on the row without touching its
        // (genuinely authentic) ciphertext or timestamp.
        conn_a.execute(
            "UPDATE settings_field SET is_deleted = 1, updated_at_unix_ms = 2000 WHERE field_key = 'apiKey.openai'",
            (),
        ).await.unwrap();

        let conn_b = local_connection(&db_path).await;
        let mut b_fields = HashMap::new();
        b_fields.insert("apiKey.openai".to_string(), field("sk-real-key", 1_000));
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &b_fields)
            .await
            .unwrap();

        // The AAD binds is_deleted too, so flipping it without re-encrypting
        // fails AEAD verification.
        assert!(b_result.is_empty());
    }

    #[tokio::test]
    async fn flipping_only_is_deleted_without_touching_the_timestamp_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        a_fields.insert("apiKey.openai".to_string(), field("sk-real-key", 1_000));
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        // Flip ONLY is_deleted. Ciphertext and timestamp are left exactly as the
        // authentic writer produced them, so the is_deleted byte in the AAD is the
        // only thing that can reject this.
        conn_a
            .execute(
                "UPDATE settings_field SET is_deleted = 1 WHERE field_key = 'apiKey.openai'",
                (),
            )
            .await
            .unwrap();

        // B has no local state, so local_ts = 0 and the unchanged t=1000 row is
        // still newer than what B has — it reaches the AEAD check.
        let conn_b = local_connection(&db_path).await;
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &HashMap::new())
            .await
            .unwrap();

        assert!(b_result.is_empty());
    }

    /// libsql accepts our rustls 0.23 connector, with both the OS and the bundled
    /// roots (`build` and `connect` are offline, so no network is touched).
    #[tokio::test]
    async fn libsql_accepts_the_rustls_connector() {
        let bundled = tls::HttpsConnector::new(tls::client_config(tls::webpki_root_store()));
        Builder::new_remote("https://example.invalid".to_string(), "token".to_string())
            .connector(bundled)
            .build()
            .await
            .expect("libsql must accept the bundled-roots connector");
        let db = Builder::new_remote("https://example.invalid".to_string(), "token".to_string())
            .connector(tls::https_connector())
            .build()
            .await
            .expect("libsql must accept the default connector");
        db.connect()
            .expect("connect is lazy and must not fail offline");
    }

    /// A client delete's raw calendar id is sealed before connecting, so a round that never reaches the
    /// relay (offline, wrong credentials) still leaves none behind: desktop and pull-only rounds alike.
    /// `remote_connection`'s cache and build counter are process-wide: tests that reach it hold
    /// this, so a parallel test cannot swap the cached connector between two calls.
    static REMOTE_CONNECTION_TESTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn cleanup_targets_are_sealed_even_when_the_relay_is_unreachable() {
        let _serial = REMOTE_CONNECTION_TESTS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        // libsql configures SQLite first in a test process, so it opens before the store does.
        let dir = tempfile::tempdir().unwrap();
        runtime().block_on(async {
            libsql::Builder::new_local(dir.path().join("relay.db"))
                .build()
                .await
                .unwrap();
        });
        let group_key = GroupKey::generate();
        let forget_event = |store: &memory::Store| {
            store
                .upsert_calendar_event_items(&[memory::NewCalendarEventItem {
                    device_id: "device-a".into(),
                    source: "google_calendar".into(),
                    external_id: "kickoff-1@zorblax.com#1700000000".into(),
                    ts_unix_ms: 1_700_000_000_000,
                    title: "Zorblax kickoff".into(),
                    actors: vec![],
                }])
                .unwrap();
            let id = store.export_items_page("calendar_event", 0, 10).unwrap()[0].id;
            store
                .enqueue_client_item_forgotten(
                    memory::ClientItemKind::CalendarEvent,
                    &id.to_string(),
                )
                .unwrap();
            assert!(store
                .client_relay_cleanup(10)
                .unwrap()
                .iter()
                .any(|t| t.0.starts_with("raw:")));
        };
        let no_raw = |store: &memory::Store| {
            for (target, _, _) in store.client_relay_cleanup(10).unwrap() {
                assert!(
                    !target.starts_with("raw:") && !target.contains("zorblax"),
                    "{target}"
                );
            }
        };
        let desktop = memory::Store::open_in_memory().unwrap();
        desktop.set_own_device_id("device-a");
        forget_event(&desktop);
        assert!(
            sync_content("https://127.0.0.1:9", "t", &group_key, &desktop, "device-a").is_err()
        );
        no_raw(&desktop);

        let pull_only = memory::Store::open_in_memory().unwrap();
        pull_only.set_own_device_id("device-a");
        forget_event(&pull_only);
        let options = PullOptions::default();
        assert!(sync_content_pull_only(
            "https://127.0.0.1:9",
            "t",
            &group_key,
            &pull_only,
            "device-a",
            &options
        )
        .is_err());
        no_raw(&pull_only);
    }

    /// `remote_connection`'s whole point is to stop rebuilding the HTTPS
    /// connector (and re-triggering its risky native-cert load) on every
    /// sync tick. `Builder::new_remote(...).build()` doesn't touch the
    /// network — it only sets up a lazy HTTP client — so this runs offline
    /// against a bogus URL/token and checks the connector build count
    /// directly rather than needing a real Turso database.
    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // a current-thread test runtime; the lock only orders tests
    async fn remote_connection_reuses_the_cached_connector_for_the_same_credentials() {
        use std::sync::atomic::Ordering;
        let _serial = REMOTE_CONNECTION_TESTS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        REMOTE_BUILD_COUNT.store(0, Ordering::SeqCst);

        remote_connection("https://example.invalid", "token-a")
            .await
            .unwrap();
        remote_connection("https://example.invalid", "token-a")
            .await
            .unwrap();
        assert_eq!(
            REMOTE_BUILD_COUNT.load(Ordering::SeqCst),
            1,
            "second call with identical url/token must reuse the cached connector, not rebuild"
        );

        remote_connection("https://example.invalid", "token-b")
            .await
            .unwrap();
        assert_eq!(
            REMOTE_BUILD_COUNT.load(Ordering::SeqCst),
            2,
            "a changed token must rebuild the connector"
        );
    }

    #[tokio::test]
    async fn an_implausibly_far_future_timestamp_is_rejected_even_with_valid_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("shared.db");
        let group_key = GroupKey::generate();

        let conn_a = local_connection(&db_path).await;
        let mut a_fields = HashMap::new();
        // A genuinely, correctly encrypted push — just with an absurd
        // far-future timestamp (a badly-skewed clock, or a deliberate
        // attempt to permanently "pin" this field unbeatable).
        a_fields.insert(
            "routing.localOnlyMode".to_string(),
            field("true", 99_999_999_999_999),
        );
        sync_settings_with_connection(&conn_a, &group_key, &a_fields)
            .await
            .unwrap();

        let conn_b = local_connection(&db_path).await;
        let b_result = sync_settings_with_connection(&conn_b, &group_key, &HashMap::new())
            .await
            .unwrap();

        assert!(b_result.is_empty());
    }

    /// Every other test in this file uses `Builder::new_local` (an on-disk
    /// SQLite file, no network). `sync_settings` — the only public function
    /// in this crate, and the only one that calls `Builder::new_remote` — was
    /// never exercised by any automated test, so a real regression slipped
    /// through undetected: an earlier change to this crate's `Cargo.toml`
    /// slimmed `libsql`'s default features to drop a redundant bundled
    /// SQLite, but also silently dropped the `tls` feature libsql's remote
    /// HTTP client needs to open a connection at all. Every local-file test
    /// kept passing; the app crashed on launch the moment it made its first
    /// real (non-local-file) Turso connection, with "The `tls` feature is
    /// disabled, you must provide your own http connector"
    /// (libsql-0.9.30/src/database.rs:783). This test is the only thing in
    /// the suite that would catch that class of regression again.
    ///
    /// Requires a real, disposable Turso database (WHIMBREL_TEST_TURSO_URL/
    /// WHIMBREL_TEST_TURSO_TOKEN) — not run by default. Run with:
    /// `cargo test -p sync-engine -- --ignored`
    // A plain `#[test]`, not `#[tokio::test]` — `sync_settings` is the
    // synchronous, runtime-owning boundary function real callers (Swift via
    // FFI) actually use; calling it from inside a `#[tokio::test]`'s own
    // runtime panics ("Cannot start a runtime from within a runtime"),
    // which isn't the regression this test exists to catch.
    #[test]
    #[ignore = "requires a real Turso database — see doc comment"]
    fn syncs_against_a_real_remote_turso_database() {
        let _serial = REMOTE_CONNECTION_TESTS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let turso_url = std::env::var("WHIMBREL_TEST_TURSO_URL")
            .expect("set WHIMBREL_TEST_TURSO_URL to a real Turso database URL to run this test");
        let turso_token = std::env::var("WHIMBREL_TEST_TURSO_TOKEN")
            .expect("set WHIMBREL_TEST_TURSO_TOKEN to a token for that database to run this test");

        let group_key = GroupKey::generate();
        let field_key = format!("test.remoteConnectionRegression.{}", now_unix_ms());
        let mut fields = HashMap::new();
        fields.insert(
            field_key.clone(),
            field("real-remote-round-trip", now_unix_ms()),
        );

        // If libsql's `tls` feature is ever dropped again, this panics
        // (aborting the process, the same way it aborted the real app)
        // instead of returning an Err — that's the exact failure mode this
        // test exists to catch.
        let result = sync_settings(&turso_url, &turso_token, &group_key, &fields)
            .expect("a real remote sync round trip must succeed");

        assert!(
            !result.contains_key(&field_key),
            "shouldn't pull back the field this same call just pushed"
        );
    }

    /// Mirrors `syncs_against_a_real_remote_turso_database` for content sync — the
    /// only test in the suite that exercises `sync_content`'s real `Builder::new_remote`
    /// path rather than a local-file `libsql` connection. Every other content-sync test
    /// (`content.rs`) uses `Builder::new_local`, so without this test the same class of
    /// regression that once dropped the `tls` feature (see this file's other real-Turso
    /// test) could reappear for content sync specifically and go undetected. Requires a
    /// real, disposable Turso database (WHIMBREL_TEST_TURSO_URL/WHIMBREL_TEST_TURSO_TOKEN)
    /// — not run by default. Run with: `cargo test -p sync-engine -- --ignored`
    #[test]
    #[ignore = "requires a real Turso database — see doc comment"]
    fn syncs_content_against_a_real_remote_turso_database() {
        let _serial = REMOTE_CONNECTION_TESTS
            .lock()
            .unwrap_or_else(|p| p.into_inner());
        let turso_url = std::env::var("WHIMBREL_TEST_TURSO_URL")
            .expect("set WHIMBREL_TEST_TURSO_URL to a real Turso database URL to run this test");
        let turso_token = std::env::var("WHIMBREL_TEST_TURSO_TOKEN")
            .expect("set WHIMBREL_TEST_TURSO_TOKEN to a token for that database to run this test");

        let group_key = GroupKey::generate();
        let device_id = format!("test-device-{}", now_unix_ms());
        let store = memory::Store::open_in_memory().unwrap();
        let meeting_id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: device_id.clone(),
                start_unix_ms: now_unix_ms(),
                end_unix_ms: None,
                title: "Real remote content sync round trip".to_string(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Detected,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store
            .complete_meeting(meeting_id, now_unix_ms(), None)
            .unwrap();

        // If libsql's `tls` feature is ever dropped again, this panics (aborting the
        // process) instead of returning an Err — the same failure mode the settings-sync
        // real-Turso test exists to catch, now covered for content sync too.
        sync_content(&turso_url, &turso_token, &group_key, &store, &device_id)
            .expect("a real remote content sync round trip must succeed");

        assert!(
            store.get_sync_push_cursor().unwrap() > 0,
            "the push cursor must have advanced after a successful push"
        );
    }

    /// The phone's M4.0 round: it has its own unpushed meeting and outbox entry, and a
    /// peer has a row waiting. The round applies the peer row and writes no content: its
    /// only rows are its capability markers at `local_seq` 0.
    #[tokio::test]
    async fn pull_only_never_pushes() {
        let dir = tempfile::tempdir().unwrap();
        let conn = local_connection(&dir.path().join("shared.db")).await;
        let group_key = GroupKey::generate();

        let store = memory::Store::open_in_memory().unwrap();
        store.set_own_device_id("device-a");
        let meeting_id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "device-a".to_string(),
                start_unix_ms: 1000,
                end_unix_ms: None,
                title: "Own Meeting".to_string(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Calendar,
                audio_path: None,
                status: memory::MeetingStatus::Recording,
            })
            .unwrap();
        store.complete_meeting(meeting_id, 2000, None).unwrap();
        let outbox_before = store.list_outbox_operations().unwrap();
        assert!(
            !outbox_before.is_empty(),
            "the test needs a pending outbox entry"
        );

        let peer = memory::Store::open_in_memory().unwrap();
        peer.insert_meeting(&memory::NewMeeting {
            device_id: "device-b".to_string(),
            start_unix_ms: 1000,
            end_unix_ms: None,
            title: "Peer Meeting".to_string(),
            attendees: vec![],
            trigger: memory::MeetingTrigger::Calendar,
            audio_path: None,
            status: memory::MeetingStatus::Recording,
        })
        .map(|id| peer.complete_meeting(id, 2000, None).unwrap())
        .unwrap();
        content::ensure_content_schema(&conn).await.unwrap();
        content::push_content(&conn, &group_key, &peer, "device-b")
            .await
            .unwrap();

        pull_only_with_connection(
            &conn,
            &group_key,
            &store,
            "device-a",
            &PullOptions::default(),
        )
        .await
        .unwrap();

        let mut rows = conn
            .query(
                "SELECT COUNT(*) FROM sync_row WHERE device_id = 'device-a' AND local_seq != 0",
                (),
            )
            .await
            .unwrap();
        let own_rows: i64 = rows.next().await.unwrap().unwrap().get(0).unwrap();
        assert_eq!(own_rows, 0, "pull-only must write no content to the relay");
        assert_eq!(
            store.get_sync_push_cursor().unwrap(),
            0,
            "push cursor untouched"
        );
        assert_eq!(
            store.list_outbox_operations().unwrap(),
            outbox_before,
            "outbox untouched"
        );
        assert!(
            store
                .recent_meetings(10)
                .unwrap()
                .iter()
                .any(|m| m.title == "Peer Meeting"),
            "the peer's row is still pulled"
        );
    }
}

// The guard below must hold whichever test runs first: run this one alone to check it.
#[cfg(test)]
mod libsql_first_tests {
    #[tokio::test]
    async fn a_relay_opens_after_a_store() {
        let _store = memory::Store::open_in_memory().unwrap();
        let dir = tempfile::TempDir::new().unwrap();
        let db = libsql::Builder::new_local(dir.path().join("relay.db"))
            .build()
            .await
            .unwrap();
        db.connect().unwrap();
    }
}

// Linux and macOS test builds. The tests link libsql's bundled SQLite (a dev-dependency) and memory's
// rusqlite-bundled SQLite into one binary. The linker keeps one copy of the sqlite3 symbols
// (on Linux, CI passes --allow-multiple-definition), so rusqlite and libsql share it. libsql's first open
// sets SQLite's threading mode with sqlite3_config, which SQLite refuses (SQLITE_MISUSE) once
// anything has opened a database; memory's rusqlite does that first in nearly every test. Opening
// one libsql database before main puts libsql's setup first, so every later open is fine.
#[cfg(all(test, any(target_os = "linux", target_os = "macos")))]
#[used]
#[cfg_attr(target_os = "linux", link_section = ".init_array")]
#[cfg_attr(target_os = "macos", link_section = "__DATA,__mod_init_func")]
static LIBSQL_FIRST: extern "C" fn() = {
    extern "C" fn init() {
        #[allow(deprecated)]
        let _ = libsql::Database::open_in_memory();
    }
    init
};
