//! The last step of perf review item 35 (`perf-review/areas/capture-item-audit.md`, step 4): the
//! legacy `capture_item` table, its full-text index and the quarantine list go, after every row in
//! it has been checked against its `items` twin.
//!
//! IRREVERSIBLE, and never automatic. Nothing in `Store::open` calls this; the app has to call
//! [`Store::drop_legacy_capture_item`] on purpose. The call refuses unless
//! - the gate of step 3 has been in effect for at least [`MIN_GATE_DAYS`] days (so this can only
//!   run in a release after the one that stopped writing `capture_item`), and
//! - the caller's backup hook succeeded (it runs after the checks, before the first delete).
//!
//! It then deletes the rows that have a verified `items` twin (text, hash, timestamp, device and
//! `local_seq` equal) and leaves every other row where it is:
//! - rows in `capture_item_quarantine` (leftovers of older forgets) are never deleted by this code;
//! - a row whose twin is missing or differs is not deleted either.
//!
//! The tables are dropped only when nothing is left in `capture_item`. While a quarantined or an
//! unverified row remains, the outcome says so (`dropped: false`) and the drop stays blocked; the
//! rows that could go have gone, and a later run (after the person deleted the leftovers) finishes.
//!
//! After a drop, `init_schema` does not create the tables again (the `capture_item_dropped_at` key in
//! `kv_meta`), and every statement that touched them checks whether they exist. The disk space comes
//! back to the file only after a compact (`Store::compact`).

use rusqlite::{params, Connection, OptionalExtension};

use crate::{now_unix_ms, Store};

/// `kv_meta` key: when the tables were dropped (unix ms). Its presence is what stops `init_schema`
/// from creating them again.
pub const DROPPED_KEY: &str = "capture_item_dropped_at";
/// `kv_meta` key of the step 3 gate (`Store::stop_capture_item_writes`).
const GATE_KEY: &str = "capture_item_writes_stopped";
/// How long the gate must have been in effect before a drop is allowed.
pub const MIN_GATE_DAYS: i64 = 7;
const DAY_MS: i64 = 86_400_000;
/// Rows deleted per transaction (each batch runs the FTS and exclusion triggers per row).
const BATCH: usize = 2_000;

/// A `capture_item` row `c` whose `items` row says the same thing.
const VERIFIED: &str = "EXISTS (SELECT 1 FROM items i WHERE i.kind = 'capture' AND i.source_table = 'capture_item' \
     AND i.source_id = c.id AND i.body_text = c.text AND i.hash IS c.hash AND i.ts_unix_ms = c.ts_unix_ms \
     AND i.device_id = c.device_id AND i.local_seq IS c.local_seq)";
const QUARANTINED: &str = "EXISTS (SELECT 1 FROM capture_item_quarantine q WHERE q.capture_item_id = c.id)";

/// Whether the legacy table is still in this database.
pub(crate) fn legacy_table_exists(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'capture_item'",
        [],
        |r| r.get::<_, i64>(0),
    )
    .optional()
    .ok()
    .flatten()
    .is_some()
}

/// Whether [`Store::drop_legacy_capture_item`] has run to the end on this database.
pub(crate) fn was_dropped(conn: &Connection) -> bool {
    conn.query_row("SELECT 1 FROM kv_meta WHERE key = ?1", [DROPPED_KEY], |r| r.get::<_, i64>(0))
        .optional()
        .ok()
        .flatten()
        .is_some()
}

/// What a drop would do, from a read-only look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropReport {
    /// The tables are already gone.
    pub already_dropped: bool,
    /// Rows in `capture_item`.
    pub rows: i64,
    /// Rows with a verified twin: the ones a run deletes.
    pub verified: i64,
    /// Rows with no verified twin that are not quarantined. They stay, and while any remains the tables stay.
    pub unverified: i64,
    /// Rows in the quarantine list (leftovers of older forgets). They stay, and while any remains the tables stay.
    pub quarantined: i64,
    /// When the step 3 gate was first set (unix ms), `None` if it never was.
    pub gate_set_at_ms: Option<i64>,
}

/// Why a run did not start. Nothing was changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropRefusal {
    AlreadyDropped,
    /// New captures are still written to both tables (or the gate was never recorded).
    GateNotInEffect,
    GateTooRecent { days_in_effect: i64, needed: i64 },
    BackupFailed(String),
    Db(String),
}

impl std::fmt::Display for DropRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AlreadyDropped => write!(f, "the legacy capture tables are already dropped"),
            Self::GateNotInEffect => {
                write!(f, "new captures are still written to capture_item: the step 3 gate is not in effect")
            }
            Self::GateTooRecent { days_in_effect, needed } => {
                write!(f, "the step 3 gate has been in effect for {days_in_effect} day(s); {needed} are needed")
            }
            Self::BackupFailed(e) => write!(f, "the backup failed, nothing was changed: {e}"),
            Self::Db(e) => write!(f, "database error: {e}"),
        }
    }
}

impl std::error::Error for DropRefusal {}

impl From<rusqlite::Error> for DropRefusal {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e.to_string())
    }
}

/// What a run did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DropOutcome {
    /// `capture_item` rows deleted (each had a verified twin).
    pub deleted: i64,
    /// The tables are gone. False while `quarantined_left` or `unverified_left` is above zero.
    pub dropped: bool,
    /// Quarantined rows still in `capture_item`: never deleted here; the drop stays blocked until the
    /// person deletes them.
    pub quarantined_left: i64,
    /// Rows still in `capture_item` that are not quarantined and have no verified twin.
    pub unverified_left: i64,
}

impl DropOutcome {
    /// One plain sentence for the person (or the log) about where the migration stands.
    pub fn summary(&self) -> String {
        if self.dropped {
            return format!("Removed {} old capture copies and the old capture tables.", self.deleted);
        }
        let mut blocked = Vec::new();
        if self.quarantined_left > 0 {
            blocked.push(format!(
                "{} leftover capture(s) of older forgets (never deleted by this migration; the tables stay until they are deleted)",
                self.quarantined_left
            ));
        }
        if self.unverified_left > 0 {
            blocked.push(format!(
                "{} capture(s) with no matching copy in items (text, hash, time, device, local_seq)",
                self.unverified_left
            ));
        }
        format!(
            "Removed {} old capture copies. The old capture tables are still there because of {}.",
            self.deleted,
            blocked.join(" and ")
        )
    }
}

impl Store {
    /// A read-only look at what [`Store::drop_legacy_capture_item`] would do and what blocks the drop.
    pub fn capture_item_drop_report(&self) -> rusqlite::Result<DropReport> {
        let gate_set_at_ms = self
            .conn
            .query_row("SELECT value FROM kv_meta WHERE key = ?1", [GATE_KEY], |r| r.get::<_, String>(0))
            .optional()?
            .and_then(|v| v.parse::<i64>().ok());
        if !legacy_table_exists(&self.conn) {
            return Ok(DropReport {
                already_dropped: was_dropped(&self.conn),
                rows: 0,
                verified: 0,
                unverified: 0,
                quarantined: 0,
                gate_set_at_ms,
            });
        }
        let one = |sql: String| -> rusqlite::Result<i64> { self.conn.query_row(&sql, [], |r| r.get(0)) };
        Ok(DropReport {
            already_dropped: false,
            rows: one("SELECT COUNT(*) FROM capture_item".into())?,
            verified: one(format!("SELECT COUNT(*) FROM capture_item c WHERE {VERIFIED}"))?,
            unverified: one(format!("SELECT COUNT(*) FROM capture_item c WHERE NOT ({VERIFIED}) AND NOT {QUARANTINED}"))?,
            quarantined: one(format!("SELECT COUNT(*) FROM capture_item c WHERE {QUARANTINED}"))?,
            gate_set_at_ms,
        })
    }

    /// Deletes every `capture_item` row that has a verified `items` twin and, when nothing is left,
    /// drops `capture_item`, `capture_item_fts` and `capture_item_quarantine`. See the module doc.
    ///
    /// `backup` runs after the gate checks and before the first delete. It must leave a complete backup
    /// the person can restore from and return `Err` if it could not: any `Err` stops the run with nothing
    /// changed. (The app passes the encrypted library backup of `core/backup`; this crate does not know
    /// where backups go, and nothing here calls it on its own.)
    ///
    /// The deletes run in batches, each its own transaction, so another connection's writes are not held
    /// up for long. The drop itself is one transaction that first checks the table is empty. A run cut
    /// short after some batches has deleted only verified-twin rows and can be run again.
    pub fn drop_legacy_capture_item(
        &self,
        backup: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<DropOutcome, DropRefusal> {
        self.drop_legacy_capture_item_at(now_unix_ms(), backup)
    }

    pub(crate) fn drop_legacy_capture_item_at(
        &self,
        now_ms: i64,
        backup: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<DropOutcome, DropRefusal> {
        let report = self.capture_item_drop_report()?;
        if report.already_dropped || !legacy_table_exists(&self.conn) {
            return Err(DropRefusal::AlreadyDropped);
        }
        let Some(gate_at) = report.gate_set_at_ms else {
            return Err(DropRefusal::GateNotInEffect);
        };
        let days = (now_ms - gate_at) / DAY_MS;
        if days < MIN_GATE_DAYS {
            return Err(DropRefusal::GateTooRecent { days_in_effect: days.max(0), needed: MIN_GATE_DAYS });
        }
        backup().map_err(DropRefusal::BackupFailed)?;

        let mut deleted = 0i64;
        loop {
            let n = self.with_write_tx(|| {
                self.conn.execute(
                    &format!(
                        "DELETE FROM capture_item WHERE id IN \
                         (SELECT c.id FROM capture_item c WHERE {VERIFIED} AND NOT {QUARANTINED} LIMIT {BATCH})"
                    ),
                    [],
                )
            })?;
            deleted += n as i64;
            if n < BATCH {
                break;
            }
        }

        // One transaction: what is left, and the drop only if nothing is.
        let (quarantined_left, unverified_left) = self.with_write_tx(|| {
            let quarantined: i64 =
                self.conn.query_row(&format!("SELECT COUNT(*) FROM capture_item c WHERE {QUARANTINED}"), [], |r| r.get(0))?;
            let other: i64 = self.conn.query_row(
                &format!("SELECT COUNT(*) FROM capture_item c WHERE NOT {QUARANTINED}"),
                [],
                |r| r.get(0),
            )?;
            if quarantined == 0 && other == 0 {
                self.conn.execute_batch(
                    "DROP TABLE IF EXISTS capture_item_fts;
                     DROP TABLE IF EXISTS capture_item;
                     DROP TABLE IF EXISTS capture_item_quarantine;",
                )?;
                self.conn.execute(
                    "INSERT INTO kv_meta (key, value) VALUES (?1, ?2) \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                    params![DROPPED_KEY, now_ms.to_string()],
                )?;
            }
            Ok((quarantined, other))
        })?;
        Ok(DropOutcome {
            deleted,
            dropped: quarantined_left == 0 && unverified_left == 0,
            quarantined_left,
            unverified_left,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::tests::FakeEmbedder;
    use crate::{AppliedCaptureItem, NewCaptureItem, SyncableRow};

    const DEV: &str = "dev-a";
    const T0: i64 = 1_000_000_000_000;

    fn item(text: &str, hash: i64) -> NewCaptureItem {
        NewCaptureItem {
            device_id: DEV.into(),
            ts_unix_ms: 1_000 + hash,
            app_bundle_id: "com.test.app".into(),
            window_title: format!("Window {hash}"),
            url: None,
            text: text.into(),
            hash,
            source: "ax".into(),
        }
    }

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    /// The gate has been in effect since `T0`.
    fn gated(s: &Store) {
        s.conn
            .execute("INSERT INTO kv_meta (key, value) VALUES (?1, ?2)", params![GATE_KEY, T0.to_string()])
            .unwrap();
    }

    fn after(days: i64) -> i64 {
        T0 + days * DAY_MS
    }

    fn fill(s: &Store, n: i64) {
        for h in 1..=n {
            s.insert_capture_item(&item(&format!("capture number {h}"), h)).unwrap().unwrap();
        }
    }

    fn no_backup() -> impl FnMut() -> Result<(), String> {
        || panic!("the backup must not run when the migration refuses")
    }

    #[test]
    fn nothing_drops_on_open_or_upgrade() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        {
            let s = crate::test_store::open_with_embedder(&path, Arc::new(FakeEmbedder));
            fill(&s, 3);
            gated(&s);
        }
        // A later build opens it: the gate is old enough, but nothing is dropped or deleted.
        let s = crate::test_store::open_with_embedder(&path, Arc::new(FakeEmbedder));
        assert!(legacy_table_exists(&s.conn));
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item"), 3);
        assert!(!was_dropped(&s.conn));
    }

    #[test]
    fn refuses_until_the_gate_has_been_in_effect() {
        let s = Store::open_in_memory().unwrap();
        fill(&s, 2);
        assert_eq!(s.drop_legacy_capture_item_at(after(30), &mut no_backup()), Err(DropRefusal::GateNotInEffect));
        gated(&s);
        assert_eq!(
            s.drop_legacy_capture_item_at(after(3), &mut no_backup()),
            Err(DropRefusal::GateTooRecent { days_in_effect: 3, needed: MIN_GATE_DAYS })
        );
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item"), 2, "nothing was touched");
    }

    #[test]
    fn a_quarantined_row_is_never_deleted_and_keeps_the_tables() {
        // An old forget removed the items rows and kept the capture_item rows.
        let s = Store::open_in_memory().unwrap();
        fill(&s, 6);
        gated(&s);
        s.conn.execute("DELETE FROM items WHERE source_table = 'capture_item' AND source_id IN (3, 4)", []).unwrap();
        s.repair_missing_capture_twins().unwrap();
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item_quarantine"), 2);
        let report = s.capture_item_drop_report().unwrap();
        assert_eq!((report.rows, report.verified, report.quarantined, report.unverified), (6, 4, 2, 0));

        let out = s.drop_legacy_capture_item_at(after(30), &mut || Ok(())).unwrap();
        assert_eq!(out, DropOutcome { deleted: 4, dropped: false, quarantined_left: 2, unverified_left: 0 });
        assert!(out.summary().contains("leftover"), "{}", out.summary());
        let left: Vec<i64> = {
            let mut st = s.conn.prepare("SELECT id FROM capture_item ORDER BY id").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
        };
        assert_eq!(left, vec![3, 4], "the leftovers stay, every verified row went");
        assert!(legacy_table_exists(&s.conn) && !was_dropped(&s.conn));
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item_quarantine"), 2);

        // The person deletes the leftovers; the next run finishes the job.
        s.conn.execute("DELETE FROM capture_item", []).unwrap();
        let out = s.drop_legacy_capture_item_at(after(31), &mut || Ok(())).unwrap();
        assert_eq!(out, DropOutcome { deleted: 0, dropped: true, quarantined_left: 0, unverified_left: 0 });
        assert!(!legacy_table_exists(&s.conn) && was_dropped(&s.conn));
    }

    #[test]
    fn a_row_whose_twin_differs_is_kept_and_keeps_the_tables() {
        for tamper in [
            "UPDATE items SET body_text = 'changed' WHERE source_table = 'capture_item' AND source_id = 1",
            "UPDATE items SET hash = 99 WHERE source_table = 'capture_item' AND source_id = 1",
            "UPDATE items SET ts_unix_ms = 5 WHERE source_table = 'capture_item' AND source_id = 1",
            "UPDATE items SET device_id = 'other' WHERE source_table = 'capture_item' AND source_id = 1",
            "UPDATE items SET local_seq = 777 WHERE source_table = 'capture_item' AND source_id = 1",
        ] {
            let s = Store::open_in_memory().unwrap();
            fill(&s, 3);
            gated(&s);
            s.conn.execute(tamper, []).unwrap();
            let out = s.drop_legacy_capture_item_at(after(30), &mut || Ok(())).unwrap();
            assert_eq!(out, DropOutcome { deleted: 2, dropped: false, quarantined_left: 0, unverified_left: 1 }, "{tamper}");
            assert_eq!(count(&s, "SELECT count(*) FROM capture_item WHERE id = 1"), 1);
            assert!(legacy_table_exists(&s.conn));
        }
    }

    #[test]
    fn a_failed_backup_changes_nothing() {
        let s = Store::open_in_memory().unwrap();
        fill(&s, 3);
        gated(&s);
        let r = s.drop_legacy_capture_item_at(after(30), &mut || Err("disk full".to_string()));
        assert_eq!(r, Err(DropRefusal::BackupFailed("disk full".into())));
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item"), 3);
        assert!(legacy_table_exists(&s.conn) && !was_dropped(&s.conn));
    }

    #[test]
    fn the_drop_backs_up_first_then_deletes_the_verified_rows_and_removes_the_tables() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        let s = crate::test_store::open_with_embedder(&path, Arc::new(FakeEmbedder));
        fill(&s, 5);
        gated(&s);
        // A capture written after the gate is items only; the drop leaves it alone.
        s.insert_capture_item(&item("written after the gate", 50)).unwrap().unwrap();
        assert_eq!(count(&s, "SELECT count(*) FROM capture_item"), 5);
        let items_before = count(&s, "SELECT count(*) FROM items WHERE kind = 'capture'");
        assert_eq!(items_before, 6);

        let mut ran = 0;
        let mut rows_at_backup = -1;
        let out = s
            .drop_legacy_capture_item_at(after(30), &mut || {
                ran += 1;
                rows_at_backup = s.conn.query_row("SELECT count(*) FROM capture_item", [], |r| r.get(0)).unwrap();
                Ok(())
            })
            .unwrap();
        assert_eq!(out, DropOutcome { deleted: 5, dropped: true, quarantined_left: 0, unverified_left: 0 });
        assert_eq!((ran, rows_at_backup), (1, 5), "the backup ran once, before any delete");
        for t in ["capture_item", "capture_item_fts", "capture_item_quarantine"] {
            assert_eq!(count(&s, &format!("SELECT count(*) FROM sqlite_master WHERE name = '{t}'")), 0, "{t}");
        }
        assert_eq!(
            count(&s, "SELECT count(*) FROM sqlite_master WHERE name LIKE '%capture_item%' AND type IN ('trigger', 'index')"),
            0
        );
        assert_eq!(count(&s, "SELECT count(*) FROM items WHERE kind = 'capture'"), items_before, "items are untouched");
        assert!(was_dropped(&s.conn));
        assert_eq!(s.drop_legacy_capture_item_at(after(31), &mut no_backup()), Err(DropRefusal::AlreadyDropped));
        drop(s);

        // The next launch does not bring the tables back, and the store works without them.
        let s = crate::test_store::open_with_embedder(&path, Arc::new(FakeEmbedder));
        assert!(!legacy_table_exists(&s.conn));
        assert_eq!(s.search_keyword("capture number", 10).unwrap().len(), 5);
        let id = s.insert_capture_item(&item("a new capture", 60)).unwrap().unwrap();
        assert!(s.client_item_exists(None, &format!("i:{id}")).unwrap());
        assert!(s.client_item_exists(None, "1").unwrap(), "an old id still resolves through its items twin");
        let legacy_rows = s.unpushed_rows(DEV, 0).unwrap();
        assert_eq!(legacy_rows.iter().filter(|r| matches!(r, SyncableRow::CaptureItem { .. })).count(), 7);
        s.apply_synced_capture_item(
            "dev-peer",
            3,
            &AppliedCaptureItem {
                ts_unix_ms: 9_000,
                app_bundle_id: "com.peer".into(),
                window_title: "W".into(),
                url: None,
                text: "from a peer after the drop".into(),
                hash: 70,
                source: None,
            },
        )
        .unwrap();
        let hits = s.name_hits(&["capture".to_string()], &|t: &str| t.contains("capture")).unwrap();
        assert!(!hits.hits.is_empty());
        s.redact_stored_secrets_batch(100).unwrap();
        s.finish_client_delete().unwrap();
        assert!(s.fts_pages_naming("capture").is_ok());
        assert_eq!(s.repair_missing_capture_twins().unwrap(), 0);
        let policy = crate::RetentionPolicy { capture_item_days: Some(1), meeting_days: None, conversation_days: None };
        assert_eq!(s.retention_preview(&policy, T0).unwrap().capture_items, 8);
        assert!(s.delete_by_app("com.test.app").is_ok());
        assert_eq!(s.apply_retention(&policy, T0).unwrap().capture_items_deleted, 1);
    }
}
