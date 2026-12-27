//! A peer keeps one position per sending device, so a device's rows must go up in number order. The outbox runs
//! after the round's scan and pull; what was stored in between is only the scan's to send (#1455).

use crate::content::{ensure_content_schema, pull_content, push_content};
use crate::outbox::{dispatch_outbox_at, dispatch_outbox_until, dispatch_outbox_without_scan};
use crate::GroupKey;
use libsql::{params, Connection};
use memory::{MeetingStatus, MeetingTrigger, NewCaptureItem, NewMeeting, NewTranscriptSegment, Store};

const HOUR: i64 = 3_600_000;

fn t0() -> i64 {
    crate::now_unix_ms() + 1
}

struct World {
    _dir: tempfile::TempDir,
    relay: Connection,
    key: GroupKey,
    /// The sending computer.
    a: Store,
    /// The peer that reads.
    b: Store,
}

fn store(id: &str) -> Store {
    let s = Store::open_in_memory().unwrap();
    s.set_own_device_id(id);
    s
}

impl World {
    /// `current`: the peer reads `items` rows. Otherwise the sender stays in the old format for it.
    async fn new(current: bool) -> World {
        let dir = tempfile::tempdir().unwrap();
        let relay = libsql::Builder::new_local(dir.path().join("r.db")).build().await.unwrap().connect().unwrap();
        ensure_content_schema(&relay).await.unwrap();
        let w = World { _dir: dir, relay, key: GroupKey::generate(), a: store("device-a"), b: store("device-b") };
        if current {
            push_content(&w.relay, &w.key, &w.b, "device-b").await.unwrap();
        } else {
            w.relay
                .execute(
                    "INSERT INTO sync_row (device_id, local_seq, row_type, ciphertext, created_at_unix_ms) VALUES ('device-b', 1, 'meeting', 'x', 0)",
                    (),
                )
                .await
                .unwrap();
        }
        w.scan().await.unwrap();
        w
    }

    async fn scan(&self) -> Result<(), crate::SyncEngineError> {
        push_content(&self.relay, &self.key, &self.a, "device-a").await
    }

    async fn outbox(&self, now: i64) -> Result<crate::outbox::OutboxDispatchSummary, crate::SyncEngineError> {
        dispatch_outbox_at(&self.relay, &self.key, &self.a, "device-a", now).await
    }

    async fn peer_pulls(&self) {
        for _ in 0..3 {
            pull_content(&self.relay, &self.key, &self.b, "device-b").await.unwrap();
        }
    }

    async fn refuse(&self, row_type: &str, seq: Option<i64>) {
        let only = seq.map(|s| format!(" AND NEW.local_seq = {s}")).unwrap_or_default();
        self.relay
            .execute(
                &format!(
                    "CREATE TRIGGER refuse BEFORE INSERT ON sync_row WHEN NEW.device_id = 'device-a' AND NEW.row_type = '{row_type}'{only} \
                     BEGIN SELECT RAISE(ABORT, 'refused'); END"
                ),
                (),
            )
            .await
            .unwrap();
    }

    async fn allow(&self) {
        self.relay.execute("DROP TRIGGER refuse", ()).await.unwrap();
    }

    async fn count(&self, row_type: &str) -> i64 {
        let mut r = self
            .relay
            .query("SELECT COUNT(*) FROM sync_row WHERE device_id = 'device-a' AND row_type = ?1", params![row_type])
            .await
            .unwrap();
        r.next().await.unwrap().unwrap().get(0).unwrap()
    }

    fn meeting(&self, title: &str, word: &str) -> i64 {
        let id = self
            .a
            .insert_meeting(&NewMeeting {
                device_id: "device-a".into(),
                start_unix_ms: 1000,
                end_unix_ms: None,
                title: title.into(),
                attendees: vec![],
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Recording,
            })
            .unwrap();
        self.a
            .insert_transcript_segments(&[NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "Me".into(), text: word.into() }])
            .unwrap();
        self.a.complete_meeting(id, 2000, None).unwrap();
        id
    }

    fn capture(&self, word: &str, n: i64) {
        self.a
            .insert_capture_item(&NewCaptureItem {
                device_id: "device-a".into(),
                ts_unix_ms: 1000 + n,
                app_bundle_id: "com.a".into(),
                window_title: format!("window {n}"),
                url: None,
                text: format!("{word} number {n}"),
                hash: n,
                source: "ax".into(),
            })
            .unwrap();
    }

    fn peer_has_meeting(&self, id: i64) -> bool {
        self.b.resolve_sync_meeting_map("device-a", id).unwrap().is_some()
    }

    /// The old-format peer has every meeting and line once, and the relay holds no second copy.
    async fn check_old_format(&self, meetings: &[(i64, &str)]) {
        for (id, word) in meetings {
            assert!(self.peer_has_meeting(*id), "{word}: the meeting");
            assert_eq!(self.b.search_transcript_keyword(word, 10).unwrap().len(), 1, "{word}: its line");
        }
        let n = meetings.len() as i64;
        let relay = (self.count("meeting").await, self.count("transcript_segment").await, self.count("items").await);
        assert_eq!(relay, (n, n, 0), "relay copies (meeting, line, items)");
    }
}

#[tokio::test]
async fn an_older_peer_gets_the_lines_of_meetings_that_finish_after_the_scan() {
    let w = World::new(false).await;
    let first = w.meeting("First", "pelican");
    let second = w.meeting("Later", "heron");
    w.outbox(t0()).await.unwrap();
    w.peer_pulls().await;
    w.scan().await.unwrap();
    w.outbox(t0() + HOUR).await.unwrap();
    w.peer_pulls().await;
    w.check_old_format(&[(first, "pelican"), (second, "heron")]).await;
}

/// The relay refuses one meeting: nothing goes past it, and the next round sends everything.
#[tokio::test]
async fn an_older_peer_gets_a_meeting_refused_after_the_scan_and_the_later_one() {
    let w = World::new(false).await;
    let first = w.meeting("First", "pelican");
    let second = w.meeting("Later", "heron");
    w.refuse("meeting", w.a.meeting_row_local_seq(first).unwrap()).await;
    assert!(w.outbox(t0()).await.is_err(), "the refused scan ends the pass");
    w.allow().await;
    w.peer_pulls().await;
    assert!(!w.peer_has_meeting(second), "the later one waits for the first");
    w.scan().await.unwrap();
    // The operations are free again at once: not held by the lease of the pass that failed.
    assert!(w.outbox(t0() + 1000).await.unwrap().delivered > 0);
    w.peer_pulls().await;
    w.check_old_format(&[(first, "pelican"), (second, "heron")]).await;
}

#[tokio::test]
async fn an_older_peer_gets_rows_the_scan_was_refused_once() {
    for row_type in ["meeting", "transcript_segment"] {
        let w = World::new(false).await;
        let first = w.meeting("First", "pelican");
        w.refuse(row_type, None).await;
        assert!(w.scan().await.is_err());
        w.allow().await;
        let second = w.meeting("Later", "heron");
        w.peer_pulls().await;
        w.scan().await.unwrap();
        w.outbox(t0() + HOUR).await.unwrap();
        w.peer_pulls().await;
        w.check_old_format(&[(first, "pelican"), (second, "heron")]).await;
    }
}

/// Every device is current. The capture was stored during the round's pull, then the outbox sends a meeting.
#[tokio::test]
async fn a_capture_stored_between_the_scan_and_the_outbox_reaches_a_current_peer() {
    let w = World::new(true).await;
    w.capture("pelican", 1);
    let meeting = w.meeting("Later", "heron");
    w.outbox(t0()).await.unwrap();
    w.peer_pulls().await;
    w.scan().await.unwrap();
    w.outbox(t0() + HOUR).await.unwrap();
    w.peer_pulls().await;
    assert!(w.peer_has_meeting(meeting));
    assert_eq!(w.b.search_items_keyword("pelican", 10).unwrap().len(), 1, "the capture");
    assert_eq!(w.count("items").await, 2, "the capture and the line, once each");
}

/// More captures than one scan sends: the meeting waits for the ones below it, then goes.
#[tokio::test]
async fn a_meeting_waits_for_a_long_capture_backlog_and_then_goes() {
    let w = World::new(true).await;
    for n in 0..620 {
        w.capture("pelican", n);
    }
    let meeting = w.meeting("Later", "heron");
    let first = w.outbox(t0()).await.unwrap();
    assert_eq!((first.delivered, first.deferred), (0, 2), "the meeting and its line wait");
    w.peer_pulls().await;
    let second = w.outbox(t0() + 1000).await.unwrap();
    assert_eq!((second.delivered, second.deferred), (2, 0));
    for _ in 0..4 {
        w.peer_pulls().await;
    }
    assert!(w.peer_has_meeting(meeting));
    assert_eq!(w.b.search_items_keyword("pelican", 1000).unwrap().len(), 620);
}

/// The round has run out of time: the scan starts no chunk, and nothing goes past what it left.
#[tokio::test]
async fn a_spent_round_sends_nothing_past_an_unsent_capture() {
    let w = World::new(true).await;
    w.capture("pelican", 1);
    w.meeting("Later", "heron");
    let left = crate::content::push_scan(&w.relay, &w.key, &w.a, "device-a", true, Some(tokio::time::Instant::now())).await.unwrap();
    assert_eq!(left.get("device-a"), Some(&1));
    let spent = Some(tokio::time::Instant::now());
    let s = dispatch_outbox_until(&w.relay, &w.key, &w.a, "device-a", t0(), spent).await.unwrap();
    assert_eq!(s.delivered, 0);
    assert_eq!(w.count("items").await + w.count("meeting").await, 0);
    // The skipped chunk did not move the push cursor: a normal round sends everything.
    w.scan().await.unwrap();
    w.outbox(t0() + HOUR).await.unwrap();
    w.peer_pulls().await;
    assert_eq!(w.b.search_items_keyword("pelican", 10).unwrap().len(), 1, "the capture");
    assert_eq!((w.count("items").await, w.count("meeting").await), (2, 1));
}

/// The cloud runner's store never sends by the scan, so its outbox must not either.
#[tokio::test]
async fn the_runner_dispatch_sends_only_the_outbox() {
    let w = World::new(true).await;
    w.capture("pelican", 1);
    w.meeting("Later", "heron");
    let s = dispatch_outbox_without_scan(&w.relay, &w.key, &w.a, "device-a").await.unwrap();
    assert_eq!(s.delivered, 2);
    assert_eq!(w.count("items").await, 1, "the line, not the capture");
}
