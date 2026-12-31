use chrono::{FixedOffset, NaiveDateTime};

use super::*;
use crate::topics::client_controls::ClientControl;
use crate::topics::read::next_event_in;
use crate::topics::steps::StepAction;

const HOUR: i64 = 3_600_000;
/// 2026-11-08 17:00 UTC.
const NOW: i64 = 1_794_157_200_000;

fn utc() -> FixedOffset {
    FixedOffset::east_opt(0).unwrap()
}

fn sql(s: &Store, q: &str, p: impl rusqlite::Params) -> i64 {
    s.conn.execute(q, p).unwrap();
    s.conn.last_insert_rowid()
}

fn store() -> Store {
    let s = Store::open_in_memory().unwrap();
    s.set_own_device_id("me");
    s
}

fn seed(s: &Store, name: &str) -> TopicRef {
    let t = s.create_seed_topic(name, &[], None).unwrap();
    TopicRef { topic_id: t.topic_id, key: t.key, name: t.name }
}

fn file(s: &Store, topic: &TopicRef, sid: i64) {
    sql(s, "INSERT INTO topic_member (topic_id, source_id, origin) VALUES (?1, ?2, 'user')", params![topic.topic_id, sid]);
}

fn source(s: &Store, kind: &str, ref_id: Option<i64>, ts: i64, title: &str) -> i64 {
    sql(
        s,
        "INSERT INTO topic_source (kind, ref_id, ts_unix_ms, title, indexed_at_unix_ms) VALUES (?1, ?2, ?3, ?4, 0)",
        params![kind, ref_id, ts, title],
    )
}

fn filed(s: &Store, topic: &TopicRef, kind: &str, ref_id: Option<i64>, ts: i64, title: &str) -> i64 {
    let sid = source(s, kind, ref_id, ts, title);
    file(s, topic, sid);
    sid
}

fn meeting(s: &Store, device: &str, start: i64, title: &str) -> i64 {
    sql(
        s,
        "INSERT INTO meeting (device_id, start_unix_ms, title, attendees, trigger, status) VALUES (?1, ?2, ?3, '[]', 'manual', 'completed')",
        params![device, start, title],
    )
}

fn event(s: &Store, ext: &str, ts: i64, title: &str) -> i64 {
    sql(
        s,
        "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, external_id) \
         VALUES ('me', 'calendar_event', 'google_calendar', ?1, '[]', ?2, '', ?3)",
        params![ts, title, ext],
    )
}

/// An open step, `due` from an email unless `kind` says otherwise.
fn step(s: &Store, t: &TopicRef, text: &str, dir: &str, kind: &str, due: Option<&str>) {
    sql(
        s,
        "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, \
         asked_at_unix_ms, due_date, status, updated_at_unix_ms) VALUES (?1, ?2, 'x', ?4, 'SOW', ?1, ?3, ?5, ?6, 'open', 0)",
        params![text, t.key, dir, kind, NOW - DAY_MS, due],
    );
}

fn window(tz: &impl TimeZone, now: i64) -> (i64, i64) {
    let today = day_of(tz, now);
    (day_start(tz, today - Days::new(7)), day_start(tz, today + Days::new(8)))
}

fn threads(s: &Store) -> ClientThreads {
    let (start, end) = window(&utc(), NOW);
    s.client_threads_in(&utc(), start, end, NOW).unwrap()
}

fn row(s: &Store, t: &TopicRef) -> ThreadRow {
    threads(s).rows.into_iter().find(|r| r.topic == *t).expect("a row")
}

fn marks(r: &ThreadRow) -> Vec<(&str, MarkKind, i64)> {
    r.marks.iter().map(|m| (m.day.as_str(), m.kind, m.count)).collect()
}

#[test]
fn empty_store_and_an_untouched_topic() {
    let s = store();
    assert_eq!(threads(&s), ClientThreads { named_topics: 0, rows: vec![] });
    seed(&s, "Acme");
    // Named, but nothing happened, is coming or is owed.
    assert_eq!(threads(&s), ClientThreads { named_topics: 1, rows: vec![] });
}

#[test]
fn each_status_and_its_boundaries() {
    let s = store();
    let one = |due: Option<&str>, dir: &str, kind: &str| {
        let t = seed(&s, &format!("T{dir}{kind}{due:?}"));
        filed(&s, &t, "email", None, NOW - HOUR, "x");
        step(&s, &t, &t.key, dir, kind, due);
        row(&s, &t)
    };
    let r = one(Some("2026-11-07"), "mine", "email");
    assert_eq!((r.status, r.overdue, r.due_date), (ThreadStatus::Overdue, 1, None));
    for d in ["2026-11-08", "2026-11-11"] {
        let r = one(Some(d), "owed", "email");
        assert_eq!((r.status, r.due_date.as_deref()), (ThreadStatus::DueSoon, Some(d)));
    }
    let r = one(Some("2026-11-12"), "mine", "email");
    assert_eq!((r.status, r.due_date.as_deref()), (ThreadStatus::OnTrack, Some("2026-11-12")));
    let r = one(None, "owed", "meeting");
    assert_eq!((r.status, r.you_owe, r.owed_to_you), (ThreadStatus::Waiting, 0, 1));
    assert_eq!(one(None, "mine", "meeting").status, ThreadStatus::OnTrack);
    // A screen date nobody confirmed counts, and changes neither status nor date.
    let r = one(Some("2026-11-01"), "mine", "episode");
    assert_eq!((r.status, r.overdue, r.due_date, r.you_owe), (ThreadStatus::OnTrack, 0, None, 1));
    // Nothing vouches for it: to review.
    let r = one(None, "mine", "email");
    assert_eq!((r.status, r.you_owe, r.to_review), (ThreadStatus::OnTrack, 0, 1));
}

#[test]
fn quiet_after_ten_days_without_activity_or_a_coming_meeting() {
    let s = store();
    let t = |name: &str, days: i64| {
        let t = seed(&s, name);
        filed(&s, &t, "email", None, NOW - days * DAY_MS, "x");
        t
    };
    let (nine, ten) = (t("Nine", 9), t("Ten", 10));
    assert_eq!(row(&s, &nine).status, ThreadStatus::OnTrack);
    assert_eq!(row(&s, &nine).quiet_days, None);
    let r = row(&s, &ten);
    assert_eq!((r.status, r.quiet_days, r.quiet_here_only), (ThreadStatus::Quiet, Some(10), false));
    // Any date that counts comes first.
    step(&s, &ten, "send it", "owed", "meeting", None);
    assert_eq!(row(&s, &ten).status, ThreadStatus::Waiting);
    // A coming meeting six days ahead is past the 48 hours other lists look.
    let met = t("Metro", 20);
    event(&s, "e1#1794657600", NOW + 6 * DAY_MS, "Metro weekly");
    let r = row(&s, &met);
    assert_eq!(r.status, ThreadStatus::OnTrack);
    let next = r.next_meeting.unwrap();
    assert_eq!((next.title.as_str(), next.event_id.as_deref()), ("Metro weekly", Some("e1")));
    // 60 days: still a row at 60, gone at 61, and nothing of a stale topic counts.
    let (sixty, old) = (t("Sixty", 60), t("Old", 61));
    step(&s, &old, "old thing", "mine", "meeting", Some("2026-11-01"));
    assert_eq!(row(&s, &sixty).quiet_days, Some(60));
    assert!(!threads(&s).rows.iter().any(|r| r.topic == old));
    // With a coming meeting a stale topic is a row, and still not red.
    event(&s, "e2#1", NOW + HOUR, "Old friends");
    let r = row(&s, &old);
    assert_eq!((r.status, r.overdue, r.to_review), (ThreadStatus::OnTrack, 0, 0));
}

#[test]
fn quiet_here_only_when_another_computer_is_known() {
    let quiet = |other: &dyn Fn(&Store)| {
        let s = store();
        let t = seed(&s, "Acme");
        filed(&s, &t, "email", None, NOW - 12 * DAY_MS, "x");
        meeting(&s, "me", NOW, "Mine");
        other(&s);
        let r = row(&s, &t);
        assert_eq!((r.status, r.quiet_days), (ThreadStatus::Quiet, Some(12)));
        r.quiet_here_only
    };
    assert!(!quiet(&|_| {}));
    assert!(quiet(&|s| {
        meeting(s, "other", 1, "Theirs");
    }));
    for device in ["a-before", "z-after"] {
        assert!(quiet(&|s| {
            sql(s, "INSERT INTO items (device_id, local_seq, kind, source, ts_unix_ms, body_text) VALUES (?1, 1, 'capture', 'ax', 1, 'x')", [device]);
        }));
    }
    // It sends only its topic pages.
    assert!(quiet(&|s| {
        let peer = store();
        peer.set_own_device_id("other");
        let t = seed(&peer, "Beta");
        let snap = peer.build_topic_page_snapshot(t.topic_id, "Other", NOW).unwrap().unwrap();
        s.apply_synced_topic_page_snapshot(&snap, NOW).unwrap();
    }));
    // This computer's own published pages say nothing about others.
    assert!(!quiet(&|s| {
        s.publish_topic_page_snapshots("Me", NOW).unwrap();
    }));
    // Not quiet: never marked, and an item known only from sync is not "on track".
    let s = store();
    let t = seed(&s, "Acme");
    step(&s, &t, "send it", "mine", "meeting", None);
    assert_eq!(row(&s, &t).status, ThreadStatus::OnTrack);
    meeting(&s, "other", 1, "Theirs");
    let r = row(&s, &t);
    assert_eq!((r.status, r.quiet_days, r.quiet_here_only), (ThreadStatus::Quiet, None, true));
}

#[test]
fn rows_are_ordered_by_group_then_date_then_name() {
    let s = store();
    let t = |name: &str, step_: Option<(&str, Option<&str>)>, days: i64| {
        let t = seed(&s, name);
        filed(&s, &t, "email", None, NOW - days * DAY_MS, "x");
        if let Some((dir, due)) = step_ {
            step(&s, &t, &format!("{name} item"), dir, "meeting", due);
        }
    };
    t("quiet b", None, 12);
    t("Quiet a", None, 30);
    t("track plain", None, 1);
    t("track dated", Some(("mine", Some("2026-11-20"))), 1);
    t("waiting", Some(("owed", None)), 1);
    t("soon 11", Some(("mine", Some("2026-11-11"))), 1);
    t("soon 08", Some(("mine", Some("2026-11-08"))), 1);
    t("late 07", Some(("mine", Some("2026-11-07"))), 1);
    t("late 01", Some(("mine", Some("2026-11-01"))), 1);
    t("Zulu", Some(("owed", None)), 1);
    event(&s, "z#1", NOW + HOUR, "Zulu call");
    t("Yankee", None, 1);
    event(&s, "y#1", NOW + 2 * HOUR, "Yankee call");
    t("Tango", None, 1);
    event(&s, "t#1", NOW + 24 * HOUR, "Tango call");
    let names: Vec<String> = threads(&s).rows.into_iter().map(|r| r.topic.name).collect();
    assert_eq!(names, [
        "late 01", "late 07", "soon 08", "soon 11", "Zulu", "Yankee", "waiting",
        "Tango", "track dated", "track plain", "Quiet a", "quiet b",
    ]);
}

#[test]
fn marks_by_kind_and_day() {
    let s = store();
    let t = seed(&s, "Acme");
    let at = |days: i64| NOW - days * DAY_MS;
    // Two emails and an episode on one day; the newest names the mark.
    filed(&s, &t, "email", None, at(2), "Old subject");
    filed(&s, &t, "email", None, at(2) + HOUR, "New subject");
    let ep = |hidden: i64| {
        sql(&s, "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms, hidden) VALUES ('me','a','Doc',1,2,1,1,1,'summarized',1,1,?1)", [hidden])
    };
    let shown = ep(0);
    filed(&s, &t, "episode", Some(shown), at(2), "Doc");
    filed(&s, &t, "episode", Some(ep(1)), at(0), "Hidden");
    // Eight days ago is outside; the first moment of the seventh day is in.
    filed(&s, &t, "email", None, at(8), "Outside");
    let (start, _) = window(&utc(), NOW);
    filed(&s, &t, "email", None, start, "Edge");
    // Removed from the topic.
    let gone = filed(&s, &t, "email", None, at(1), "Removed");
    sql(&s, "UPDATE topic_member SET origin = 'removed' WHERE source_id = ?1", [gone]);
    // Coming, twice on one day, and due dates.
    event(&s, "a#1", NOW + 2 * DAY_MS, "Acme one");
    event(&s, "b#1", NOW + 2 * DAY_MS + HOUR, "Acme two");
    step(&s, &t, "late", "mine", "meeting", Some("2026-11-06"));
    step(&s, &t, "check me", "mine", "episode", Some("2026-11-10"));
    step(&s, &t, "beyond", "mine", "meeting", Some("2026-11-16"));
    step(&s, &t, "last day", "owed", "meeting", Some("2026-11-15"));

    let r = row(&s, &t);
    use MarkKind::*;
    assert_eq!(marks(&r), [
        ("2026-11-01", Email, 1),
        ("2026-11-06", Due, 1),
        ("2026-11-06", ScreenWork, 1),
        ("2026-11-06", Email, 2),
        ("2026-11-10", Due, 1),
        ("2026-11-10", NextMeeting, 2),
        ("2026-11-15", Due, 1),
    ]);
    assert_eq!(r.marks[3].title, "New subject");
    assert_eq!(r.marks[2].open, Some(OpenTarget { window: "episode-detail".into(), id: shown }));
    let tones: Vec<_> = r.marks.iter().filter_map(|m| m.tone).collect();
    assert_eq!(tones, [DueState::Overdue, DueState::Later, DueState::Later]);
    assert_eq!(r.last_activity_unix_ms, Some(at(2) + HOUR), "not the hidden or removed ones");
    assert_eq!(r.last_contact_unix_ms, Some(at(2) + HOUR));
}

#[test]
fn a_meeting_its_event_and_its_slides_are_one() {
    let s = store();
    let t = seed(&s, "Acme");
    let start = NOW - DAY_MS;
    let mid = meeting(&s, "me", start + 5 * MIN_MS, "Acme weekly");
    filed(&s, &t, "meeting", Some(mid), start + 5 * MIN_MS, "Acme weekly");
    let ev = event(&s, "w#1", start, "Weekly");
    filed(&s, &t, "calendar_event", Some(ev), start, "Weekly");
    for n in 0..3 {
        let slide = sql(&s, "INSERT INTO items (device_id, kind, ts_unix_ms, body_text, thread_id) VALUES ('me', 'snapshot', ?1, 'x', ?2)", params![start + n * MIN_MS, mid]);
        filed(&s, &t, "snapshot", Some(slide), start + (10 + n) * MIN_MS, "Slide");
    }
    let r = row(&s, &t);
    assert_eq!(marks(&r), [("2026-11-07", MarkKind::Meeting, 1)]);
    assert_eq!(r.marks[0].open, Some(OpenTarget { window: "meeting-detail".into(), id: mid }));
    // Same title much later is another meeting; an unrecorded event counts too.
    let ev = event(&s, "x#1", start + 3 * HOUR, "Acme weekly");
    filed(&s, &t, "calendar_event", Some(ev), start + 3 * HOUR, "Acme weekly");
    assert_eq!(marks(&row(&s, &t)), [("2026-11-07", MarkKind::Meeting, 2)]);
    // Slides alone still say the meeting took place.
    let u = seed(&s, "Beta");
    let mid = meeting(&s, "me", start, "Beta review");
    let slide = sql(&s, "INSERT INTO items (device_id, kind, ts_unix_ms, body_text, thread_id) VALUES ('me', 'snapshot', ?1, 'x', ?2)", params![start, mid]);
    filed(&s, &u, "snapshot", Some(slide), start + HOUR, "Slide");
    let r = row(&s, &u);
    assert_eq!((marks(&r), r.marks[0].title.as_str()), (vec![("2026-11-07", MarkKind::Meeting, 1)], "Beta review"));
}

#[test]
fn every_occurrence_of_a_repeating_event_is_marked() {
    let s = store();
    let t = seed(&s, "Acme");
    let at = |days: i64| NOW - days * DAY_MS;
    let ids: Vec<i64> = (1..=3)
        .map(|d| event(&s, &format!("daily_2026110{}T170000Z#{d}", 8 - d), at(d), "Standup"))
        .collect();
    // Filed once, at the newest occurrence, as the indexer does.
    let sid = filed(&s, &t, "calendar_event", Some(ids[0]), at(1), "Standup");
    sql(&s, "INSERT INTO topic_series (series_key, source_id) VALUES ('google_calendar:daily', ?1)", [sid]);
    use MarkKind::Meeting;
    let all = [("2026-11-05", Meeting, 1), ("2026-11-06", Meeting, 1), ("2026-11-07", Meeting, 1)];
    assert_eq!(marks(&row(&s, &t)), all);
    // One was cancelled.
    sql(&s, "UPDATE items SET flags = '{\"removed\":true,\"changed_at\":1}' WHERE id = ?1", [ids[1]]);
    assert_eq!(marks(&row(&s, &t)), [all[0], all[2]]);
}

/// US Eastern around 2026-11-01, when 2:00 became 1:00.
#[derive(Clone, Debug)]
struct Eastern;

impl TimeZone for Eastern {
    type Offset = FixedOffset;
    fn from_offset(_: &FixedOffset) -> Self {
        Eastern
    }
    fn offset_from_local_date(&self, d: &NaiveDate) -> chrono::LocalResult<FixedOffset> {
        self.offset_from_local_datetime(&d.and_time(NaiveTime::MIN))
    }
    fn offset_from_local_datetime(&self, l: &NaiveDateTime) -> chrono::LocalResult<FixedOffset> {
        let (summer, winter) = (FixedOffset::west_opt(4 * 3600).unwrap(), FixedOffset::west_opt(5 * 3600).unwrap());
        let one: NaiveDateTime = "2026-11-01T01:00:00".parse().unwrap();
        let two: NaiveDateTime = "2026-11-01T02:00:00".parse().unwrap();
        if *l < one {
            chrono::LocalResult::Single(summer)
        } else if *l < two {
            chrono::LocalResult::Ambiguous(summer, winter)
        } else {
            chrono::LocalResult::Single(winter)
        }
    }
    fn offset_from_utc_date(&self, d: &NaiveDate) -> FixedOffset {
        self.offset_from_utc_datetime(&d.and_time(NaiveTime::MIN))
    }
    fn offset_from_utc_datetime(&self, u: &NaiveDateTime) -> FixedOffset {
        let change: NaiveDateTime = "2026-11-01T06:00:00".parse().unwrap();
        FixedOffset::west_opt(if *u < change { 4 } else { 5 } * 3600).unwrap()
    }
}

#[test]
fn days_are_local_across_a_clock_change() {
    let ms = |t: &str| t.parse::<DateTime<chrono::Utc>>().unwrap().timestamp_millis();
    let now = ms("2026-11-03T17:00:00Z");
    let (start, end) = window(&Eastern, now);
    assert_eq!((start, end), (ms("2026-10-27T04:00:00Z"), ms("2026-11-11T05:00:00Z")));
    let s = store();
    let t = seed(&s, "Acme");
    // The change day is 25 hours long: both of these are on it, and neither neighbor is.
    for at in ["2026-11-01T03:59:00Z", "2026-11-01T04:00:00Z", "2026-11-02T04:59:00Z", "2026-11-02T05:00:00Z"] {
        filed(&s, &t, "email", None, ms(at), at);
    }
    let r = &s.client_threads_in(&Eastern, start, end, now).unwrap().rows[0];
    use MarkKind::Email;
    assert_eq!(marks(r), [("2026-10-31", Email, 1), ("2026-11-01", Email, 2), ("2026-11-02", Email, 1)]);
    // "Today" is the local date: 11 PM Eastern on the 3rd is already the 4th in UTC.
    let late = ms("2026-11-04T04:00:00Z");
    step(&s, &t, "due today", "mine", "meeting", Some("2026-11-03"));
    let at = |tz: &dyn Fn() -> ThreadStatus| tz();
    assert_eq!(at(&|| s.client_threads_in(&Eastern, start, end, late).unwrap().rows[0].status), ThreadStatus::DueSoon);
    assert_eq!(at(&|| s.client_threads_in(&utc(), start, end, late).unwrap().rows[0].status), ThreadStatus::Overdue);
}

#[test]
fn excluded_and_steps_follow_merges() {
    let s = store();
    let (keep, gone) = (seed(&s, "Acme"), seed(&s, "Acme Corp"));
    filed(&s, &keep, "email", None, NOW - HOUR, "x");
    step(&s, &gone, "send it", "mine", "meeting", None);
    let on = ClientControl { exclude_hosted: true, keep_months: None };
    s.set_client_control(&gone.key, &on).unwrap();
    assert!(!row(&s, &keep).excluded);
    s.merge_topics(keep.topic_id, gone.topic_id).unwrap();
    let r = row(&s, &keep);
    assert_eq!((r.excluded, r.you_owe), (true, 1));
    assert_eq!(threads(&s).named_topics, 1);
    // A merged id opens the survivor; an unknown one, nothing.
    let d = s.client_thread_detail_in(&utc(), gone.topic_id, NOW).unwrap().unwrap();
    assert_eq!(d.row, r);
    assert!(s.client_thread_detail_in(&utc(), 999, NOW).unwrap().is_none());
}

#[test]
fn detail_lists_counted_items_and_the_same_row() {
    let s = store();
    let t = seed(&s, "Acme");
    filed(&s, &t, "email", None, NOW - HOUR, "x");
    step(&s, &t, "no date", "mine", "meeting", None);
    step(&s, &t, "later", "mine", "email", Some("2026-11-20"));
    step(&s, &t, "check it", "mine", "episode", Some("2026-11-01"));
    step(&s, &t, "overdue", "mine", "email", Some("2026-11-02"));
    step(&s, &t, "not vouched", "mine", "email", None);
    step(&s, &t, "theirs", "owed", "meeting", None);
    let d = s.client_thread_detail_in(&utc(), t.topic_id, NOW).unwrap().unwrap();
    assert_eq!(d.row, row(&s, &t));
    let list = |v: &[ThreadItem]| v.iter().map(|i| (i.text.clone(), i.due_state)).collect::<Vec<_>>();
    assert_eq!(list(&d.you_owe), [
        ("overdue".into(), DueState::Overdue),
        ("later".into(), DueState::Later),
        ("check it".into(), DueState::Check),
        ("no date".into(), DueState::None),
    ]);
    assert_eq!(list(&d.owed_to_you), [("theirs".into(), DueState::None)]);
    assert_eq!((d.row.you_owe, d.row.owed_to_you, d.row.to_review), (4, 1, 1));
    // Done, dismissed and corrected where they are shown.
    s.apply_step_action("overdue", &StepAction::Done).unwrap();
    s.apply_step_action("later", &StepAction::Dismiss { reason: "not_mine".into() }).unwrap();
    s.apply_step_action("check it", &StepAction::Edit { text: "check it".into(), due_date: Some("2026-11-09".into()) }).unwrap();
    let r = row(&s, &t);
    assert_eq!((r.status, r.you_owe, r.due_date.as_deref()), (ThreadStatus::DueSoon, 2, Some("2026-11-09")));
}

#[test]
fn checking_off_an_action_item_silences_copies_asked_before_it() {
    let s = store();
    let t = seed(&s, "Acme");
    let mid = meeting(&s, "me", NOW - 5 * DAY_MS, "Sync");
    let sid = filed(&s, &t, "meeting", Some(mid), NOW - 5 * DAY_MS, "Sync");
    // Checked off an hour ago; the step row itself last changed five days ago.
    sql(&s, "INSERT INTO meeting_action_item (meeting_id, text, completed, order_index, source, created_unix_ms, updated_unix_ms) VALUES (?1, 'Send the SOW', 1, 0, 'llm', 0, ?2)", params![mid, NOW - HOUR]);
    let key = format!("meeting:x#h{}", crate::topics::step_text::step_hash("Send the SOW"));
    sql(&s, "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, asked_at_unix_ms, status, updated_at_unix_ms, source_id) VALUES (?1, ?2, 'meeting:x', 'meeting', 'Sync', 'Send the SOW', 'mine', ?3, 'open', ?3, ?4)", params![key, t.key, NOW - 5 * DAY_MS, sid]);
    step(&s, &t, "send the SOW", "mine", "meeting", None); // asked a day ago
    assert_eq!(row(&s, &t).you_owe, 0);
    sql(&s, "UPDATE topic_step SET asked_at_unix_ms = ?1 WHERE key = 'send the SOW'", [NOW]);
    assert_eq!(row(&s, &t).you_owe, 1, "asked again since");
}

fn all_filed(s: &Store) -> Filed {
    let ids = s.live_topic_refs().unwrap().iter().map(|t| t.0.topic_id).collect();
    Filed::load(&s.conn, &ids).unwrap()
}

/// The counts on a row are the topic page's items less "To review", and the next meeting is
/// matched as the page matches it.
#[test]
fn rows_agree_with_the_topic_page() {
    let f = crate::topics::fixture::build(false);
    let s = &f.store;
    let now = 1_780_000_000_000 + 45 * DAY_MS;
    let topics: Vec<TopicRef> = ["Acme Q3 Pricing", "Q4 Board Deck", "Kitchen Remodel", "Pricing Psychology"].map(|n| seed(s, n)).into();
    crate::topics::run_topic_batch(s, 500).unwrap();
    for (n, t) in topics.iter().enumerate() {
        for (m, kind) in ["email", "meeting", "episode"].into_iter().enumerate() {
            let due = (m == n % 3).then_some("2026-07-20");
            step(s, t, &format!("{kind} {n} alpha beta"), if m == 1 { "owed" } else { "mine" }, kind, due);
        }
    }
    let ev = |ext: &str, hours: i64, title: &str, who: &str| {
        sql(s, "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, external_id) VALUES ('d', 'calendar_event', 'gcal', ?1, json_array(?2), ?3, '', ?4)", params![now + hours * HOUR, who, title, ext]);
    };
    ev("a#1", 1, "Catch up", "sarah@acme.com");
    ev("b#1", 2, "Kitchen Remodel tiles", "x@y.com");
    ev("c#1", 3, "Numbers", "Diane Chen <diane@sequelvc.com>");
    ev("d#1", 4, "Dentist", "nobody@nowhere.com");

    let tz = Local;
    let (start, end) = window(&tz, now);
    let list = s.client_threads_in(&tz, start, end, now).unwrap();
    let mut checked = 0;
    for r in &list.rows {
        let p = s.topic_page(r.topic.topic_id, now).unwrap().unwrap();
        let n = |v: &[crate::topics::page::StepView], c: bool| v.iter().filter(|x| x.counted == c).count() as i64;
        assert_eq!(r.you_owe, n(&p.you_owe, true), "{}", r.topic.name);
        assert_eq!(r.owed_to_you, n(&p.owed_to_you, true));
        assert_eq!(r.to_review, n(&p.you_owe, false) + n(&p.owed_to_you, false));
        assert_eq!(
            r.next_meeting.as_ref().map(|m| (&m.title, m.start_unix_ms)),
            p.next_meeting.as_ref().map(|m| (&m.title, m.start_unix_ms)),
        );
        checked += r.next_meeting.is_some() as i32;
    }
    assert_eq!(list.rows.len(), 4);
    assert!(checked >= 3, "events matched by name and by person");
    // The two ways of matching agree for every topic and event.
    let events = upcoming_events_until(&s.conn, now, end, 200).unwrap();
    let of = topics_of_events(&s.conn, &events, &all_filed(s)).unwrap();
    for t in &topics {
        for (e, of) in events.iter().zip(&of) {
            let hit = next_event_in(&s.conn, t.topic_id, std::slice::from_ref(e)).unwrap().is_some();
            assert_eq!(hit, of.contains(&t.topic_id), "{} / {}", t.name, e.title);
        }
    }
}

#[test]
fn json_is_snake_case_and_round_trips() {
    let s = store();
    let t = seed(&s, "Acme");
    filed(&s, &t, "email", None, NOW - HOUR, "x");
    step(&s, &t, "late", "mine", "email", Some("2026-11-06"));
    let d = s.client_thread_detail_in(&utc(), t.topic_id, NOW).unwrap().unwrap();
    let json = serde_json::to_value(&d).unwrap();
    assert_eq!((&json["row"]["status"], &json["row"]["marks"][0]["kind"], &json["row"]["marks"][0]["tone"]), (&"overdue".into(), &"due".into(), &"overdue".into()));
    assert_eq!(serde_json::from_value::<ClientThreadDetail>(json).unwrap(), d);
    assert!(RELEASED);
}

// ---- The phones' list ----

fn publish(s: &Store, now: i64) -> usize {
    s.publish_topic_page_snapshots_in(&utc(), "Mac", now, true).unwrap()
}

/// `to` receives every page `from` holds, as a sync does.
fn send(from: &Store, to: &Store, now: i64) {
    for snap in from.topic_page_snapshots().unwrap() {
        let wire = serde_json::to_vec(&snap).unwrap();
        to.apply_synced_topic_page_snapshot(&serde_json::from_slice(&wire).unwrap(), now).unwrap();
    }
}

fn phone_rows(s: &Store, now: i64) -> Vec<PhoneThreadRow> {
    s.client_threads_phone_in(&utc(), now).unwrap().rows
}

/// The parts a phone's row shares with a computer's.
fn as_phone(r: ThreadRow) -> PhoneThreadRow {
    PhoneThreadRow {
        topic_key: r.topic.key,
        name: r.topic.name,
        kind: r.kind,
        status: Some(r.status),
        overdue: r.overdue,
        due_date: r.due_date,
        quiet_days: r.quiet_days,
        quiet_here_only: r.quiet_here_only,
        you_owe: r.you_owe,
        owed_to_you: r.owed_to_you,
        excluded: r.excluded,
        next_meeting: r
            .next_meeting
            .map(|m| PhoneMeeting { title: m.title, start_unix_ms: m.start_unix_ms }),
    }
}

/// A store with a client in every status, some with meetings, one excluded, one too old.
fn every_status() -> Store {
    let s = store();
    let t = |name: &str, days: i64, items: &[(&str, &str, Option<&str>)]| {
        let t = seed(&s, name);
        filed(&s, &t, "email", None, NOW - days * DAY_MS, "x");
        for (n, (dir, kind, due)) in items.iter().enumerate() {
            step(&s, &t, &format!("{name} {n} {}", ["alpha", "beta", "gamma"][n]), dir, kind, *due);
        }
        t
    };
    t("Late", 1, &[("mine", "email", Some("2026-11-02")), ("mine", "email", Some("2026-11-20"))]);
    t("Later", 1, &[("owed", "email", Some("2026-11-07"))]);
    t("Soon", 1, &[("mine", "email", Some("2026-11-11"))]);
    t("Waits", 1, &[("owed", "meeting", None)]);
    t("Screen", 1, &[("mine", "episode", Some("2026-11-01"))]);
    t("Dated", 1, &[("mine", "email", Some("2026-12-01"))]);
    t("Today", 12, &[]);
    event(&s, "a#1", NOW + HOUR, "Today call");
    t("Week", 12, &[]);
    event(&s, "b#1", NOW + 6 * DAY_MS, "Week review");
    let quiet = t("Quiet", 12, &[]);
    s.set_client_control(&quiet.key, &ClientControl { exclude_hosted: true, keep_months: None }).unwrap();
    t("Gone", 61, &[("mine", "meeting", Some("2026-11-01"))]);
    s
}

#[test]
fn a_phone_shows_the_computers_rows() {
    let s = every_status();
    let phone = store();
    assert_eq!(publish(&s, NOW), 10);
    send(&s, &phone, NOW);
    let want: Vec<PhoneThreadRow> = threads(&s).rows.into_iter().map(as_phone).collect();
    assert_eq!(want.len(), 9);
    assert_eq!(phone_rows(&phone, NOW), want);
    assert!(phone_rows(&phone, NOW).iter().any(|r| r.excluded));
}

#[test]
fn a_phone_judges_at_the_time_of_reading() {
    let s = every_status();
    let phone = store();
    publish(&s, NOW);
    send(&s, &phone, NOW);
    let read = |days: i64| {
        let rows = phone_rows(&phone, NOW + days * DAY_MS);
        move |name: &str| rows.iter().find(|r| r.name == name).cloned()
    };
    let four = read(4);
    let soon = four("Soon").unwrap();
    assert_eq!((soon.status, soon.overdue, soon.due_date), (Some(ThreadStatus::Overdue), 1, None));
    // Its meeting has taken place, which is activity.
    let met = four("Today").unwrap();
    assert_eq!((met.status, met.next_meeting), (Some(ThreadStatus::OnTrack), None));
    let eleven = read(11);
    let met = eleven("Today").unwrap();
    assert_eq!((met.status, met.quiet_days), (Some(ThreadStatus::Quiet), Some(11)));
    // After 60 days without a word nothing counts and there is no row.
    assert!(read(59)("Late").is_some());
    assert!(read(60)("Late").is_none());
}

/// A page as the phones read it before there was a summary (serde ignores what it doesn't know).
#[derive(Deserialize)]
struct PreviousSnapshot {
    topic_key: String,
    you_owe: Vec<serde_json::Value>,
    recent_total: i64,
    built_by: String,
}

#[test]
fn old_pages_and_old_readers_still_work() {
    let s = store();
    let t = seed(&s, "Acme");
    filed(&s, &t, "email", None, NOW - HOUR, "x");
    step(&s, &t, "late", "mine", "email", Some("2026-11-06"));
    // Switched off: the page is the one of before, byte for byte in its fields.
    assert_eq!(s.publish_topic_page_snapshots_in(&utc(), "Mac", NOW, false).unwrap(), 1);
    let old = serde_json::to_string(&s.topic_page_snapshot(&t.key).unwrap().unwrap()).unwrap();
    assert!(!old.contains("threads"), "{old}");
    assert_eq!(serde_json::from_str::<TopicPageSnapshot>(&old).unwrap().threads, None);
    // A page with a summary, on a reader that knows none.
    assert_eq!(publish(&s, NOW + 10 * MIN_MS), 1, "a page gains its summary");
    let new = serde_json::to_string(&s.topic_page_snapshot(&t.key).unwrap().unwrap()).unwrap();
    assert!(new.contains("\"threads\""));
    let read: PreviousSnapshot = serde_json::from_str(&new).unwrap();
    assert_eq!((read.topic_key, read.you_owe.len(), read.recent_total, read.built_by.as_str()), (t.key, 1, 1, "Mac"));
    // A summary with a field missing still reads.
    let part: ThreadSummary = serde_json::from_str(r#"{"you_owe":2}"#).unwrap();
    assert_eq!((part.you_owe, part.last_activity_unix_ms), (2, None));
}

#[test]
fn a_client_whose_computer_has_not_updated_is_last_without_a_status() {
    let (updated, before, phone) = (store(), store(), store());
    let quiet = seed(&updated, "Zeta");
    filed(&updated, &quiet, "email", None, NOW - 20 * DAY_MS, "x");
    publish(&updated, NOW);
    let t = seed(&before, "Acme");
    step(&before, &t, "late", "mine", "email", Some("2026-11-06"));
    before.publish_topic_page_snapshots_in(&utc(), "PC", NOW, false).unwrap();
    send(&updated, &phone, NOW);
    send(&before, &phone, NOW);
    let rows = phone_rows(&phone, NOW);
    let got: Vec<_> = rows.iter().map(|r| (r.name.as_str(), r.status)).collect();
    assert_eq!(got, [("Zeta", Some(ThreadStatus::Quiet)), ("Acme", None)]);
    assert_eq!((rows[1].overdue, rows[1].you_owe, &rows[1].due_date), (0, 0, &None));
}

#[test]
fn a_quieter_computer_does_not_undo_a_busier_one() {
    let (busy, quiet, phone) = (store(), store(), store());
    quiet.set_own_device_id("other");
    let t = seed(&busy, "Acme");
    filed(&busy, &t, "email", None, NOW - HOUR, "x");
    let seeds = |s: &Store, key: &str| {
        let t = seed(s, "Acme");
        sql(s, "UPDATE topic_seed SET key = ?1 WHERE key = ?2", params![key, t.key]);
        TopicRef { key: key.into(), ..t }
    };
    let q = seeds(&quiet, &t.key);
    filed(&quiet, &q, "calendar_event", None, NOW - 30 * DAY_MS, "old");
    let last = |s: &Store| {
        let snap = s.topic_page_snapshot(&t.key).unwrap().unwrap();
        (snap.built_by, snap.threads.unwrap().last_activity_unix_ms)
    };
    let send_as = |s: &Store, name: &str, now: i64| {
        s.publish_topic_page_snapshots_in(&utc(), name, now, true).unwrap()
    };
    let at = |n: i64| NOW + n * 10 * MIN_MS;

    assert_eq!(send_as(&quiet, "Quiet", at(0)), 1);
    assert_eq!(send_as(&busy, "Busy", at(1)), 1);
    send(&busy, &quiet, at(1));
    let known = |s: &Store| has_other_device(s).unwrap();
    assert!(known(&quiet) && !known(&busy));
    // What it pulled does not make its own page due, or it would replace the fuller one.
    assert_eq!(send_as(&quiet, "Quiet", at(2)), 0);
    assert_eq!(last(&quiet), ("Busy".into(), Some(NOW - HOUR)));
    // When its own page changes, it goes out with the later activity.
    step(&quiet, &q, "send it", "mine", "meeting", None);
    assert_eq!(send_as(&quiet, "Quiet", at(3)), 1);
    assert_eq!(last(&quiet), ("Quiet".into(), Some(NOW - HOUR)));
    assert!(known(&quiet), "its own page replaced the only one that came from elsewhere");
    send(&quiet, &phone, at(3));
    assert_eq!(phone_rows(&phone, at(3))[0].status, Some(ThreadStatus::OnTrack));
    // Again, now from its own stored page; and both settle.
    step(&quiet, &q, "call them", "mine", "meeting", None);
    assert_eq!(send_as(&quiet, "Quiet", at(4)), 1);
    assert_eq!(last(&quiet).1, Some(NOW - HOUR));
    send(&quiet, &busy, at(4));
    assert_eq!((send_as(&busy, "Busy", at(5)), send_as(&quiet, "Quiet", at(5))), (0, 0));
}

#[test]
fn a_summary_is_capped_and_never_cut() {
    use crate::topics::snapshot::SNAPSHOT_MAX_BYTES;
    let s = store();
    let t = seed(&s, "Acme");
    for n in 0..300 {
        filed(&s, &t, "email", None, NOW - HOUR - n, &"t".repeat(200));
    }
    for n in 0..70i64 {
        let due = (day_of(&utc(), NOW) + Days::new(n as u64)).to_string();
        let text = format!("item {n} {}", "word ".repeat(90));
        step(&s, &t, &text, "mine", "email", Some(&due));
    }
    publish(&s, NOW);
    let snap = s.topic_page_snapshot(&t.key).unwrap().unwrap();
    assert!(snap.truncated && snap.you_owe.len() < 70);
    assert!(serde_json::to_vec(&snap).unwrap().len() <= SNAPSHOT_MAX_BYTES);
    let sum = snap.threads.unwrap();
    assert_eq!((sum.you_owe, sum.due_dates.len()), (70, 50));
    assert_eq!((sum.due_dates[0].as_str(), sum.due_dates[49].as_str()), ("2026-11-08", "2026-12-27"));
}

/// The plan's speed limit: 50 named topics, 5,000 steps (two topics with 300 and 200),
/// 100,000 sources. Run alone, in a release build:
/// `cargo test --release -p memory --lib threads::tests::speed -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run alone in a release build"]
fn speed() {
    let dir = tempfile::tempdir().unwrap();
    let s = Store::open(&dir.path().join("t.db"), dir.path()).unwrap();
    s.set_own_device_id("me");
    let topics: Vec<TopicRef> = (0..50).map(|n| seed(&s, &format!("Client{n:02}"))).collect();
    s.conn.execute_batch("BEGIN").unwrap();
    let words = ["send", "review", "draft", "budget", "contract", "notes", "slides", "invoice", "plan", "agenda", "report", "summary"];
    let people: Vec<i64> = (0..500)
        .map(|n| sql(&s, "INSERT INTO entity (kind, key, display, updated_at_unix_ms) VALUES ('person', ?1, ?1, 0)", [format!("email:p{n}@x.com")]))
        .collect();
    let (mut mails, mut meets) = (vec![], vec![]);
    for n in 0..100_000i64 {
        // Two years; four in five are filed under a named topic.
        let ts = NOW - n * (730 * DAY_MS / 100_000);
        let title = format!("Item {n}");
        let (kind, id) = match n % 20 {
            0 => ("meeting", meeting(&s, "me", ts, &title)),
            1 => ("calendar_event", event(&s, &format!("ev{n}#{n}"), ts, &title)),
            2..=11 => ("email", sql(&s, "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, refs, external_id) VALUES ('me', 'email', 'gmail', ?1, json_array('Ana <ana@x.com>'), ?2, 'body', ?3, ?4)", params![ts, title, format!("{{\"gmail_thread_id\":\"t{n}\",\"account_email\":\"me@x.com\"}}"), format!("m{n}")])),
            _ => ("episode", sql(&s, "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, status, created_at_unix_ms, updated_at_unix_ms) VALUES ('me','a',?1,?2,?2,1,1,1,'summarized',1,1)", params![title, ts])),
        };
        if kind == "email" {
            sql(&s, "INSERT INTO threads (source, external_thread_id, account_email, subject, message_count, last_activity_ts_unix_ms, last_message_from, status, created_at_unix_ms, updated_at_unix_ms) VALUES ('gmail', ?1, 'me@x.com', 's', 1, ?2, 'ana@x.com', 'done', 0, 0)", params![format!("t{n}"), ts]);
        }
        let sid = source(&s, kind, Some(id), ts, &title);
        for k in 0..3 {
            sql(&s, "INSERT OR IGNORE INTO entity_mention (entity_id, source_id) VALUES (?1, ?2)", params![people[((n * 7 + k * 131) % 500) as usize], sid]);
        }
        if n % 5 != 0 {
            file(&s, &topics[(n * 13 % 50) as usize], sid);
        }
        match kind {
            "email" => mails.push(sid),
            "meeting" => meets.push((sid, id)),
            _ => {}
        }
    }
    for n in 0..5_000usize {
        let t = match n {
            0..=299 => 0,
            300..=499 => 1,
            _ => 2 + n % 48,
        };
        let text = format!("{} the {} and {} for {}", words[n % 12], words[n / 12 % 12], words[n / 144 % 12], topics[t].name);
        let meeting = n % 3 == 0;
        let (sid, mid) = if meeting { meets[n % meets.len()] } else { (mails[n % mails.len()], 0) };
        if meeting {
            sql(&s, "INSERT INTO meeting_action_item (meeting_id, text, completed, order_index, source, created_unix_ms, updated_unix_ms) VALUES (?1, ?2, ?3, 0, 'llm', 0, 0)", params![mid, text, n % 2]);
        }
        let key = format!("k{n}#h{}", crate::topics::step_text::step_hash(&text));
        let status = ["open", "open", "done", "dismissed"][n % 4];
        let due = (n % 7 == 0).then(|| (day_of(&utc(), NOW) + chrono::Duration::days(n as i64 % 30 - 5)).to_string());
        sql(&s, "INSERT INTO topic_step (key, topic_key, source_key, source_kind, source_title, text, direction, asked_at_unix_ms, due_date, status, updated_at_unix_ms, source_id) VALUES (?1, ?2, 'x', ?3, 't', ?4, ?5, ?6, ?7, ?8, ?6, ?9)",
            params![key, topics[t].key, if meeting { "meeting" } else { "email" }, text, if n % 5 < 3 { "mine" } else { "owed" }, NOW - (n as i64 % 90) * DAY_MS, due, status, sid]);
    }
    for n in 0..80 {
        sql(&s, "INSERT INTO items (device_id, kind, source, ts_unix_ms, actors, title, body_text, external_id) VALUES ('me', 'calendar_event', 'google_calendar', ?1, json_array(?2, ?3), ?4, '', ?5)",
            params![NOW + n * 2 * HOUR, format!("p{n}@x.com"), format!("p{}@x.com", n * 5), if n % 2 == 0 { format!("Client{:02} call", n % 50) } else { "Catch up".into() }, format!("up{n}#1")]);
    }
    s.conn.execute_batch("COMMIT").unwrap();
    // Notes over the same two years, each filed under a client.
    for n in 0..2_000i64 {
        let ts = NOW - n * (730 * DAY_MS / 2_000);
        let id = s.create_note(&format!("Note {n}\nwhat was said"), "me", ts).unwrap().id;
        s.file_note(&id, &topics[(n % 50) as usize].key, ts).unwrap();
    }
    s.conn.execute_batch("ANALYZE; DROP TABLE IF EXISTS sqlite_stat1").ok();
    let time = |name: &str, f: &dyn Fn() -> usize| {
        let mut ms: Vec<f64> = (0..15)
            .map(|_| {
                let t = std::time::Instant::now();
                assert!(f() > 0);
                t.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        let first = ms[0];
        ms.sort_by(f64::total_cmp);
        println!("{name}: first {first:.1} ms, median {:.1} ms, slowest {:.1} ms", ms[7], ms[14]);
        ms[7]
    };
    let (start, end) = window(&utc(), NOW);
    let c = &s.conn;
    time("  steps", &|| load_steps(c, None).unwrap().len());
    let f = all_filed(&s);
    let src = sources(c, &f).unwrap();
    time("  filed", &|| all_filed(&s).0.len());
    time("  sources", &|| sources(c, &f).unwrap().len());
    time("  activity", &|| src.values().filter(|l| activity(c, l, NOW).unwrap().last.is_some()).count());
    time("  happened", &|| happened(c, &src, start, NOW).unwrap().len());
    let ev = upcoming_events_until(c, NOW, end, MAX_EVENTS).unwrap();
    time("  events", &|| upcoming_events_until(c, NOW, end, MAX_EVENTS).unwrap().len());
    time("  topics of events", &|| topics_of_events(c, &ev, &f).unwrap().len());
    // What counting (Task 2) adds to the Topics list with the switch off, and the rest of it.
    time("  list: steps of each topic", &|| {
        topics.iter().map(|t| crate::topics::page::steps(c, std::slice::from_ref(&t.key), true, day_of(&utc(), NOW)).unwrap().len()).sum()
    });
    time("  list: next meeting of each topic", &|| {
        topics.iter().filter(|t| next_event_in(c, t.topic_id, &ev).unwrap().is_some()).count()
    });
    time("client_thread_detail", &|| s.client_thread_detail_in(&utc(), topics[0].topic_id, NOW).unwrap().unwrap().you_owe.len());
    time("topic_page_list (switch off)", &|| s.topic_page_list(NOW).unwrap().len());
    let roots = root_keys(c).unwrap();
    let by_key = topics.iter().map(|t| (t.key.as_str(), t.topic_id)).collect();
    time("  filed notes", &|| filed_notes(c, &roots, &by_key).unwrap().len());
    for on in [false, true] {
        let _switch = Notes::set(on);
        let ms = time(if on { "client_threads, notes on" } else { "client_threads, notes off" }, &|| threads(&s).rows.len());
        if !cfg!(debug_assertions) {
            assert!(ms < 100.0, "client_threads took {ms:.1} ms (notes on: {on})");
        }
    }
}

/// Turns notes on or off for this test thread, and puts the build's own switch back after.
struct Notes;

impl Notes {
    fn set(on: bool) -> Self {
        NOTES.with(|c| c.set(Some(on)));
        Notes
    }
}

impl Drop for Notes {
    fn drop(&mut self) {
        NOTES.with(|c| c.set(None));
    }
}

fn note(s: &Store, t: &TopicRef, body: &str, at: i64) -> String {
    let id = s.create_note(body, "me", at).unwrap().id;
    s.file_note(&id, &t.key, at).unwrap();
    id
}

/// A client with one email `days` old.
fn mailed(s: &Store, name: &str, days: i64) -> TopicRef {
    let t = seed(s, name);
    filed(s, &t, "email", None, NOW - days * DAY_MS, "x");
    t
}

fn note_marks(r: &ThreadRow) -> Vec<(&str, i64, &str, Option<&str>)> {
    r.marks
        .iter()
        .filter(|m| m.kind == MarkKind::Note)
        .map(|m| (m.day.as_str(), m.count, m.title.as_str(), m.note_id.as_deref()))
        .collect()
}

#[test]
fn a_filed_note_is_a_mark_and_activity_and_not_contact() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 12);
    let before = row(&s, &t);
    assert_eq!(before.status, ThreadStatus::Quiet);
    note(&s, &t, "Morning thought\nmore", NOW - 2 * HOUR);
    let later = note(&s, &t, "\n  Call recap  \nmore", NOW - HOUR);
    let r = row(&s, &t);
    assert_eq!(note_marks(&r), [("2026-11-08", 2, "Call recap", Some(later.as_str()))]);
    let m = r.marks.iter().find(|m| m.kind == MarkKind::Note).unwrap();
    assert_eq!((m.at_unix_ms, &m.open, m.tone), (NOW - HOUR, &None, None));
    assert_eq!((r.status, r.quiet_days), (ThreadStatus::OnTrack, None));
    assert_eq!(r.last_activity_unix_ms, Some(NOW - HOUR));
    assert_eq!(r.last_contact_unix_ms, before.last_contact_unix_ms);
    assert_eq!(s.client_thread_detail_in(&utc(), t.topic_id, NOW).unwrap().unwrap().row, r);
}

#[test]
fn a_note_older_than_the_window_or_dated_ahead_has_no_mark() {
    let _on = Notes::set(true);
    let s = store();
    let (old, ahead) = (mailed(&s, "Acme", 40), mailed(&s, "Beta", 40));
    note(&s, &old, "nine days back", NOW - 9 * DAY_MS);
    note(&s, &ahead, "from a fast clock", NOW + HOUR);
    let r = row(&s, &old);
    assert_eq!((note_marks(&r), r.quiet_days, r.status), (vec![], None, ThreadStatus::OnTrack));
    let r = row(&s, &ahead);
    assert_eq!((note_marks(&r), r.quiet_days), (vec![], Some(40)));
}

#[test]
fn a_mark_follows_a_save_and_an_undo_without_an_index_run() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 12);
    let id = note(&s, &t, "First line", NOW - 2 * DAY_MS);
    s.save_note(&id, "Renamed\nbody", "me", NOW - HOUR).unwrap();
    let r = row(&s, &t);
    assert_eq!(note_marks(&r), [("2026-11-08", 1, "Renamed", Some(id.as_str()))]);
    assert_eq!(r.last_activity_unix_ms, Some(NOW - HOUR));
    s.delete_note(&id, "me", NOW - 2 * MIN_MS).unwrap();
    let gone = row(&s, &t);
    assert_eq!((note_marks(&gone), gone.status), (vec![], ThreadStatus::Quiet));
    s.restore_note(&id, "Renamed\nbody", "me", NOW - MIN_MS).unwrap();
    assert_eq!(note_marks(&row(&s, &t)).len(), 1);
}

#[test]
fn a_purged_or_unfiled_note_leaves_nothing() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 12);
    let before = row(&s, &t);
    let purged = note(&s, &t, "purged", NOW - HOUR);
    s.apply_note_purged(&crate::notes::NotePurgedRow { id: purged, forgotten_at_unix_ms: NOW }).unwrap();
    assert_eq!(row(&s, &t), before);
    let unfiled = note(&s, &t, "unfiled", NOW - HOUR);
    s.unfile_note(&unfiled, &t.key, NOW).unwrap();
    assert_eq!(row(&s, &t), before);
}

#[test]
fn a_note_follows_a_merge_and_counts_once() {
    let _on = Notes::set(true);
    let s = store();
    let (keep, gone) = (mailed(&s, "Acme", 12), mailed(&s, "Acme Inc", 12));
    let only = note(&s, &gone, "filed under the old one", NOW - DAY_MS);
    let both = note(&s, &gone, "filed under both", NOW - HOUR);
    s.file_note(&both, &keep.key, NOW).unwrap();
    s.merge_topics(keep.topic_id, gone.topic_id).unwrap();
    let r = row(&s, &keep);
    assert_eq!(
        note_marks(&r),
        [("2026-11-07", 1, "filed under the old one", Some(only.as_str())), ("2026-11-08", 1, "filed under both", Some(both.as_str()))]
    );
}

#[test]
fn a_note_does_not_revive_a_stale_clients_items() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 61);
    step(&s, &t, "old thing", "mine", "meeting", Some("2026-11-01"));
    note(&s, &t, "new today", NOW - HOUR);
    let r = row(&s, &t);
    assert_eq!((r.status, r.overdue, r.you_owe, r.to_review), (ThreadStatus::OnTrack, 0, 0, 0));
}

#[test]
fn with_notes_off_the_read_is_as_without_them() {
    let _off = Notes::set(false);
    let s = every_status();
    let before = (threads(&s), s.thread_summaries_in(&utc(), NOW).unwrap());
    for t in s.live_topic_refs().unwrap() {
        note(&s, &t.0, "new today", NOW - HOUR);
    }
    assert_eq!((threads(&s), s.thread_summaries_in(&utc(), NOW).unwrap()), before);
}

#[test]
fn a_phone_shows_a_computers_note_as_activity_without_its_text() {
    let _on = Notes::set(true);
    let (s, phone) = (store(), store());
    let t = mailed(&s, "Acme", 12);
    note(&s, &t, "Zorbline plan\nzorbbody", NOW - HOUR);
    publish(&s, NOW);
    let page = serde_json::to_string(&s.topic_page_snapshot(&t.key).unwrap().unwrap()).unwrap();
    assert!(!page.contains("orb"), "{page}");
    send(&s, &phone, NOW);
    let rows = phone_rows(&phone, NOW);
    assert_eq!(rows, threads(&s).rows.into_iter().map(as_phone).collect::<Vec<_>>());
    assert_eq!(rows[0].status, Some(ThreadStatus::OnTrack));
}

#[test]
fn a_computer_with_notes_off_keeps_the_note_activity_it_pulled() {
    let (on, off, phone) = (store(), store(), store());
    off.set_own_device_id("other");
    let t = mailed(&on, "Acme", 12);
    let other = seed(&off, "Acme");
    sql(&off, "UPDATE topic_seed SET key = ?1 WHERE key = ?2", params![t.key, other.key]);
    let other = TopicRef { key: t.key.clone(), ..other };
    filed(&off, &other, "email", None, NOW - 30 * DAY_MS, "old");
    let at = |n: i64| NOW + n * 10 * MIN_MS;
    let send_as = |s: &Store, notes: bool, n: i64| {
        let _switch = Notes::set(notes);
        s.publish_topic_page_snapshots_in(&utc(), if notes { "On" } else { "Off" }, at(n), true).unwrap()
    };
    {
        let _switch = Notes::set(true);
        note(&on, &t, "today", NOW - HOUR);
    }
    assert_eq!(send_as(&off, false, 0), 1);
    assert_eq!(send_as(&on, true, 1), 1);
    send(&on, &off, at(1));
    step(&off, &other, "send it", "owed", "meeting", None);
    assert_eq!(send_as(&off, false, 2), 1);
    send(&off, &phone, at(2));
    let got = &phone_rows(&phone, at(2))[0];
    assert_eq!((got.status, got.quiet_days, got.owed_to_you), (Some(ThreadStatus::Waiting), None, 1));
    let sum = off.topic_page_snapshot(&t.key).unwrap().unwrap().threads.unwrap();
    assert_eq!(sum.last_activity_unix_ms, Some(NOW - HOUR));
    send(&off, &on, at(2));
    assert_eq!((send_as(&on, true, 3), send_as(&off, false, 3)), (0, 0));
}

/// Reading later, a phone judges "active" by the latest activity, notes included, where a computer
/// does not count notes for that. So the phone can show items the computer has put under Older,
/// until that computer publishes again.
#[test]
fn a_note_and_the_sixty_day_rule_on_a_phone() {
    let _on = Notes::set(true);
    let (s, phone) = (store(), store());
    let t = mailed(&s, "Acme", 50);
    step(&s, &t, "late", "mine", "meeting", Some("2026-11-01"));
    note(&s, &t, "yesterday", NOW - DAY_MS);
    publish(&s, NOW);
    send(&s, &phone, NOW);
    let later = NOW + 15 * DAY_MS;
    let (start, end) = window(&utc(), later);
    let here = s.client_threads_in(&utc(), start, end, later).unwrap().rows[0].clone();
    let there = phone_rows(&phone, later)[0].clone();
    assert_eq!((here.you_owe, here.overdue), (0, 0));
    assert_eq!((there.you_owe, there.overdue), (1, 1));
    publish(&s, later + 10 * MIN_MS);
    send(&s, &phone, later + 10 * MIN_MS);
    assert_eq!(phone_rows(&phone, later + 10 * MIN_MS), [as_phone(here)]);
}

/// The summary's activity never goes back (see the publisher), so a phone keeps a deleted note's.
#[test]
fn a_phone_keeps_the_activity_of_a_note_deleted_after_it_was_sent() {
    let _on = Notes::set(true);
    let (s, phone) = (store(), store());
    let t = mailed(&s, "Acme", 12);
    let id = note(&s, &t, "today", NOW - HOUR);
    publish(&s, NOW);
    s.delete_note(&id, "me", NOW).unwrap();
    publish(&s, NOW + 10 * MIN_MS);
    send(&s, &phone, NOW + 10 * MIN_MS);
    assert_eq!(row(&s, &t).status, ThreadStatus::Quiet);
    assert_eq!(phone_rows(&phone, NOW + 10 * MIN_MS)[0].status, Some(ThreadStatus::OnTrack));
}

#[test]
fn an_excluded_clients_note_is_still_on_home() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 12);
    s.set_client_control(&t.key, &ClientControl { exclude_hosted: true, keep_months: None }).unwrap();
    let id = note(&s, &t, "private", NOW - HOUR);
    let r = row(&s, &t);
    assert!(r.excluded);
    assert_eq!(note_marks(&r), [("2026-11-08", 1, "private", Some(id.as_str()))]);
}

/// A conflict copy is a note filed like its original, as on the topic page.
#[test]
fn a_conflict_copy_counts_as_a_note() {
    let _on = Notes::set(true);
    let s = store();
    let t = mailed(&s, "Acme", 12);
    let id = note(&s, &t, "start", NOW - 3 * HOUR);
    s.save_note(&id, "from elsewhere", "other", NOW - 2 * HOUR).unwrap();
    let saved = s.save_note_from(&id, "start", "typed here", "me", NOW - HOUR).unwrap();
    assert!(matches!(saved, crate::notes::SavedFrom::Conflict { .. }));
    let r = row(&s, &t);
    assert_eq!(note_marks(&r), [("2026-11-08", 2, "typed here", Some(id.as_str()))]);
}
