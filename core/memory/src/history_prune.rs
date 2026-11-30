//! Perf review item 37 (decision 2026-11-28: "Do, 90 days"): finished background jobs, LLM usage
//! records and routine runs older than [`HISTORY_KEEP_DAYS`] are deleted, and so are episodes past
//! capture retention. Local only: nothing here is sent to peers, which keep their own copies.
//!
//! What is never deleted:
//! - a job that is pending or running, and an `episode_summarize` job whose episode still exists
//!   ([`Store::regenerate_episode_summary`] revives that row in place, so it must stay);
//! - a routine run waiting for approval, or one whose outbox row is not yet delivered;
//! - an episode while capture retention keeps captures forever, or while any capture it was built
//!   over is still stored (so a client's keep-for-N-months period, which keeps the captures, keeps
//!   the episode too).

use rusqlite::params;

use crate::{days_to_ms, RetentionPolicy, RunStatus, Store, OUTBOX_ROW_TYPE_ROUTINE_RUN};

/// How long finished jobs, usage records and routine runs are kept.
pub const HISTORY_KEEP_DAYS: u32 = 90;

/// Rows [`Store::prune_old_history`] deleted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct HistoryPruned {
    pub jobs: usize,
    pub usage_rows: usize,
    pub routine_runs: usize,
    pub episodes: usize,
}

/// `episode_summarize:` is 18 bytes, so the episode id starts at byte 19 (1-based) of the hash.
const EPISODE_JOB_ID: &str = "CAST(substr(jobs.content_hash, 19) AS INTEGER)";

impl Store {
    /// Deletes old history (see the module docs), in one write transaction. `policy` is the
    /// retention sweep's: episodes go only when `capture_item_days` is set.
    pub fn prune_old_history(&self, policy: &RetentionPolicy, now_unix_ms: i64) -> rusqlite::Result<HistoryPruned> {
        let cutoff = now_unix_ms - days_to_ms(HISTORY_KEEP_DAYS);
        self.with_write_tx(|| {
            let episodes = match policy.capture_item_days {
                Some(days) => self.prune_episodes_past_retention(now_unix_ms - days_to_ms(days))?,
                None => 0,
            };
            let jobs = self.conn.execute(
                &format!(
                    "DELETE FROM jobs WHERE status IN ('done', 'failed') AND updated_at_unix_ms < ?1 \
                     AND NOT (job_type = 'episode_summarize' \
                              AND EXISTS (SELECT 1 FROM episodes e WHERE e.id = {EPISODE_JOB_ID}))"
                ),
                params![cutoff],
            )?;
            let usage_rows = self.conn.execute("DELETE FROM usage_log WHERE ts_unix_ms < ?1", params![cutoff])?;
            let run_filter = "ran_at_unix_ms < ?1 AND status <> ?2 \
                 AND NOT EXISTS (SELECT 1 FROM sync_outbox o WHERE o.row_type = ?3 \
                                 AND o.aggregate_id = CAST(routine_run.id AS TEXT) AND o.state <> 'delivered')";
            let run_params = params![cutoff, RunStatus::PendingApproval.as_str(), OUTBOX_ROW_TYPE_ROUTINE_RUN];
            self.conn.execute(
                &format!(
                    "UPDATE meeting_followup SET routine_run_id = NULL \
                     WHERE routine_run_id IN (SELECT id FROM routine_run WHERE {run_filter})"
                ),
                run_params,
            )?;
            let routine_runs = self.conn.execute(&format!("DELETE FROM routine_run WHERE {run_filter}"), run_params)?;
            Ok(HistoryPruned { jobs, usage_rows, routine_runs, episodes })
        })
    }

    /// Episodes that ended before `capture_cutoff` and have no capture left in their item range on
    /// their device. Their topic sources become stubs first, so memberships survive (as retention
    /// does for meetings); each goes with its summarize job.
    fn prune_episodes_past_retention(&self, capture_cutoff: i64) -> rusqlite::Result<usize> {
        let ids: Vec<i64> = self
            .conn
            .prepare(
                "SELECT e.id FROM episodes e WHERE e.end_ts_unix_ms < ?1 AND NOT EXISTS ( \
                   SELECT 1 FROM items i WHERE i.kind = 'capture' AND i.device_id = e.device_id \
                   AND i.id BETWEEN e.start_item_id AND e.end_item_id)",
            )?
            .query_map(params![capture_cutoff], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        crate::topics::schema::stub_sources_for_retention(&self.conn, "episode", &ids)?;
        for id in &ids {
            crate::client_forget::delete_episode(&self.conn, *id)?;
        }
        Ok(ids.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 86_400_000;
    const NOW: i64 = 1_000 * DAY;

    fn count(s: &Store, sql: &str) -> i64 {
        s.conn.query_row(sql, [], |r| r.get(0)).unwrap()
    }

    fn job(s: &Store, job_type: &str, hash: Option<&str>, status: &str, updated: i64) {
        s.conn
            .execute(
                "INSERT INTO jobs (job_type, content_hash, status, created_at_unix_ms, updated_at_unix_ms) VALUES (?1, ?2, ?3, ?4, ?4)",
                params![job_type, hash, status, updated],
            )
            .unwrap();
    }

    fn keep_captures(days: u32) -> RetentionPolicy {
        RetentionPolicy { capture_item_days: Some(days), meeting_days: None, conversation_days: None }
    }

    #[test]
    fn finished_jobs_go_after_90_days_and_unfinished_ones_stay() {
        let s = Store::open_in_memory().unwrap();
        s.conn.execute("DELETE FROM jobs", []).unwrap();
        let old = NOW - 91 * DAY;
        job(&s, "thread_summarize", Some("thread_summarize:1"), "done", old);
        job(&s, "thread_priority", Some("thread_priority:1"), "failed", old);
        job(&s, "thread_summarize", Some("thread_summarize:2"), "done", NOW - 89 * DAY);
        job(&s, "thread_summarize", Some("thread_summarize:3"), "pending", old);
        job(&s, "thread_summarize", Some("thread_summarize:4"), "running", old);
        let pruned = s.prune_old_history(&RetentionPolicy::default(), NOW).unwrap();
        assert_eq!(pruned.jobs, 2);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM jobs"), 3);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM jobs WHERE content_hash IN ('thread_summarize:1', 'thread_priority:1')"), 0);
    }

    #[test]
    fn an_episodes_summarize_job_stays_while_the_episode_does_so_regenerate_still_works() {
        let s = Store::open_in_memory().unwrap();
        let episode: i64 = s
            .conn
            .query_row(
                "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES ('dev', 'app', 'w', 1, 2, 1, 1, 1, 'summarized', 1, 1) RETURNING id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let old = NOW - 200 * DAY;
        job(&s, "episode_summarize", Some(&format!("episode_summarize:{episode}")), "done", old);
        job(&s, "episode_summarize", Some("episode_summarize:99999"), "done", old);
        // Captures kept forever: the episode itself stays.
        let pruned = s.prune_old_history(&RetentionPolicy::default(), NOW).unwrap();
        assert_eq!((pruned.jobs, pruned.episodes), (1, 0), "only the job of the episode that is gone");
        assert!(s.regenerate_episode_summary(episode, NOW).unwrap());
    }

    #[test]
    fn usage_records_go_after_90_days() {
        let s = Store::open_in_memory().unwrap();
        for ts in [NOW - 91 * DAY, NOW - 89 * DAY] {
            s.conn
                .execute(
                    "INSERT INTO usage_log (provider, model, estimated_cost_cents, cache_hit, trace_id, ts_unix_ms) VALUES ('p', 'm', 1, 0, 't', ?1)",
                    params![ts],
                )
                .unwrap();
        }
        assert_eq!(s.prune_old_history(&RetentionPolicy::default(), NOW).unwrap().usage_rows, 1);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM usage_log"), 1);
    }

    #[test]
    fn old_routine_runs_go_but_not_one_awaiting_approval_or_still_unsent() {
        let s = Store::open_in_memory().unwrap();
        s.conn
            .execute_batch(
                "INSERT INTO routine (id, name, template, schedule_hhmm, created_at_unix_ms) VALUES (1, 'r', 'focus_time', '09:00', 0);",
            )
            .unwrap();
        let run = |ts: i64, status: &str| -> i64 {
            s.conn
                .query_row(
                    "INSERT INTO routine_run (routine_id, ran_at_unix_ms, status, output_summary, output_json) VALUES (1, ?1, ?2, 's', '{}') RETURNING id",
                    params![ts, status],
                    |r| r.get(0),
                )
                .unwrap()
        };
        let old = NOW - 91 * DAY;
        let gone = run(old, "success");
        let recent = run(NOW - 89 * DAY, "success");
        let awaiting = run(old, RunStatus::PendingApproval.as_str());
        let unsent = run(old, "success");
        s.conn
            .execute(
                "INSERT INTO meeting_followup (meeting_id, text, routine_run_id, created_at_unix_ms) VALUES (1, 'reply', ?1, 0)",
                params![gone],
            )
            .unwrap();
        s.conn
            .execute(
                "INSERT INTO sync_outbox (operation_id, device_id, local_seq, row_type, aggregate_type, aggregate_id, operation_kind, payload_json, connector, state, next_attempt_at_unix_ms, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES ('op', 'dev', 1, ?1, 'routine_run', ?2, 'upsert', '{}', 'relay', 'pending', 0, 0, 0)",
                params![OUTBOX_ROW_TYPE_ROUTINE_RUN, unsent.to_string()],
            )
            .unwrap();
        assert_eq!(s.prune_old_history(&RetentionPolicy::default(), NOW).unwrap().routine_runs, 1);
        let left: Vec<i64> = s
            .conn
            .prepare("SELECT id FROM routine_run ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, vec![recent, awaiting, unsent]);
        assert_eq!(count(&s, "SELECT COUNT(*) FROM meeting_followup WHERE routine_run_id IS NULL"), 1, "the follow-up stays, unlinked");
    }

    fn episode(s: &Store, start_item: i64, end_item: i64, end_ts: i64) -> i64 {
        let id = s
            .conn
            .query_row(
                "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES ('dev', 'app', 'w', ?1, ?1, ?2, ?3, 1, 'summarized', 1, 1) RETURNING id",
                params![end_ts, start_item, end_item],
                |r| r.get(0),
            )
            .unwrap();
        job(s, "episode_summarize", Some(&format!("episode_summarize:{id}")), "done", NOW);
        id
    }

    #[test]
    fn an_episode_goes_once_it_is_past_capture_retention_and_its_captures_are_gone() {
        let s = Store::open_in_memory().unwrap();
        let capture: i64 = s
            .conn
            .query_row(
                "INSERT INTO items (device_id, kind, body_text, ts_unix_ms) VALUES ('dev', 'capture', 'kept', 1) RETURNING id",
                [],
                |r| r.get(0),
            )
            .unwrap();
        let old = NOW - 40 * DAY;
        let with_capture = episode(&s, capture, capture, old);
        let empty = episode(&s, capture + 100, capture + 110, old);
        let empty_but_recent = episode(&s, capture + 200, capture + 210, NOW - DAY);
        s.conn
            .execute(
                "INSERT INTO topic_source (kind, ref_id, title, ts_unix_ms, indexed_at_unix_ms) VALUES ('episode', ?1, 'w', 0, 0)",
                params![empty],
            )
            .unwrap();

        assert_eq!(s.prune_old_history(&RetentionPolicy::default(), NOW).unwrap().episodes, 0, "captures kept forever");
        let pruned = s.prune_old_history(&keep_captures(30), NOW).unwrap();
        assert_eq!(pruned.episodes, 1);
        let left: Vec<i64> = s
            .conn
            .prepare("SELECT id FROM episodes ORDER BY id")
            .unwrap()
            .query_map([], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(left, vec![with_capture, empty_but_recent]);
        assert_eq!(count(&s, &format!("SELECT COUNT(*) FROM jobs WHERE content_hash = 'episode_summarize:{empty}'")), 0);
        assert_eq!(
            count(&s, "SELECT COUNT(*) FROM topic_source WHERE kind = 'episode' AND ref_id IS NULL AND stub = 1"),
            1,
            "its topic source is kept as a stub"
        );
    }
}
