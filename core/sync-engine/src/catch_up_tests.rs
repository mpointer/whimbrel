//! The one-time catch-up for rows a device read past (#1443, #1455). Each test makes a real hole: rows are taken off
//! the relay, the peer reads past them, and they come back.

use crate::content::{ensure_content_schema, pull_content, push_content};
use crate::outbox::dispatch_outbox_at;
use crate::GroupKey;
use libsql::Connection;
use memory::{MeetingStatus, MeetingTrigger, NewCalendarEventItem, NewCaptureItem, NewMeeting, NewTranscriptSegment, Store};

const HOUR: i64 = 3_600_000;
const STATE: &str = "missed_rows_v1:device-a";

pub(crate) struct World {
    _dir: tempfile::TempDir,
    pub relay: Connection,
    pub key: GroupKey,
    pub a: Store,
    pub b: Store,
}

fn store(id: &str) -> Store {
    let s = Store::open_in_memory().unwrap();
    s.set_own_device_id(id);
    s
}

impl World {
    /// `current`: the peer reads `items` rows. Otherwise the sender stays in the old format for it.
    pub async fn new(current: bool) -> World {
        let dir = tempfile::tempdir().unwrap();
        let relay = libsql::Builder::new_local(dir.path().join("r.db")).build().await.unwrap().connect().unwrap();
        ensure_content_schema(&relay).await.unwrap();
        let w = World { _dir: dir, relay, key: GroupKey::generate(), a: store("device-a"), b: store("device-b") };
        if current {
            push_content(&w.relay, &w.key, &w.b, "device-b").await.unwrap();
        } else {
            w.sql("INSERT INTO sync_row (device_id, local_seq, row_type, ciphertext, created_at_unix_ms) VALUES ('device-b', 1, 'meeting', 'x', 0)").await;
        }
        // Something B has read, so its position for A is past zero.
        w.capture("first capture", 1);
        w.a_sends().await;
        w.b_pulls().await;
        w
    }

    pub async fn sql(&self, sql: &str) {
        self.relay.execute(sql, ()).await.unwrap();
    }

    pub async fn a_sends(&self) {
        push_content(&self.relay, &self.key, &self.a, "device-a").await.unwrap();
        dispatch_outbox_at(&self.relay, &self.key, &self.a, "device-a", crate::now_unix_ms() + HOUR).await.unwrap();
    }

    pub async fn b_pulls(&self) {
        for _ in 0..3 {
            pull_content(&self.relay, &self.key, &self.b, "device-b").await.unwrap();
        }
    }

    /// Takes A's content rows above `after` off the relay.
    pub async fn hide_after(&self, after: i64) {
        self.sql("CREATE TABLE IF NOT EXISTS hidden AS SELECT * FROM sync_row WHERE 0").await;
        let which = format!("device_id = 'device-a' AND local_seq > {after} AND row_type IN ('capture_item','meeting','transcript_segment','items')");
        self.sql(&format!("INSERT INTO hidden SELECT * FROM sync_row WHERE {which}")).await;
        self.sql(&format!("DELETE FROM sync_row WHERE {which}")).await;
    }

    pub async fn top(&self) -> i64 {
        let mut r = self.relay.query("SELECT COALESCE(MAX(local_seq), 0) FROM sync_row WHERE device_id = 'device-a'", ()).await.unwrap();
        r.next().await.unwrap().unwrap().get(0).unwrap()
    }

    /// B reads past whatever `write` sends, which only reaches the relay again afterwards.
    pub async fn miss(&self, write: impl FnOnce(&World)) {
        let before = self.top().await;
        write(self);
        self.a_sends().await;
        self.hide_after(before).await;
        self.capture("a later capture", self.top().await + 1_000);
        self.a_sends().await;
        self.b_pulls().await;
        self.sql("INSERT OR IGNORE INTO sync_row SELECT * FROM hidden").await;
        self.sql("DELETE FROM hidden").await;
    }

    /// The build with the catch-up arrives on B.
    pub fn upgrade(&self) {
        self.b.set_meta(STATE, "").unwrap();
    }

    pub fn capture(&self, text: &str, hash: i64) {
        self.a
            .insert_capture_item(&NewCaptureItem {
                device_id: "device-a".into(),
                ts_unix_ms: crate::now_unix_ms(),
                app_bundle_id: "com.example".into(),
                window_title: "w".into(),
                url: None,
                text: text.into(),
                hash,
                source: "ax".into(),
            })
            .unwrap();
    }

    pub fn meeting(&self, title: &str, word: &str) -> i64 {
        let id = self
            .a
            .insert_meeting(&NewMeeting {
                device_id: "device-a".into(),
                start_unix_ms: crate::now_unix_ms(),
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
        self.a.complete_meeting(id, crate::now_unix_ms(), None).unwrap();
        id
    }

    /// (B has the meeting, copies of its line).
    pub fn on_b(&self, id: i64, word: &str) -> (bool, usize) {
        (
            self.b.resolve_sync_meeting_map("device-a", id).unwrap().is_some(),
            self.b.search_transcript_keyword(word, 10).unwrap().len(),
        )
    }

    pub fn state(&self) -> memory::catch_up::CatchUpState {
        self.b.catch_up_state("device-a").unwrap().unwrap()
    }
}

#[tokio::test]
async fn a_missed_meeting_and_its_lines_arrive_once() {
    for current in [false, true] {
        let w = World::new(current).await;
        let mut id = 0;
        w.miss(|w| id = w.meeting("Missed", "pelican")).await;
        assert_eq!(w.on_b(id, "pelican"), (false, 0), "current {current}: the hole");
        let cursor = w.b.get_sync_cursor("device-a").unwrap();
        w.upgrade();
        w.b_pulls().await;
        assert_eq!(w.on_b(id, "pelican"), (true, 1), "current {current}");
        assert_eq!(w.b.get_sync_cursor("device-a").unwrap(), cursor);
        assert!(w.state().done);
    }
}

#[tokio::test]
async fn missed_captures_and_calendar_events_arrive_once() {
    let w = World::new(true).await;
    w.miss(|w| {
        w.capture("a missed flamingo", 7);
        w.a
            .upsert_calendar_event_items(&[NewCalendarEventItem {
                device_id: "device-a".into(),
                source: "google".into(),
                external_id: "e1".into(),
                ts_unix_ms: crate::now_unix_ms(),
                title: "Ibis review".into(),
                actors: vec![],
            }])
            .unwrap();
    })
    .await;
    assert!(!w.b.has_calendar_event("google", "e1").unwrap(), "the hole");
    w.upgrade();
    w.b_pulls().await;
    assert!(w.b.has_calendar_event("google", "e1").unwrap());
    assert_eq!(w.b.search_keyword("flamingo", 10).unwrap().len(), 1);
}

#[tokio::test]
async fn a_missed_later_version_of_a_meeting_is_applied() {
    let w = World::new(true).await;
    let id = w.meeting("Before", "heron");
    w.a_sends().await;
    w.b_pulls().await;
    w.miss(|w| assert!(w.a.set_meeting_title(id, "After").unwrap())).await;
    w.upgrade();
    w.b_pulls().await;
    let local = w.b.resolve_sync_meeting_map("device-a", id).unwrap().unwrap();
    assert_eq!(w.b.get_meeting(local).unwrap().unwrap().title, "After");
}

#[tokio::test]
async fn a_second_run_fetches_nothing_and_changes_nothing() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss(|w| id = w.meeting("Missed", "pelican")).await;
    w.upgrade();
    w.b_pulls().await;
    let state = w.state();
    w.b_pulls().await;
    assert_eq!(w.on_b(id, "pelican"), (true, 1));
    assert_eq!((w.state().checked, w.state().done), (state.checked, true));
}

const DAY: i64 = 24 * HOUR;

impl World {
    /// Rows `write` sends go off the relay while `then` sends the rows B does read; afterwards they come back.
    pub async fn miss_then(&self, write: impl FnOnce(&World), then: impl FnOnce(&World)) {
        let before = self.top().await;
        write(self);
        self.a_sends().await;
        self.hide_after(before).await;
        then(self);
        self.capture("a later capture", self.top().await + 2_000);
        self.a_sends().await;
        self.b_pulls().await;
        self.sql("INSERT OR IGNORE INTO sync_row SELECT * FROM hidden").await;
        self.sql("DELETE FROM hidden").await;
    }

    pub fn local(&self, id: i64) -> Option<memory::Meeting> {
        let local = self.b.resolve_sync_meeting_map("device-a", id).unwrap()?;
        self.b.get_meeting(local).unwrap()
    }

    pub fn event(&self, title: &str) {
        self.a
            .upsert_calendar_event_items(&[NewCalendarEventItem {
                device_id: "device-a".into(),
                source: "google".into(),
                external_id: "e1".into(),
                ts_unix_ms: crate::now_unix_ms() + HOUR,
                title: title.into(),
                actors: vec![],
            }])
            .unwrap();
    }
}

fn policy(capture_days: Option<u32>, meeting_days: Option<u32>) -> memory::RetentionPolicy {
    memory::RetentionPolicy { capture_item_days: capture_days, meeting_days, conversation_days: None }
}

#[tokio::test]
async fn a_forgotten_meeting_does_not_come_back() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss(|w| id = w.meeting("Secret", "pelican")).await;
    w.sql("CREATE TABLE kept AS SELECT * FROM sync_row WHERE device_id = 'device-a'").await;
    w.a.forget_meeting(id).unwrap();
    w.a_sends().await;
    w.b_pulls().await;
    w.sql("INSERT OR IGNORE INTO sync_row SELECT * FROM kept").await;
    w.upgrade();
    w.b_pulls().await;
    assert_eq!(w.on_b(id, "pelican"), (false, 0));
}

#[tokio::test]
async fn a_meeting_deleted_here_stays_deleted_with_its_lines() {
    for current in [false, true] {
        let w = World::new(current).await;
        let id = w.meeting("Mine", "heron");
        w.a_sends().await;
        w.b_pulls().await;
        w.miss(|w| {
            assert!(w.a.set_meeting_title(id, "Renamed").unwrap());
            w.a.insert_transcript_segments(&[NewTranscriptSegment { meeting_id: id, start_cs: 100, speaker_label: "Me".into(), text: "egret".into() }])
                .unwrap();
        })
        .await;
        let local = w.local(id).unwrap().id;
        assert!(w.b.delete_meeting(local).unwrap());
        w.upgrade();
        w.b_pulls().await;
        assert!(w.local(id).is_none(), "current {current}");
        assert!(w.b.search_transcript_keyword("egret", 10).unwrap().is_empty(), "current {current}");
    }
}

#[tokio::test]
async fn an_older_missed_version_leaves_the_newer_meeting() {
    let w = World::new(true).await;
    let mut id = 0;
    let w_ref = &mut id;
    w.miss_then(|w| *w_ref = w.meeting("Old", "heron"), |_| {}).await;
    // The line above made B miss it whole; now B reads a newer version and only the old one is still unapplied.
    w.sql("CREATE TABLE old AS SELECT * FROM sync_row WHERE device_id = 'device-a' AND row_type = 'meeting'").await;
    w.sql("DELETE FROM sync_row WHERE device_id = 'device-a' AND row_type = 'meeting'").await;
    assert!(w.a.set_meeting_title(id, "New").unwrap());
    w.a_sends().await;
    w.b_pulls().await;
    w.sql("INSERT OR IGNORE INTO sync_row SELECT * FROM old").await;
    assert_eq!(w.local(id).unwrap().title, "New");
    w.upgrade();
    w.b_pulls().await;
    assert_eq!(w.local(id).unwrap().title, "New");
}

#[tokio::test]
async fn two_missed_versions_of_a_new_meeting_end_on_the_newer() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss_then(
        |w| {
            id = w.meeting("Old", "heron");
        },
        |_| {},
    )
    .await;
    w.miss(|w| assert!(w.a.set_meeting_title(id, "New").unwrap())).await;
    w.upgrade();
    w.b_pulls().await;
    assert_eq!(w.local(id).unwrap().title, "New");
}

#[tokio::test]
async fn a_line_already_held_is_not_doubled() {
    for current in [false, true] {
        let w = World::new(current).await;
        let id = w.meeting("Sent twice", "goshawk");
        w.a_sends().await;
        w.b_pulls().await;
        w.miss(|w| {
            w.a.insert_transcript_segments(&[NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "Me".into(), text: "goshawk".into() }])
                .unwrap();
        })
        .await;
        w.upgrade();
        w.b_pulls().await;
        assert_eq!(w.on_b(id, "goshawk"), (true, 1), "current {current}");
    }
}

#[tokio::test]
async fn a_missed_older_calendar_version_does_not_replace_the_event() {
    let w = World::new(true).await;
    w.miss_then(|w| w.event("Old title"), |w| w.event("New title")).await;
    w.upgrade();
    w.b_pulls().await;
    let now = crate::now_unix_ms();
    let events = w.b.upcoming_calendar_events(now - DAY, now + DAY, 10).unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].title, "New title");
}

#[tokio::test]
async fn data_past_retention_is_not_applied() {
    for current in [false, true] {
        let w = World::new(current).await;
        let old = crate::now_unix_ms() - 10 * DAY;
        let mut id = 0;
        w.miss(|w| {
            w.a.insert_capture_item(&NewCaptureItem {
                device_id: "device-a".into(),
                ts_unix_ms: old,
                app_bundle_id: "com.example".into(),
                window_title: "w".into(),
                url: None,
                text: "an old flamingo".into(),
                hash: 99,
                source: "ax".into(),
            })
            .unwrap();
            id = w
                .a
                .insert_meeting(&NewMeeting {
                    device_id: "device-a".into(),
                    start_unix_ms: old,
                    end_unix_ms: None,
                    title: "Old".into(),
                    attendees: vec![],
                    trigger: MeetingTrigger::Calendar,
                    audio_path: None,
                    status: MeetingStatus::Recording,
                })
                .unwrap();
            w.a.insert_transcript_segments(&[NewTranscriptSegment { meeting_id: id, start_cs: 0, speaker_label: "Me".into(), text: "ancient".into() }])
                .unwrap();
            w.a.complete_meeting(id, old + 1, None).unwrap();
        })
        .await;
        w.b.apply_retention(&policy(Some(1), Some(1)), crate::now_unix_ms()).unwrap();
        w.upgrade();
        w.b_pulls().await;
        assert!(w.b.search_keyword("flamingo", 10).unwrap().is_empty(), "current {current}");
        assert_eq!(w.on_b(id, "ancient"), (false, 0), "current {current}");
    }
}

impl World {
    fn many_captures(&self, n: i64) {
        for i in 0..n {
            self.capture(&format!("plover number {i}"), 10_000 + i);
        }
    }

    fn plovers(&self) -> usize {
        self.b.search_keyword("plover", 2_000).unwrap().len()
    }

    async fn one_round(&self) {
        pull_content(&self.relay, &self.key, &self.b, "device-b").await.unwrap();
    }
}

fn fetched() -> usize {
    crate::content::catch_up_fetched()
}

#[tokio::test]
async fn an_interrupted_catch_up_resumes() {
    let w = World::new(true).await;
    w.miss(|w| w.many_captures(620)).await;
    w.upgrade();
    w.one_round().await;
    assert!(!w.state().done, "more than one page");
    assert!(w.plovers() > 0 && w.plovers() < 620, "{}", w.plovers());
    for _ in 0..3 {
        w.one_round().await;
    }
    assert!(w.state().done);
    assert_eq!(w.plovers(), 620);
}

#[tokio::test]
async fn nothing_missing_fetches_no_contents() {
    let w = World::new(true).await;
    w.many_captures(620);
    w.a_sends().await;
    w.b_pulls().await;
    w.upgrade();
    let before = fetched();
    w.b_pulls().await;
    assert!(w.state().done);
    assert_eq!(fetched(), before);
}

#[tokio::test]
async fn a_phone_with_a_new_gap_keeps_the_old_bound() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss(|w| id = w.meeting("Missed", "pelican")).await;
    let cursor = w.b.get_sync_cursor("device-a").unwrap();
    w.upgrade();
    // More than a phone's page, so its first round jumps to the top and opens a gap.
    w.many_captures(700);
    // One send takes 500 rows.
    w.a_sends().await;
    w.a_sends().await;
    crate::content::pull_content_without_skins(&w.relay, &w.key, &w.b, "device-b", &Default::default()).await.unwrap();
    assert_eq!(w.state().bound, cursor);
    for _ in 0..8 {
        crate::content::pull_content_without_skins(&w.relay, &w.key, &w.b, "device-b", &Default::default()).await.unwrap();
    }
    assert!(w.state().done);
    assert_eq!(w.on_b(id, "pelican"), (true, 1));
    assert_eq!(w.plovers(), 700);
}

#[tokio::test]
async fn the_runner_does_not_catch_up() {
    let w = World::new(true).await;
    w.upgrade();
    let options = crate::PullOptions { row_type_allowlist: Some(vec!["meeting".into()]), ..Default::default() };
    crate::content::pull_content_with_options(&w.relay, &w.key, &w.b, "device-b", &options).await.unwrap();
    assert!(w.b.catch_up_state("device-a").unwrap().is_none());
}

#[tokio::test]
async fn a_relay_error_leaves_the_round_ok_and_the_position() {
    let w = World::new(true).await;
    w.upgrade();
    crate::content::catch_up_fail_listing(true);
    w.one_round().await;
    assert_eq!((w.state().checked, w.state().done), (0, false));
    crate::content::catch_up_fail_listing(false);
    w.one_round().await;
    assert!(w.state().done);
}

#[tokio::test]
async fn former_ids_of_this_computer_are_left_alone() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss(|w| id = w.meeting("Mine before", "pelican")).await;
    w.b.set_meta("backup:former_device_ids", r#"["device-a"]"#).unwrap();
    w.upgrade();
    w.b_pulls().await;
    assert!(w.state().done);
    assert_eq!(w.on_b(id, "pelican"), (false, 0));
}

#[tokio::test]
async fn an_undecryptable_row_is_passed() {
    let w = World::new(true).await;
    let mut id = 0;
    w.miss(|w| id = w.meeting("Missed", "pelican")).await;
    w.sql("INSERT INTO sync_row (device_id, local_seq, row_type, ciphertext, created_at_unix_ms) VALUES ('device-a', 1, 'transcript_segment', 'x', 0)").await;
    w.upgrade();
    w.b_pulls().await;
    assert!(w.state().done);
    assert_eq!(w.on_b(id, "pelican"), (true, 1));
}

/// Each line must not cost a request of its own: a long meeting would outlast the round, every round.
#[tokio::test]
async fn a_long_missed_meeting_asks_for_its_meeting_at_most_once() {
    for current in [false, true] {
        let w = World::new(current).await;
        let mut id = 0;
        w.miss(|w| {
            id = w.meeting("Long", "pelican");
            let lines: Vec<_> = (1..40)
                .map(|n| NewTranscriptSegment { meeting_id: id, start_cs: n * 100, speaker_label: "Me".into(), text: format!("line {n}") })
                .collect();
            w.a.insert_transcript_segments(&lines).unwrap();
        })
        .await;
        w.upgrade();
        let before = crate::content::catch_up_parent_fetches();
        w.b_pulls().await;
        assert!(crate::content::catch_up_parent_fetches() - before <= 1, "current {current}");
        assert_eq!(w.on_b(id, "pelican"), (true, 1), "current {current}");
    }
}

/// The round has a fixed time: a catch-up that has none left waits rather than cancel what follows it.
#[tokio::test]
async fn a_round_with_no_time_left_leaves_the_catch_up_for_the_next() {
    let w = World::new(true).await;
    w.miss(|w| w.capture("a missed flamingo", 7)).await;
    w.upgrade();
    let before = crate::content::catch_up_fetched();
    crate::content::catch_up_round_limit(Some(std::time::Duration::ZERO));
    w.b_pulls().await;
    assert_eq!(crate::content::catch_up_fetched(), before);
    crate::content::catch_up_round_limit(None);
    w.b_pulls().await;
    assert_eq!(w.b.search_keyword("flamingo", 10).unwrap().len(), 1);
}

/// A phone keeps a week of screen captures: it must not download the older history only to drop it.
#[tokio::test]
async fn captures_pushed_before_the_phones_window_are_not_downloaded() {
    for current in [false, true] {
        let w = World::new(current).await;
        let old = crate::now_unix_ms() - 30 * 24 * HOUR;
        let before_rows = w.top().await;
        w.miss(|w| {
            w.a.insert_capture_item(&NewCaptureItem {
                device_id: "device-a".into(),
                ts_unix_ms: old,
                app_bundle_id: "com.example".into(),
                window_title: "w".into(),
                url: None,
                text: "an old heron".into(),
                hash: 9,
                source: "ax".into(),
            })
            .unwrap();
        })
        .await;
        // As on a real relay, where the row went up when the capture was taken.
        w.sql(&format!("UPDATE sync_row SET created_at_unix_ms = {old} WHERE local_seq = (SELECT MIN(local_seq) FROM sync_row WHERE local_seq > {before_rows})"))
            .await;
        w.upgrade();
        let before = crate::content::catch_up_fetched();
        let week = crate::content::PullOptions { capture_window_ms: Some(7 * 24 * HOUR), ..Default::default() };
        crate::content::pull_content_without_skins(&w.relay, &w.key, &w.b, "device-b", &week).await.unwrap();
        assert_eq!(crate::content::catch_up_fetched(), before, "current {current}");
    }
}
