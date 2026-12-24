//! #1443 after a restore: Keep, several entries waiting, and the relay refuses one in the first sync.

use crate::content::{pull_content, push_content};
use crate::outbox::dispatch_outbox_at;
use crate::restore_flush::flush_former_self;
use crate::restore_tests::{pull, push, restore_into_new_library, world, World, A, B};
use memory::{MeetingStatus, MeetingTrigger, NewMeeting, NewTranscriptSegment, Store};
use std::path::Path;

const N: &str = "dev-n";
const HOUR_MS: i64 = 3_600_000;
const WAITING: [&str; 3] = ["Waiting one", "Waiting two", "Waiting three"];

#[derive(Clone, Copy, PartialEq)]
enum Waiting {
    /// Unsent when the backup was taken: the entries go out under the old id.
    AtBackupTime,
    /// Recorded in the restored library while sync was paused, after the old computer worked on: the new id.
    WhilePaused,
}

/// Which send the relay's refusal lands in.
#[derive(Clone, Copy, PartialEq)]
enum Refused {
    /// The outbox: later rows go up, and the retry needs a fresh number.
    Outbox,
    /// The restore flush's scan: the round stops there, so nothing later goes up.
    Scan,
}

fn meeting(s: &Store, dev: &str, title: &str, start: i64) {
    let id = s
        .insert_meeting(&NewMeeting {
            device_id: dev.into(),
            start_unix_ms: start,
            end_unix_ms: None,
            title: title.into(),
            attendees: vec![],
            trigger: MeetingTrigger::Calendar,
            audio_path: None,
            status: MeetingStatus::Recording,
        })
        .unwrap();
    let lines: Vec<_> = (0..3)
        .map(|i| NewTranscriptSegment {
            meeting_id: id,
            start_cs: i * 100,
            speaker_label: "S1".into(),
            text: format!("{title} line {i}"),
        })
        .collect();
    s.insert_transcript_segments(&lines).unwrap();
    s.complete_meeting(id, start + 1000, None).unwrap();
}

fn record_waiting(s: &Store, dev: &str) {
    for (n, title) in WAITING.iter().enumerate() {
        meeting(s, dev, title, 70_000 + n as i64 * 10_000);
    }
}

fn q(p: &Path, sql: &str) -> i64 {
    rusqlite::Connection::open(p)
        .unwrap()
        .query_row(sql, [], |r| r.get(0))
        .unwrap()
}

/// `(operation_id, local_seq, row_type, state)`.
fn ops(p: &Path) -> Vec<(String, i64, String, String)> {
    let c = rusqlite::Connection::open(p).unwrap();
    let mut st = c
        .prepare("SELECT operation_id, local_seq, row_type, state FROM sync_outbox")
        .unwrap();
    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

async fn relay(w: &World, sql: &str) -> i64 {
    let mut r = w.relay.query(sql, ()).await.unwrap();
    r.next().await.unwrap().unwrap().get(0).unwrap()
}

/// The restored library's send: the restore flush, then the scan, then the outbox. An error ends the round.
async fn round(w: &World, r: &Store, now: i64) -> Result<(), String> {
    flush_former_self(&w.relay, &w.key, r)
        .await
        .map_err(|e| format!("flush: {e:?}"))?;
    push_content(&w.relay, &w.key, r, N)
        .await
        .map_err(|e| format!("scan: {e:?}"))?;
    dispatch_outbox_at(&w.relay, &w.key, r, N, now)
        .await
        .map_err(|e| format!("outbox: {e:?}"))?;
    Ok(())
}

async fn peer_pulls(w: &World) {
    for _ in 0..3 {
        pull_content(&w.relay, &w.key, &w.b, B).await.unwrap();
    }
}

async fn refused_in_the_first_sync(waiting: Waiting, row_type: &str, refused_in: Refused) {
    let w = world().await;
    let id = if waiting == Waiting::AtBackupTime {
        A
    } else {
        N
    };
    if waiting == Waiting::AtBackupTime {
        record_waiting(&w.a, A);
    }
    let (r, r_path, _) = restore_into_new_library(&w, N);
    if waiting == Waiting::WhilePaused {
        meeting(&w.a, A, "A after the backup", 50_000);
        push(&w, &w.a, A).await;
        pull(&w, &w.b, B).await;
        record_waiting(&r, N);
    }
    let b_path = w.dir.path().join("b.sqlite");
    let older = q(
        &r_path,
        "SELECT id FROM meeting WHERE start_unix_ms = 10000",
    );
    r.update_meeting_transcript_and_notes(older, "/t.txt", Some("noted before keep"))
        .unwrap();
    assert!(r.list_kept_former_device().unwrap());

    // The relay refuses the first new row of `row_type` under `id`, and that number until the trigger goes.
    w.relay
        .execute("CREATE TABLE seen (seq INTEGER)", ())
        .await
        .unwrap();
    w.relay
        .execute(
            &format!(
                "CREATE TRIGGER refuse BEFORE INSERT ON sync_row \
                 WHEN NEW.device_id = '{id}' AND NEW.row_type = '{row_type}' \
                 AND NOT EXISTS (SELECT 1 FROM sync_row s WHERE s.device_id = NEW.device_id AND s.local_seq = NEW.local_seq) \
                 AND (NOT EXISTS (SELECT 1 FROM seen) OR NEW.local_seq = (SELECT seq FROM seen)) \
                 BEGIN INSERT INTO seen SELECT NEW.local_seq WHERE NOT EXISTS (SELECT 1 FROM seen); \
                 SELECT RAISE(FAIL, 'refused'); END"
            ),
            (),
        )
        .await
        .unwrap();
    let first = round(&w, &r, crate::now_unix_ms()).await;
    peer_pulls(&w).await;
    let refused = relay(&w, "SELECT COALESCE(MAX(seq), -1) FROM seen").await;
    assert!(refused >= 0, "nothing was refused");
    let top = relay(
        &w,
        &format!("SELECT COALESCE(MAX(local_seq), 0) FROM sync_row WHERE device_id = '{id}'"),
    )
    .await;
    let held = ops(&r_path)
        .into_iter()
        .find(|o| o.1 == refused && o.2 == row_type && o.3 == "pending");
    match refused_in {
        Refused::Outbox => {
            first.unwrap();
            assert!(top > refused, "no later row went up, so the case is empty");
            assert!(held.is_some(), "the refused row is not waiting");
        }
        Refused::Scan => {
            let error = first.unwrap_err();
            assert!(
                error.starts_with("flush:") && error.contains("refused"),
                "{error}"
            );
            assert!(top < refused, "a later row went up past the refused one");
        }
    }

    w.relay.execute("DROP TRIGGER refuse", ()).await.unwrap();
    round(&w, &r, crate::now_unix_ms() + HOUR_MS).await.unwrap();
    peer_pulls(&w).await;

    if refused_in == Refused::Outbox {
        let (operation, ..) = held.unwrap();
        let (_, seq, _, state) = ops(&r_path).into_iter().find(|o| o.0 == operation).unwrap();
        assert_eq!(state, "delivered");
        assert!(
            seq > top,
            "the retry kept a number a peer had read past: {refused} -> {seq}, top {top}"
        );
        let sent = format!(
            "SELECT COUNT(*) FROM sync_row WHERE device_id = '{id}' AND local_seq = {seq} AND row_type = '{row_type}'"
        );
        assert_eq!(relay(&w, &sent).await, 1, "not on the relay under {id}");
    }

    for title in ["A standup", WAITING[0], WAITING[1], WAITING[2]] {
        assert_eq!(
            q(
                &b_path,
                &format!("SELECT COUNT(*) FROM meeting WHERE title = '{title}'")
            ),
            1,
            "{title}"
        );
        for i in 0..3 {
            let lines = format!(
                "SELECT COUNT(*) FROM items WHERE kind = 'transcript' AND body_text LIKE '%{title} line {i}'"
            );
            assert_eq!(q(&b_path, &lines), 1, "{title} line {i}");
        }
    }

    // The older meeting: edited before Keep, and again after it.
    let on_peer = |cond: &str| {
        q(
            &b_path,
            &format!("SELECT COUNT(*) FROM meeting WHERE start_unix_ms = 10000 AND {cond}"),
        )
    };
    assert_eq!(on_peer("notes = 'noted before keep'"), 1);
    r.update_meeting_transcript_and_notes(older, "/t.txt", Some("noted after keep"))
        .unwrap();
    for _ in 0..2 {
        push(&w, &r, N).await;
        pull(&w, &w.b, B).await;
    }
    assert_eq!(on_peer("notes = 'noted after keep'"), 1);
    r.set_meeting_title(older, "Retitled after keep").unwrap();
    for _ in 0..2 {
        push(&w, &r, N).await;
        pull(&w, &w.b, B).await;
    }
    assert_eq!(on_peer("title = 'Retitled after keep'"), 1);
}

#[tokio::test]
async fn a_line_recorded_while_paused_and_refused_is_retried() {
    refused_in_the_first_sync(Waiting::WhilePaused, "items", Refused::Outbox).await;
}

#[tokio::test]
async fn a_meeting_recorded_while_paused_and_refused_is_retried() {
    refused_in_the_first_sync(Waiting::WhilePaused, "meeting", Refused::Outbox).await;
}

#[tokio::test]
async fn a_line_unsent_at_backup_time_and_refused_is_retried() {
    refused_in_the_first_sync(Waiting::AtBackupTime, "items", Refused::Outbox).await;
}

#[tokio::test]
async fn a_meeting_refused_in_the_restore_flush_scan_still_arrives() {
    refused_in_the_first_sync(Waiting::AtBackupTime, "meeting", Refused::Scan).await;
}
