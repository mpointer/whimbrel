//! Start fresh with this library (backups phase 3, c6): make a new, empty sync copy equal to the
//! local library. Design: docs/superpowers/specs/2026-12-07-backups-c6-start-fresh-design.md.
//!
//! The legacy scan (captures, meetings, transcripts, items) re-sends history once the push cursor is 0
//! and `backup:push_all_authors` is set. The outbox types cannot be re-sent from the outbox (a
//! delivered payload is emptied), so each one is rebuilt from its own table: the three once-per-database
//! backfills are re-armed here, and the other types follow in their own functions.

use crate::Store;

/// The kv keys of the three once-per-database backfills (topics, topic pages, custom routines). A
/// fresh sync copy needs each of them again.
const BACKFILL_KEYS: [&str; 3] = ["topics_sync_backfilled", "topic_page_sync_backfilled", "routine_def_sync_backfilled"];

/// Set while a Start fresh re-push runs: the legacy scan offers every author's rows.
pub const PUSH_ALL_AUTHORS_KEY: &str = "backup:push_all_authors";
/// Set for good by a Start fresh: the new sync copy never held the former self's later numbers.
pub(crate) const STARTED_FRESH_KEY: &str = "backup:started_fresh";
/// The highest row number in the library when the re-push began.
const REPUSH_TOP_KEY: &str = "backup:push_all_authors_top";

impl Store {
    /// First step of a Start fresh: the push cursor goes back to 0, the scan offers every author's
    /// rows, and the topic, topic page and routine definition backfills run again on the next round.
    /// One transaction: either all of it or none.
    pub fn begin_start_fresh_repush(&self) -> rusqlite::Result<()> {
        // The push cursor passes every author's numbers: what this computer writes from now on must be above them all, or
        // the scan would never offer it.
        let top: i64 = self.conn.query_row(
            "SELECT MAX(COALESCE((SELECT MAX(local_seq) FROM items), 0), COALESCE((SELECT MAX(local_seq) FROM meeting), 0), \
             COALESCE((SELECT MAX(local_seq) FROM transcript_segment), 0))",
            [],
            |r| r.get(0),
        )?;
        self.raise_local_seq_floor(top + 1)?;
        self.set_meta(REPUSH_TOP_KEY, &top.to_string())?;
        self.reset_sync_push_cursor()?;
        let tx = self.conn.unchecked_transaction()?;
        tx.execute(
            "INSERT INTO kv_meta (key, value) VALUES (?1, '1') ON CONFLICT(key) DO UPDATE SET value = '1'",
            [PUSH_ALL_AUTHORS_KEY],
        )?;
        tx.execute(
            "INSERT INTO kv_meta (key, value) VALUES (?1, '1') ON CONFLICT(key) DO UPDATE SET value = '1'",
            [STARTED_FRESH_KEY],
        )?;
        for key in BACKFILL_KEYS {
            tx.execute("DELETE FROM kv_meta WHERE key = ?1", [key])?;
        }
        // Every note, link and purge goes again, once the gate is open (`notes::sync`).
        self.reset_notes_sync()?;
        // Topic page snapshots are built and sent by the app's own publisher, which sends a page only
        // when it is due. With no own hash or publish time every page is due on its next run.
        tx.execute("UPDATE topic_page_snapshot SET own_hash = NULL, own_published_at_unix_ms = NULL", [])?;
        tx.commit()
    }

    /// A computer that joins a new sync copy (after another computer's Start fresh): every peer is pulled
    /// again from the start, newest-first gaps cleared. Nothing is deleted. A row it already holds is
    /// applied over itself (rows map to the same local row by author and sequence), so what the new copy
    /// lacks stays here and goes up through the push cursor reset.
    pub fn reset_sync_pull_cursors(&self) -> rusqlite::Result<()> {
        self.conn
            .execute("UPDATE sync_cursor SET last_pulled_seq = 0, gap_lo = NULL, gap_hi = NULL", [])?;
        self.reset_notes_sync()
    }

    /// Whether a Start fresh re-push is still running (the scan offers every author's rows).
    pub fn start_fresh_repush_running(&self) -> rusqlite::Result<bool> {
        Ok(self.get_meta(PUSH_ALL_AUTHORS_KEY)?.is_some())
    }

    /// Ends the re-push once it has all gone up: nothing past the push cursor in the scan and nothing
    /// waiting in the outbox. Call it after each sync round. `true` when it ended or none was running.
    pub fn end_start_fresh_repush_if_pushed(&self) -> rusqlite::Result<bool> {
        if !self.start_fresh_repush_running()? {
            return Ok(true);
        }
        let Some(own) = self.own_device_id() else {
            return Ok(false);
        };
        let cursor = self.get_sync_push_cursor()?;
        if self.outbox_backlog()?.pending > 0 {
            return Ok(false);
        }
        // Only what was here when it began: rows pulled since came from the new copy, and this computer's own newer rows go
        // up as always. The outbox's share is delivered (nothing is pending), so the scan's share is what counts.
        let top: i64 = self.get_meta(REPUSH_TOP_KEY)?.and_then(|t| t.parse().ok()).unwrap_or(i64::MAX);
        for author in self.push_authors(&own)? {
            let mut left = self.unpushed_meeting_rows_unowned(&author, cursor)?;
            left.extend(self.unpushed_item_rows_unowned(&author, cursor)?);
            if left.iter().any(|row| row.local_seq() <= top) {
                return Ok(false);
            }
        }
        self.end_start_fresh_repush()?;
        Ok(true)
    }

    /// Last step: the re-push is done, so the scan goes back to this computer's own rows only.
    pub fn end_start_fresh_repush(&self) -> rusqlite::Result<()> {
        self.conn
            .execute("DELETE FROM kv_meta WHERE key IN (?1, ?2)", [PUSH_ALL_AUTHORS_KEY, REPUSH_TOP_KEY])?;
        Ok(())
    }
}

impl Store {
    /// Puts every row this computer made back in the outbox, for a new sync copy: finished routine
    /// runs, meeting briefs, live alerts and people. Rows pulled from a peer are skipped where the
    /// receiver keys a row by the pushing device (a run or an alert would be duplicated). A store
    /// with no device id enqueues nothing. One transaction; returns the number of rows queued.
    pub fn republish_own_rows(&self) -> rusqlite::Result<usize> {
        if self.own_device_id().is_none() {
            return Ok(0);
        }
        let tx = self.conn.unchecked_transaction()?;
        let mut queued = 0;

        // Routine runs: the helper itself skips pending, rejected and pulled runs.
        let run_ids: Vec<i64> = {
            let mut stmt = tx.prepare("SELECT id FROM routine_run WHERE origin_device_id IS NULL ORDER BY id")?;
            let rows = stmt.query_map([], |r| r.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for id in run_ids {
            let before = tx.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0))?;
            self.enqueue_routine_run_outbox(&tx, id)?;
            let after = tx.query_row("SELECT COUNT(*) FROM sync_outbox", [], |r| r.get::<_, i64>(0))?;
            queued += (after - before) as usize;
        }

        // Meeting briefs: keyed by event id, the newest generation wins, so every row is safe.
        let briefs: Vec<crate::prep::MeetingPrepRow> = {
            let mut stmt = tx.prepare(
                "SELECT event_id, title, start_unix_ms, generated_at_unix_ms, brief_json, provider, model FROM meeting_prep ORDER BY event_id",
            )?;
            let rows = stmt.query_map([], |r| {
                Ok(crate::prep::MeetingPrepRow {
                    event_id: r.get(0)?,
                    title: r.get(1)?,
                    start_unix_ms: r.get(2)?,
                    generated_at_unix_ms: r.get(3)?,
                    brief_json: r.get(4)?,
                    provider: r.get(5)?,
                    model: r.get(6)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for row in &briefs {
            self.enqueue_meeting_prep_outbox(&tx, row)?;
            queued += 1;
        }

        // Live alerts: this computer's own only.
        let alerts: Vec<crate::live_alert::LiveAlert> = {
            let mut stmt = tx.prepare(
                "SELECT id, meeting_id, origin_device_id, source_id, source_meeting_id, meeting_title, quote, restatement, \
                 asker, at_cs, created_at_unix_ms, draft_json, email_status, notified_at_unix_ms \
                 FROM live_alert WHERE origin_device_id IS NULL ORDER BY id",
            )?;
            let rows = stmt.query_map([], crate::live_alert::row_to_alert)?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for alert in &alerts {
            self.enqueue_live_alert_outbox(&tx, alert.id, &crate::live_alert::payload(alert))?;
            queued += 1;
        }

        // People: keyed by person key, the later update wins, so every row is safe.
        let people: Vec<crate::speaker_names::AppliedPerson> = {
            let mut stmt = tx.prepare("SELECT person_key, name, email, updated_at_unix_ms FROM person ORDER BY person_key")?;
            let rows = stmt.query_map([], |r| {
                Ok(crate::speaker_names::AppliedPerson {
                    person_key: r.get(0)?,
                    name: r.get(1)?,
                    email: r.get(2)?,
                    updated_at_unix_ms: r.get(3)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for person in &people {
            self.enqueue_person_outbox(&tx, person)?;
            queued += 1;
        }

        // Meeting speakers: this computer's meetings (and its former identity's), plus a peer's meeting
        // that has a map row, which names it by its recorder. A pulled meeting with no map row (an old
        // one) would go out under this computer's id, so it is skipped.
        let speakers: Vec<(i64, i32)> = {
            let mut stmt = tx.prepare(
                "SELECT ms.meeting_id, ms.speaker_id FROM meeting_speaker ms JOIN meeting m ON m.id = ms.meeting_id \
                 WHERE m.device_id IN (SELECT ?1 UNION SELECT value FROM json_each(COALESCE((SELECT value FROM kv_meta WHERE key = 'backup:former_device_ids'), '[]'))) \
                    OR EXISTS (SELECT 1 FROM sync_meeting_map x WHERE x.local_meeting_id = ms.meeting_id AND x.peer_device_id = m.device_id) \
                 ORDER BY ms.meeting_id, ms.speaker_id",
            )?;
            let own = self.own_device_id().unwrap_or_default();
            let rows = stmt.query_map([own], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (meeting_id, speaker_id) in speakers {
            self.enqueue_meeting_speaker_row(&tx, meeting_id, speaker_id)?;
            queued += 1;
        }

        // Profile suggestions: this computer's own pending ones. A dismissed or added one has nothing
        // to show on a new copy, and a pulled one is the author's to send.
        let suggestions: Vec<(i64, String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT id, text, created_at_unix_ms FROM profile_suggestion \
                 WHERE origin_device_id IS NULL AND status = 'pending' ORDER BY id",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (id, text, created_at_unix_ms) in suggestions {
            self.enqueue_profile_suggestion_outbox(
                &tx,
                id,
                &crate::profile::AppliedProfileSuggestion { source_id: id, text, created_at_unix_ms },
            )?;
            queued += 1;
        }

        // Provider spend: this computer's own rows only (device id '' or its own). A peer's row sent
        // under this id would be counted twice against the budget.
        let own = self.own_device_id().unwrap_or_default();
        let spend: Vec<crate::provider_budget::AppliedProviderSpend> = {
            let mut stmt = tx.prepare(
                "SELECT install, month, provider, cents, updated_at_unix_ms FROM provider_spend \
                 WHERE device_id = '' OR device_id = ?1 ORDER BY install, month, provider",
            )?;
            let rows = stmt.query_map([&own], |r| {
                Ok(crate::provider_budget::AppliedProviderSpend {
                    install: r.get(0)?,
                    month: r.get(1)?,
                    provider: r.get(2)?,
                    cents: r.get(3)?,
                    updated_at_unix_ms: r.get(4)?,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for row in &spend {
            let id = format!("{own}:{}:{}", row.month, row.provider);
            self.enqueue_upsert_tx(&tx, crate::OUTBOX_ROW_TYPE_PROVIDER_SPEND, id, row)?;
            queued += 1;
        }

        // Tombstones go to the new copy as well: it keeps them for good, so a computer that joins later
        // learns of a forgotten meeting or item. They are queued straight, past the "already queued"
        // check of the live path (the old copy's delivered rows would block it).
        let meetings: Vec<crate::forget::MeetingForgotten> = {
            let mut stmt = tx.prepare(
                "SELECT origin_device_id, origin_epoch, source_meeting_id, forgotten_at_unix_ms FROM forgotten_meeting \
                 ORDER BY origin_device_id, source_meeting_id, origin_epoch",
            )?;
            let rows = stmt.query_map([], |r| {
                let epoch: String = r.get(1)?;
                Ok(crate::forget::MeetingForgotten {
                    origin_device_id: r.get(0)?,
                    origin_epoch: (!epoch.is_empty()).then_some(epoch),
                    source_meeting_id: r.get(2)?,
                    forgotten_at_unix_ms: r.get(3)?,
                    source_start_unix_ms: None,
                })
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for t in &meetings {
            self.enqueue_tombstone_direct(
                &tx,
                crate::OUTBOX_ROW_TYPE_MEETING_FORGOTTEN,
                format!("{}:{}", t.origin_device_id, t.source_meeting_id),
                serde_json::to_string(t).map_err(crate::json_to_sql_error)?,
            )?;
            queued += 1;
        }
        let items: Vec<(String, String, i64)> = {
            let mut stmt = tx.prepare(
                "SELECT kind, opaque_id, forgotten_at_unix_ms FROM forgotten_client_item ORDER BY kind, opaque_id",
            )?;
            let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        for (kind, opaque_id, at) in items {
            if kind == crate::client_forget::FORGOTTEN_SEED_KIND {
                let payload = crate::topics::seeds::TopicSeedPayload::purged(&opaque_id, at);
                self.enqueue_tombstone_direct(
                    &tx,
                    crate::OUTBOX_ROW_TYPE_TOPIC_SEED_PURGED,
                    opaque_id.clone(),
                    serde_json::to_string(&payload).map_err(crate::json_to_sql_error)?,
                )?;
            } else if matches!(
                crate::client_forget::ClientItemKind::parse(&kind),
                Some(k) if k != crate::client_forget::ClientItemKind::McpItem
                    && k != crate::client_forget::ClientItemKind::Note
                    && k != crate::client_forget::ClientItemKind::Conversation
            ) {
                let payload = crate::client_forget::ClientItemForgotten {
                    kind: kind.clone(),
                    opaque_id: opaque_id.clone(),
                    forgotten_at_unix_ms: at,
                };
                self.enqueue_tombstone_direct(
                    &tx,
                    crate::OUTBOX_ROW_TYPE_CLIENT_ITEM_FORGOTTEN,
                    format!("{kind}:{opaque_id}"),
                    serde_json::to_string(&payload).map_err(crate::json_to_sql_error)?,
                )?;
            } else {
                continue;
            }
            queued += 1;
        }

        tx.commit()?;
        Ok(queued)
    }
}

impl Store {
    fn enqueue_tombstone_direct(
        &self,
        tx: &rusqlite::Transaction<'_>,
        row_type: &str,
        aggregate_id: String,
        payload_json: String,
    ) -> rusqlite::Result<()> {
        let Some(own) = self.own_device_id() else {
            return Ok(());
        };
        crate::sync_outbox::enqueue_outbox_tx(
            tx,
            crate::sync_outbox::NewOutboxOperation {
                device_id: own,
                local_seq: Self::next_local_seq_tx(tx)?,
                row_type: row_type.to_string(),
                aggregate_type: row_type.to_string(),
                aggregate_id,
                operation_kind: crate::sync_outbox::OutboxOperationKind::Tombstone,
                payload_json,
                connector: crate::OUTBOX_CONNECTOR.to_string(),
            },
            crate::now_unix_ms(),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn begin_rearms_the_backfills_and_the_scan_and_end_turns_the_scan_off() {
        let store = Store::open_in_memory().unwrap();
        for key in BACKFILL_KEYS {
            store.set_meta(key, "1").unwrap();
        }
        store.set_sync_push_cursor(50).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO topic_page_snapshot (topic_key, payload, built_at_unix_ms, content_hash, own_hash, own_published_at_unix_ms) \
                 VALUES ('t1', '{}', 5, 'c', 'h', 9)",
                [],
            )
            .unwrap();

        store.begin_start_fresh_repush().unwrap();
        assert_eq!(store.get_sync_push_cursor().unwrap(), 0);
        assert_eq!(store.get_meta(PUSH_ALL_AUTHORS_KEY).unwrap().as_deref(), Some("1"));
        for key in BACKFILL_KEYS {
            assert_eq!(store.get_meta(key).unwrap(), None, "{key} runs again");
        }
        let (hash, at): (Option<String>, Option<i64>) = store
            .conn
            .query_row("SELECT own_hash, own_published_at_unix_ms FROM topic_page_snapshot", [], |r| Ok((r.get(0)?, r.get(1)?)))
            .unwrap();
        assert_eq!((hash, at), (None, None), "the next publish sends every page");
        assert!(!store.topic_page_sync_backfilled().unwrap());
        assert!(!store.routine_def_sync_backfilled().unwrap());

        store.end_start_fresh_repush().unwrap();
        assert_eq!(store.get_meta(PUSH_ALL_AUTHORS_KEY).unwrap(), None);
        // Calling it twice is safe.
        store.begin_start_fresh_repush().unwrap();
        store.begin_start_fresh_repush().unwrap();
    }

    fn outbox_types(store: &Store) -> Vec<String> {
        let mut types: Vec<String> = store
            .conn
            .prepare("SELECT row_type FROM sync_outbox ORDER BY row_type")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        types.dedup();
        types
    }

    #[test]
    fn republish_own_rows_without_a_device_id_does_nothing() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.republish_own_rows().unwrap(), 0);
        assert!(outbox_types(&store).is_empty());
    }

    #[test]
    fn republish_own_rows_queues_briefs_and_people_once_each() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        store
            .conn
            .execute(
                "INSERT INTO meeting_prep (event_id, title, start_unix_ms, generated_at_unix_ms, brief_json, provider, model) \
                 VALUES ('e1#1', 'Standup', 1000, 2000, '{}', 'p', 'm')",
                [],
            )
            .unwrap();
        store.upsert_person("jo@example.com", "Jo", Some("jo@example.com")).unwrap();
        let before = outbox_types(&store);
        let queued = store.republish_own_rows().unwrap();
        assert_eq!(queued, 2);
        let after = outbox_types(&store);
        assert!(after.contains(&"meeting_prep".to_string()), "{before:?} {after:?}");
        let n: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = 'meeting_prep'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn republish_own_rows_skips_a_pulled_alert_and_sends_an_own_one() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let insert = |origin: Option<&str>, source_id: i64| {
            store
                .conn
                .execute(
                    "INSERT INTO live_alert (meeting_id, origin_device_id, source_id, source_meeting_id, meeting_title, quote, \
                     restatement, asker, at_cs, created_at_unix_ms) VALUES (1, ?1, ?2, 1, 'M', 'q', 'r', NULL, 5, 10)",
                    rusqlite::params![origin, source_id],
                )
                .unwrap();
        };
        insert(None, 1);
        insert(Some("dev-b"), 2);
        assert_eq!(store.republish_own_rows().unwrap(), 1);
        let n: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = 'live_alert'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1, "only the own alert");
    }

    #[test]
    fn republish_own_rows_queues_own_pending_suggestions_only() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        store.add_profile_suggestion("Works in Lisbon", None, 10).unwrap();
        let dismissed = store.add_profile_suggestion("Likes tea", None, 11).unwrap();
        store.conn.execute("UPDATE profile_suggestion SET status = 'dismissed' WHERE id = ?1", [dismissed]).unwrap();
        store
            .apply_synced_profile_suggestion(
                "dev-b",
                &crate::profile::AppliedProfileSuggestion { source_id: 9, text: "From a peer".into(), created_at_unix_ms: 12 },
            )
            .unwrap();
        store.conn.execute("DELETE FROM sync_outbox", []).unwrap();
        assert_eq!(store.republish_own_rows().unwrap(), 1);
        let n: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = 'profile_suggestion'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn republish_own_rows_queues_speakers_of_an_own_meeting_and_skips_an_unmapped_peer_meeting() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let meeting = |device: &str, start: i64| {
            store
                .insert_meeting(&crate::NewMeeting {
                    device_id: device.into(),
                    start_unix_ms: start,
                    end_unix_ms: None,
                    title: "M".into(),
                    attendees: vec![],
                    trigger: crate::MeetingTrigger::Manual,
                    audio_path: None,
                    status: crate::MeetingStatus::Completed,
                })
                .unwrap()
        };
        let own = meeting("dev-a", 1000);
        let peer = meeting("dev-b", 2000);
        for id in [own, peer] {
            store
                .conn
                .execute(
                    "INSERT INTO meeting_speaker (meeting_id, speaker_id, updated_at_unix_ms) VALUES (?1, 0, 5)",
                    [id],
                )
                .unwrap();
        }
        store.conn.execute("DELETE FROM sync_outbox", []).unwrap();
        assert_eq!(store.republish_own_rows().unwrap(), 1, "the unmapped peer meeting is skipped");
    }

    #[test]
    fn republish_own_rows_queues_a_finished_own_routine_run() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        let routine = store
            .insert_routine(&crate::NewRoutine {
                name: "Brief".into(),
                template: crate::RoutineTemplate::DailyBrief,
                schedule_hhmm: "08:00".into(),
                enabled: true,
            })
            .unwrap();
        store
            .insert_routine_run(&crate::NewRoutineRun {
                routine_id: routine,
                ran_at_unix_ms: 100,
                status: crate::RunStatus::Success,
                output_summary: "done".into(),
                output_json: "{}".into(),
            })
            .unwrap();
        store.conn.execute("DELETE FROM sync_outbox", []).unwrap();
        assert_eq!(store.republish_own_rows().unwrap(), 1);
    }

    #[test]
    fn republish_own_rows_sends_tombstones_even_when_the_old_copy_already_got_them() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        store
            .conn
            .execute(
                "INSERT INTO forgotten_meeting (origin_device_id, origin_epoch, source_meeting_id, forgotten_at_unix_ms) VALUES ('dev-a', 'e1', 7, 50)",
                [],
            )
            .unwrap();
        for (kind, id) in [("email", "x1"), ("seed", "s1"), ("mcp_item", "m1"), ("conversation", "c1")] {
            store
                .conn
                .execute(
                    "INSERT INTO forgotten_client_item (kind, opaque_id, forgotten_at_unix_ms) VALUES (?1, ?2, 60)",
                    [kind, id],
                )
                .unwrap();
        }
        let count = |ty: &str| -> i64 {
            store
                .conn
                .query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = ?1", [ty], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(store.republish_own_rows().unwrap(), 3, "a meeting, an email and a seed; the local-only kinds stay home");
        assert_eq!(count("meeting_forgotten"), 1);
        assert_eq!(count("client_item_forgotten"), 1);
        assert_eq!(count("topic_seed_purged"), 1);
        // A second run (an old copy's delivered rows are in the outbox) still queues them.
        store.conn.execute("UPDATE sync_outbox SET state = 'delivered'", []).unwrap();
        assert_eq!(store.republish_own_rows().unwrap(), 3);
    }

    #[test]
    fn republish_own_rows_sends_own_provider_spend_and_not_a_peers() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        for (device, cents) in [("", 100), ("dev-a", 40), ("dev-b", 900)] {
            store
                .conn
                .execute(
                    "INSERT INTO provider_spend (device_id, install, month, provider, cents, updated_at_unix_ms) \
                     VALUES (?1, 'inst', '2026-12', 'anthropic', ?2, 5) ON CONFLICT DO NOTHING",
                    rusqlite::params![device, cents],
                )
                .unwrap();
        }
        let n = store.republish_own_rows().unwrap();
        let sent: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM sync_outbox WHERE row_type = 'provider_spend'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(sent as usize, n, "{n}");
        assert_eq!(n, 2, "this device's two rows, not dev-b's");
    }

    #[test]
    fn reset_sync_pull_cursors_pulls_every_peer_again_and_deletes_nothing() {
        let store = Store::open_in_memory().unwrap();
        store.set_sync_cursor("peer-b", 40).unwrap();
        store.set_sync_cursor("peer-c", 9).unwrap();
        store
            .insert_capture_item(&crate::NewCaptureItem {
                device_id: "dev-a".into(),
                ts_unix_ms: 1,
                app_bundle_id: "com.a".into(),
                window_title: "w".into(),
                url: None,
                text: "own".into(),
                hash: 1,
                source: "ax".into(),
            })
            .unwrap();
        let before: i64 = store.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
        store.reset_sync_pull_cursors().unwrap();
        assert_eq!(store.get_sync_cursor("peer-b").unwrap(), 0);
        assert_eq!(store.get_sync_cursor("peer-c").unwrap(), 0);
        let after: i64 = store.conn.query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0)).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn the_repush_ends_only_when_everything_has_gone_up() {
        let store = Store::open_in_memory().unwrap();
        store.set_own_device_id("dev-a");
        assert!(store.end_start_fresh_repush_if_pushed().unwrap(), "none running");
        store
            .insert_capture_item(&crate::NewCaptureItem {
                device_id: "dev-a".into(),
                ts_unix_ms: 1,
                app_bundle_id: "com.a".into(),
                window_title: "w".into(),
                url: None,
                text: "own".into(),
                hash: 1,
                source: "ax".into(),
            })
            .unwrap();
        store.begin_start_fresh_repush().unwrap();
        assert!(store.start_fresh_repush_running().unwrap());
        assert!(!store.end_start_fresh_repush_if_pushed().unwrap(), "the capture has not gone up");
        let top = store.unpushed_rows("dev-a", 0).unwrap().len() as i64;
        assert!(top > 0);
        store.set_sync_push_cursor(i64::MAX).unwrap();
        assert!(store.end_start_fresh_repush_if_pushed().unwrap());
        assert!(!store.start_fresh_repush_running().unwrap());
    }
}
