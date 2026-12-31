//! Transactional outbox — shadow mode (docs/adr/0001-core-execution-boundary-and-transactional-outbox.md).
//!
//! Adapted from docs/refactor-package/snippets/transactional_outbox.rs. The caller
//! performs the domain mutation and `enqueue_outbox_tx` in the SAME SQLite transaction
//! (`Connection::unchecked_transaction`, matching every other multi-statement write in
//! this crate — see `run_episode_segment_job` for precedent). A crash therefore yields
//! either neither change, or a local change with a replay-safe outgoing operation.
//!
//! This module does not send anything over the network and nothing currently reads
//! `sync_outbox` outside its own tests — see the ADR for why this is deliberate.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

const OUTBOX_PENDING: &str = "pending";
const OUTBOX_LEASED: &str = "leased";
const OUTBOX_DELIVERED: &str = "delivered";
const OUTBOX_BLOCKED: &str = "blocked";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutboxOperationKind {
    Upsert,
    Tombstone,
}

impl OutboxOperationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Upsert => "upsert",
            Self::Tombstone => "tombstone",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOutboxOperation {
    /// Existing Whimbrel logical source identity, so a future dispatcher can still use
    /// `content_row_aad(device_id, local_seq, row_type)` exactly as `sync-engine` does
    /// today for the legacy path.
    pub device_id: String,
    pub local_seq: i64,
    pub row_type: String,
    pub aggregate_type: String,
    pub aggregate_id: String,
    pub operation_kind: OutboxOperationKind,
    /// Canonical JSON snapshot. Encrypt only at the transport boundary, exactly as
    /// `sync-engine::content::encode_row` does today; never log this plaintext.
    pub payload_json: String,
    pub connector: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaimedOutboxOperation {
    pub operation_id: String,
    pub device_id: String,
    pub local_seq: i64,
    pub row_type: String,
    pub aggregate_type: String,
    pub aggregate_id: String,
    pub operation_kind: OutboxOperationKind,
    pub payload_json: String,
    pub connector: String,
    pub attempts: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryFailureClass {
    Retryable,
    NeedsAuthentication,
    PermanentValidation,
}

/// A random 128-bit id, hex-encoded. Deliberately not the `uuid` crate: this crate
/// already depends on `rand`/`hex` (see Cargo.toml's MCP-token-generation comment), and
/// a fresh dependency isn't warranted for "unique opaque string."
fn new_operation_id() -> String {
    let bytes: [u8; 16] = rand::random();
    hex::encode(bytes)
}

pub(crate) fn ensure_sync_outbox_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_outbox (
            operation_id TEXT PRIMARY KEY NOT NULL,
            device_id TEXT NOT NULL,
            local_seq INTEGER NOT NULL,
            row_type TEXT NOT NULL,
            aggregate_type TEXT NOT NULL,
            aggregate_id TEXT NOT NULL,
            operation_kind TEXT NOT NULL CHECK(operation_kind IN ('upsert','tombstone')),
            payload_json TEXT NOT NULL,
            connector TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('pending','leased','delivered','blocked')),
            attempts INTEGER NOT NULL DEFAULT 0,
            next_attempt_at_unix_ms INTEGER NOT NULL,
            lease_owner TEXT,
            lease_expires_at_unix_ms INTEGER,
            delivered_at_unix_ms INTEGER,
            remote_receipt TEXT,
            last_error_code TEXT,
            last_error_message TEXT,
            created_at_unix_ms INTEGER NOT NULL,
            updated_at_unix_ms INTEGER NOT NULL,
            UNIQUE(device_id, local_seq, row_type)
         );
         CREATE INDEX IF NOT EXISTS idx_sync_outbox_dispatch
           ON sync_outbox(connector, state, next_attempt_at_unix_ms, created_at_unix_ms);
         CREATE INDEX IF NOT EXISTS idx_sync_outbox_lease
           ON sync_outbox(state, lease_expires_at_unix_ms);
         CREATE INDEX IF NOT EXISTS idx_sync_outbox_aggregate
           ON sync_outbox(row_type, aggregate_id);
         CREATE TABLE IF NOT EXISTS sync_round (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            at_unix_ms INTEGER NOT NULL,
            error TEXT,
            outbox_pending INTEGER NOT NULL
         );",
    )
}

/// How many sync rounds `sync_round` keeps: the newest few hundred show whether rounds run and where
/// they stop, and cost nothing on disk.
const SYNC_ROUNDS_KEPT: i64 = 500;

/// What waits to be sent: operations not yet delivered (blocked ones wait on a parent, on purpose)
/// and the oldest one's creation time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct OutboxBacklog {
    pub pending: i64,
    pub oldest_unix_ms: Option<i64>,
}

pub fn outbox_backlog(conn: &Connection, connector: &str) -> rusqlite::Result<OutboxBacklog> {
    conn.query_row(
        "SELECT COUNT(*), MIN(created_at_unix_ms) FROM sync_outbox
         WHERE connector = ?1 AND state IN ('pending', 'leased')",
        params![connector],
        |r| Ok(OutboxBacklog { pending: r.get(0)?, oldest_unix_ms: r.get(1)? }),
    )
}

/// One content-sync round as recorded on disk, so a stall can be read after the system log rolls over.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct SyncRound {
    pub at_unix_ms: i64,
    /// `None` for a round that succeeded; else the error and the phase it stopped in.
    pub error: Option<String>,
    pub outbox_pending: i64,
}

/// Records a round with the outbox backlog after it, keeping the newest [`SYNC_ROUNDS_KEPT`].
pub fn record_sync_round(conn: &Connection, connector: &str, at_unix_ms: i64, error: Option<&str>) -> rusqlite::Result<()> {
    let pending = outbox_backlog(conn, connector)?.pending;
    conn.execute(
        "INSERT INTO sync_round (at_unix_ms, error, outbox_pending) VALUES (?1, ?2, ?3)",
        params![at_unix_ms, error, pending],
    )?;
    conn.execute("DELETE FROM sync_round WHERE id <= last_insert_rowid() - ?1", params![SYNC_ROUNDS_KEPT])?;
    Ok(())
}

/// The newest rounds, newest first.
pub fn recent_sync_rounds(conn: &Connection, limit: i64) -> rusqlite::Result<Vec<SyncRound>> {
    let mut st = conn.prepare("SELECT at_unix_ms, error, outbox_pending FROM sync_round ORDER BY id DESC LIMIT ?1")?;
    let rows = st.query_map(params![limit], |r| {
        Ok(SyncRound { at_unix_ms: r.get(0)?, error: r.get(1)?, outbox_pending: r.get(2)? })
    })?;
    rows.collect()
}

static LOCAL_WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// How many outbox operations this process has queued so far (every local write that content
/// sync sends queues one). A shell reads it, without touching the database, to see that
/// something new is waiting to be sent and start a round soon instead of at the next interval.
pub fn local_write_count() -> u64 {
    // A delayed operation (a note's save) counts again when it falls due, so a round starts then.
    let due = DELAYED_DUE.load(std::sync::atomic::Ordering::Relaxed);
    if due != 0 && crate::now_unix_ms() >= due && DELAYED_DUE.swap(0, std::sync::atomic::Ordering::Relaxed) != 0 {
        LOCAL_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    LOCAL_WRITES.load(std::sync::atomic::Ordering::Relaxed)
}

static DELAYED_DUE: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// An operation queued to be sent at `due_unix_ms`: the latest one set wins, so typing puts it off.
pub(crate) fn count_local_write_at(due_unix_ms: i64) {
    if COUNT_PAUSED.with(|c| c.get()) == 0 {
        DELAYED_DUE.store(due_unix_ms, std::sync::atomic::Ordering::Relaxed);
    }
}

thread_local! {
    static COUNT_PAUSED: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// While alive, outbox operations queued on this thread are not counted by [`local_write_count`].
/// A sync round holds it: rows applied from other devices must not read as something to send.
pub struct LocalWriteCountPaused(());

impl LocalWriteCountPaused {
    pub fn new() -> Self {
        COUNT_PAUSED.with(|c| c.set(c.get() + 1));
        LocalWriteCountPaused(())
    }
}

impl Default for LocalWriteCountPaused {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LocalWriteCountPaused {
    fn drop(&mut self) {
        COUNT_PAUSED.with(|c| c.set(c.get().saturating_sub(1)));
    }
}

fn count_local_write() {
    if COUNT_PAUSED.with(|c| c.get()) == 0 {
        LOCAL_WRITES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Must be called inside the caller's mutation transaction — never a standalone commit.
pub(crate) fn enqueue_outbox_tx(
    tx: &Transaction<'_>,
    operation: NewOutboxOperation,
    now_unix_ms: i64,
) -> rusqlite::Result<String> {
    let operation_id = new_operation_id();
    count_local_write();
    tx.execute(
        "INSERT INTO sync_outbox (
             operation_id, device_id, local_seq, row_type, aggregate_type, aggregate_id,
             operation_kind, payload_json, connector, state, attempts, next_attempt_at_unix_ms,
             created_at_unix_ms, updated_at_unix_ms
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, ?11, ?11, ?11)",
        params![
            operation_id,
            operation.device_id,
            operation.local_seq,
            operation.row_type,
            operation.aggregate_type,
            operation.aggregate_id,
            operation.operation_kind.as_str(),
            operation.payload_json,
            operation.connector,
            OUTBOX_PENDING,
            now_unix_ms,
        ],
    )?;
    Ok(operation_id)
}

/// Claims a bounded ordered batch. `UPDATE ... RETURNING` is atomic at the SQLite level;
/// only one caller can obtain a live lease for each operation at a time. Expired leases
/// become eligible for recovery, but remote delivery stays idempotent because the
/// transport is expected to use `operation_id` as its idempotency key (SYNC-107).
pub fn claim_due_outbox_batch(
    conn: &Connection,
    connector: &str,
    worker_id: &str,
    now_unix_ms: i64,
    lease_until_unix_ms: i64,
    limit: i64,
) -> rusqlite::Result<Vec<ClaimedOutboxOperation>> {
    claim_due_outbox_batch_except(
        conn,
        connector,
        worker_id,
        now_unix_ms,
        lease_until_unix_ms,
        limit,
        &[],
    )
}

/// `claim_due_outbox_batch` that leaves ops of the `held` row types unclaimed and untouched
/// (a gate the dispatcher knows is closed), so they never take a place in the batch.
pub fn claim_due_outbox_batch_except(
    conn: &Connection,
    connector: &str,
    worker_id: &str,
    now_unix_ms: i64,
    lease_until_unix_ms: i64,
    limit: i64,
    held: &[&str],
) -> rusqlite::Result<Vec<ClaimedOutboxOperation>> {
    let held = serde_json::to_string(held).map_err(crate::json_to_sql_error)?;
    let mut statement = conn.prepare(
        "WITH due AS (
            SELECT operation_id
            FROM sync_outbox
            WHERE connector = ?1
              AND state IN ('pending', 'leased')
              AND next_attempt_at_unix_ms <= ?2
              AND (state = 'pending' OR lease_expires_at_unix_ms <= ?2)
              AND row_type NOT IN (SELECT value FROM json_each(?7))
            -- A forget goes first: behind a backlog it would wait hours while the meeting stays on other devices.
            -- So do a client delete's tombstones and seed purge.
            ORDER BY row_type IN ('meeting_forgotten', 'client_item_forgotten', 'topic_seed_purged', 'note_purged') DESC,
                     created_at_unix_ms, local_seq
            LIMIT ?3
         )
         UPDATE sync_outbox
         SET state = ?4,
             attempts = attempts + 1,
             lease_owner = ?5,
             lease_expires_at_unix_ms = ?6,
             updated_at_unix_ms = ?2
         WHERE operation_id IN due
         RETURNING operation_id, device_id, local_seq, row_type, aggregate_type,
                   aggregate_id, operation_kind, payload_json, connector, attempts",
    )?;

    let rows = statement
        .query_map(
            params![
                connector,
                now_unix_ms,
                limit,
                OUTBOX_LEASED,
                worker_id,
                lease_until_unix_ms,
                held,
            ],
            |row| {
                let operation_kind = match row.get::<_, String>(6)?.as_str() {
                    "upsert" => OutboxOperationKind::Upsert,
                    "tombstone" => OutboxOperationKind::Tombstone,
                    other => {
                        return Err(rusqlite::Error::InvalidColumnType(
                            6,
                            other.to_owned(),
                            rusqlite::types::Type::Text,
                        ))
                    }
                };
                Ok(ClaimedOutboxOperation {
                    operation_id: row.get(0)?,
                    device_id: row.get(1)?,
                    local_seq: row.get(2)?,
                    row_type: row.get(3)?,
                    aggregate_type: row.get(4)?,
                    aggregate_id: row.get(5)?,
                    operation_kind,
                    payload_json: row.get(7)?,
                    connector: row.get(8)?,
                    attempts: row.get(9)?,
                })
            },
        )?
        .collect();
    rows
}

/// Acknowledge only the exact worker lease. If the process crashed after the remote
/// accepted the operation but before this local update, a later worker resends the same
/// `operation_id`; the transport must return the original receipt instead of applying the
/// domain effect twice (SYNC-101).
pub fn acknowledge_outbox_operation(
    conn: &Connection,
    operation_id: &str,
    worker_id: &str,
    remote_receipt: &str,
    now_unix_ms: i64,
) -> rusqlite::Result<bool> {
    let affected = conn.execute(
        "UPDATE sync_outbox
         SET state = ?1,
             delivered_at_unix_ms = ?2,
             remote_receipt = ?3,
             lease_owner = NULL,
             lease_expires_at_unix_ms = NULL,
             last_error_code = NULL,
             last_error_message = NULL,
             updated_at_unix_ms = ?2,
             payload_json = CASE WHEN row_type IN (?7, ?8) THEN '' ELSE payload_json END
         WHERE operation_id = ?4 AND state = ?5 AND lease_owner = ?6",
        params![
            OUTBOX_DELIVERED,
            now_unix_ms,
            remote_receipt,
            operation_id,
            OUTBOX_LEASED,
            worker_id,
            PAYLOAD_DROPPED_ON_DELIVERY[0],
            PAYLOAD_DROPPED_ON_DELIVERY[1],
        ],
    )?;
    Ok(affected == 1)
}

/// Row types whose payload is emptied once delivered (perf review item 36): a meeting and its transcript
/// lines, most of the outbox's size. Every later lookup of a delivered row of these types (a forget, a
/// retention delete, the meeting-row snapshot) goes by `aggregate_id`, never by its payload. Other types
/// keep theirs: a client delete reads a derived row's text, and a topic forget its `topic_key` or
/// `source_key`, to find the relay copy it must delete.
pub const PAYLOAD_DROPPED_ON_DELIVERY: [&str; 2] = [crate::OUTBOX_ROW_TYPE_MEETING, crate::OUTBOX_ROW_TYPE_ITEMS];

/// Empties the payload of delivered rows of [`PAYLOAD_DROPPED_ON_DELIVERY`] that still hold one (delivered
/// before payloads were dropped on delivery). Returns how many were emptied.
pub fn drop_delivered_payloads(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute(
        "UPDATE sync_outbox SET payload_json = '' \
         WHERE row_type IN (?1, ?2) AND state = ?3 AND payload_json <> ''",
        params![PAYLOAD_DROPPED_ON_DELIVERY[0], PAYLOAD_DROPPED_ON_DELIVERY[1], OUTBOX_DELIVERED],
    )
}

/// Do not delete on error. A retryable error releases the row back to pending with a
/// delay; authentication and validation errors become explicit blocked work for
/// source-specific recovery (SYNC-104, SYNC-105).
#[allow(clippy::too_many_arguments)]
pub fn release_outbox_after_failure(
    conn: &Connection,
    operation_id: &str,
    worker_id: &str,
    class: DeliveryFailureClass,
    error_code: &str,
    redacted_message: &str,
    retry_at_unix_ms: Option<i64>,
    now_unix_ms: i64,
) -> rusqlite::Result<bool> {
    let (new_state, next_attempt_at) = match class {
        DeliveryFailureClass::Retryable => {
            (OUTBOX_PENDING, retry_at_unix_ms.unwrap_or(now_unix_ms))
        }
        DeliveryFailureClass::NeedsAuthentication | DeliveryFailureClass::PermanentValidation => {
            (OUTBOX_BLOCKED, i64::MAX)
        }
    };
    let affected = conn.execute(
        "UPDATE sync_outbox
         SET state = ?1,
             next_attempt_at_unix_ms = ?2,
             lease_owner = NULL,
             lease_expires_at_unix_ms = NULL,
             last_error_code = ?3,
             last_error_message = ?4,
             updated_at_unix_ms = ?5
         WHERE operation_id = ?6 AND state = ?7 AND lease_owner = ?8",
        params![
            new_state,
            next_attempt_at,
            error_code,
            redacted_message,
            now_unix_ms,
            operation_id,
            OUTBOX_LEASED,
            worker_id,
        ],
    )?;
    Ok(affected == 1)
}

/// Test/diagnostic seam: read back one row's durable state without exposing the whole
/// row shape as a public API surface yet (no real caller needs more than this today).
pub fn outbox_operation_state(
    conn: &Connection,
    operation_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT state FROM sync_outbox WHERE operation_id = ?1",
        params![operation_id],
        |row| row.get(0),
    )
    .optional()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn setup() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        ensure_sync_outbox_schema(&conn).unwrap();
        conn
    }

    fn sample_op(local_seq: i64) -> NewOutboxOperation {
        NewOutboxOperation {
            device_id: "device-a".to_string(),
            local_seq,
            row_type: "meeting".to_string(),
            aggregate_type: "meeting".to_string(),
            aggregate_id: "42".to_string(),
            operation_kind: OutboxOperationKind::Upsert,
            payload_json: r#"{"id":42,"status":"completed"}"#.to_string(),
            connector: "kestrel_data_plane".to_string(),
        }
    }

    /// SYNC-001/002 shape: failure before commit leaves nothing durable.
    #[test]
    fn enqueue_rolls_back_completely_if_the_transaction_never_commits() {
        let mut conn = setup();
        {
            let tx = conn.transaction().unwrap();
            let id = enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
            assert!(outbox_operation_state(&tx, &id).unwrap().is_some());
            // Dropped without commit == a crash before commit.
        }
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get(0))
            .unwrap();
        assert_eq!(
            count, 0,
            "an uncommitted transaction must leave no outbox row"
        );
    }

    /// SYNC-003: commit succeeds, so the operation is durably pending for a later
    /// dispatcher to reclaim (simulated here by directly reading it back).
    #[test]
    fn a_sync_round_pauses_the_local_write_count_on_its_thread_only() {
        let mut conn = setup();
        let before = local_write_count();
        {
            let _paused = LocalWriteCountPaused::new();
            let tx = conn.transaction().unwrap();
            enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
            tx.commit().unwrap();
            assert!(COUNT_PAUSED.with(|c| c.get()) > 0);
        }
        assert_eq!(COUNT_PAUSED.with(|c| c.get()), 0, "dropping the guard counts again");
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(2), 1001).unwrap();
        tx.commit().unwrap();
        // Other tests enqueue on their own threads at the same time, so only a lower bound holds:
        // the paused enqueue is not in it, the unpaused one is.
        assert!(local_write_count() > before);
        // On another thread the pause is not in force.
        let paused = LocalWriteCountPaused::new();
        let other = std::thread::spawn(|| COUNT_PAUSED.with(|c| c.get())).join().unwrap();
        assert_eq!(other, 0);
        drop(paused);
    }

    #[test]
    fn enqueue_is_durable_once_committed() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        let id = enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();
        assert_eq!(
            outbox_operation_state(&conn, &id).unwrap().as_deref(),
            Some("pending")
        );
    }

    #[test]
    fn claim_leases_only_one_worker_at_a_time() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        let id = enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();

        let claimed =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-1", 2000, 32000, 10)
                .unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].operation_id, id);
        assert_eq!(claimed[0].attempts, 1);

        // SYNC-107: a second worker racing for the same due row gets nothing while the
        // lease is live.
        let second =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-2", 2001, 32001, 10)
                .unwrap();
        assert!(second.is_empty());
    }

    #[test]
    fn a_forget_is_claimed_ahead_of_an_older_backlog() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        for seq in 1..=5 {
            enqueue_outbox_tx(&tx, sample_op(seq), 1000 + seq).unwrap();
        }
        let forget = NewOutboxOperation {
            row_type: "meeting_forgotten".to_string(),
            aggregate_type: "meeting_forgotten".to_string(),
            operation_kind: OutboxOperationKind::Tombstone,
            ..sample_op(6)
        };
        let id = enqueue_outbox_tx(&tx, forget, 9000).unwrap();
        tx.commit().unwrap();

        let claimed =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "w", 10_000, 40_000, 1).unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].operation_id, id);
    }

    #[test]
    fn backlog_counts_undelivered_ops_and_dates_the_oldest() {
        let mut conn = setup();
        assert_eq!(outbox_backlog(&conn, "kestrel_data_plane").unwrap(), OutboxBacklog { pending: 0, oldest_unix_ms: None });
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        enqueue_outbox_tx(&tx, sample_op(2), 2000).unwrap();
        tx.commit().unwrap();
        assert_eq!(outbox_backlog(&conn, "kestrel_data_plane").unwrap(), OutboxBacklog { pending: 2, oldest_unix_ms: Some(1000) });
    }

    #[test]
    fn sync_rounds_are_recorded_newest_first_and_pruned() {
        let conn = setup();
        for i in 0..SYNC_ROUNDS_KEPT + 3 {
            record_sync_round(&conn, "kestrel_data_plane", i, (i % 2 == 1).then_some("timed out (during pull)")).unwrap();
        }
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM sync_round", [], |r| r.get(0)).unwrap();
        assert_eq!(count, SYNC_ROUNDS_KEPT);
        let newest = recent_sync_rounds(&conn, 2).unwrap();
        assert_eq!(newest[0], SyncRound { at_unix_ms: SYNC_ROUNDS_KEPT + 2, error: None, outbox_pending: 0 });
        assert_eq!(newest[1].error.as_deref(), Some("timed out (during pull)"));
    }

    /// SYNC-107 recovery half: an expired lease becomes claimable again by another
    /// worker, and the attempt count increments (evidence a retry actually happened).
    #[test]
    fn expired_lease_is_reclaimed_by_a_different_worker() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();

        let first = claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-1", 2000, 2500, 10)
            .unwrap();
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].attempts, 1);

        // Lease expires at 2500; a claim attempt at 3000 should reclaim it.
        let recovered =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-2", 3000, 3500, 10)
                .unwrap();
        assert_eq!(recovered.len(), 1);
        assert_eq!(recovered[0].operation_id, first[0].operation_id);
        assert_eq!(
            recovered[0].attempts, 2,
            "attempts must increment on reclaim"
        );
    }

    /// SYNC-101: remote accepted, crash before local ack — same operation_id resends,
    /// and only the owning lease's ack call actually marks it delivered (an ack from the
    /// wrong/expired worker id must not silently succeed).
    #[test]
    fn acknowledge_requires_the_exact_current_lease_owner() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();

        let claimed =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-1", 2000, 32000, 10)
                .unwrap();
        let op_id = &claimed[0].operation_id;

        // A stale/foreign worker id must not be able to acknowledge.
        let ok = acknowledge_outbox_operation(&conn, op_id, "worker-imposter", "receipt-1", 3000)
            .unwrap();
        assert!(!ok);
        assert_eq!(
            outbox_operation_state(&conn, op_id).unwrap().as_deref(),
            Some("leased")
        );

        // The real lease owner acknowledges successfully, exactly once.
        let ok = acknowledge_outbox_operation(&conn, op_id, "worker-1", "receipt-1", 3001).unwrap();
        assert!(ok);
        assert_eq!(
            outbox_operation_state(&conn, op_id).unwrap().as_deref(),
            Some("delivered")
        );

        // A resend attempt (simulating "crashed before ack, retried") finds the
        // operation already delivered and out of lease — a second ack call is a no-op,
        // proving there is exactly one durable delivered state, not a second effect.
        let ok = acknowledge_outbox_operation(&conn, op_id, "worker-1", "receipt-1", 3002).unwrap();
        assert!(
            !ok,
            "acknowledging an already-delivered operation must not re-fire"
        );
    }

    /// SYNC-104: a retryable failure returns the row to pending with backoff; it must
    /// become claimable again after its new next_attempt_at, and never silently vanish.
    #[test]
    fn retryable_failure_returns_to_pending_with_backoff() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();

        let claimed =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-1", 2000, 32000, 10)
                .unwrap();
        let op_id = &claimed[0].operation_id;

        let ok = release_outbox_after_failure(
            &conn,
            op_id,
            "worker-1",
            DeliveryFailureClass::Retryable,
            "timeout",
            "request timed out",
            Some(5000),
            2100,
        )
        .unwrap();
        assert!(ok);
        assert_eq!(
            outbox_operation_state(&conn, op_id).unwrap().as_deref(),
            Some("pending")
        );

        // Not yet due.
        let too_early =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-2", 4000, 34000, 10)
                .unwrap();
        assert!(too_early.is_empty());

        // Due now.
        let retried =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-2", 5000, 35000, 10)
                .unwrap();
        assert_eq!(retried.len(), 1);
        assert_eq!(retried[0].attempts, 2);
    }

    /// SYNC-105: an authentication failure blocks the operation (no hot retry loop) and
    /// it never comes due again on its own.
    #[test]
    fn auth_failure_blocks_without_hot_retry() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(1), 1000).unwrap();
        tx.commit().unwrap();

        let claimed =
            claim_due_outbox_batch(&conn, "kestrel_data_plane", "worker-1", 2000, 32000, 10)
                .unwrap();
        let op_id = &claimed[0].operation_id;

        release_outbox_after_failure(
            &conn,
            op_id,
            "worker-1",
            DeliveryFailureClass::NeedsAuthentication,
            "auth_revoked",
            "credential revoked",
            None,
            2100,
        )
        .unwrap();
        assert_eq!(
            outbox_operation_state(&conn, op_id).unwrap().as_deref(),
            Some("blocked")
        );

        let never_claimed = claim_due_outbox_batch(
            &conn,
            "kestrel_data_plane",
            "worker-2",
            999_999_999,
            1_000_000_000,
            10,
        )
        .unwrap();
        assert!(
            never_claimed.is_empty(),
            "a blocked operation must not be claimable again"
        );
    }

    /// SYNC-106: the same operation delivered/returned many times still yields exactly
    /// one durable delivered state — the unique (device_id, local_seq, row_type)
    /// constraint plus idempotent ack (proven above) are what a real dispatcher relies
    /// on; this test proves the constraint side directly.
    #[test]
    fn duplicate_enqueue_for_the_same_local_seq_is_rejected_by_the_unique_constraint() {
        let mut conn = setup();
        let tx = conn.transaction().unwrap();
        enqueue_outbox_tx(&tx, sample_op(7), 1000).unwrap();
        // Same device_id/local_seq/row_type as above -> violates UNIQUE.
        let result = enqueue_outbox_tx(&tx, sample_op(7), 1001);
        assert!(result.is_err());
    }
}
