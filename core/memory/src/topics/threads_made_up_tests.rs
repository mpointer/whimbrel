//! The switch and the made-up files that screens on every platform are built against.

use serde_json::Value;

use super::{made_up, switched_on, ClientThreadDetail, ClientThreads, ThreadStatus};

fn value(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn the_switch_is_off_unless_released_or_asked_for_in_a_debug_build() {
    assert!(!switched_on(false, true, None));
    assert!(!switched_on(false, true, Some("0")));
    assert!(switched_on(false, true, Some("1")));
    assert!(switched_on(false, true, Some("fixture")));
    assert!(!switched_on(false, false, Some("1")), "a release build ignores the variable");
    assert!(!switched_on(false, false, Some("fixture")));
    assert!(switched_on(true, false, None));
}

#[test]
fn only_fixture_asks_for_made_up_rows() {
    assert!(made_up::asked_for(Some("fixture")));
    assert!(!made_up::asked_for(Some("1")));
    assert!(!made_up::asked_for(None));
}

#[test]
fn the_files_parse_into_the_types_and_write_back_unchanged() {
    let rows: ClientThreads = serde_json::from_str(made_up::ROWS).unwrap();
    assert_eq!(serde_json::to_value(&rows).unwrap(), value(made_up::ROWS));
    let detail: ClientThreadDetail = serde_json::from_str(made_up::DETAIL).unwrap();
    assert_eq!(serde_json::to_value(&detail).unwrap(), value(made_up::DETAIL));
}

#[test]
fn the_files_agree_with_each_other_and_cover_every_status() {
    let rows = made_up::rows();
    assert_eq!(rows.named_topics, rows.rows.len() as i64);
    let statuses: Vec<_> = rows.rows.iter().map(|r| r.status).collect();
    assert_eq!(
        statuses,
        [
            ThreadStatus::Overdue,
            ThreadStatus::DueSoon,
            ThreadStatus::Waiting,
            ThreadStatus::OnTrack,
            ThreadStatus::Quiet
        ]
    );
    for row in &rows.rows {
        assert!(row.marks.windows(2).all(|m| m[0].at_unix_ms <= m[1].at_unix_ms), "oldest first");
    }
    let detail = made_up::detail(1).expect("the first row is the one opened");
    assert_eq!(detail.row, rows.rows[0]);
    assert_eq!(detail.you_owe.len() as i64, detail.row.you_owe);
    assert_eq!(detail.owed_to_you.len() as i64, detail.row.owed_to_you);
    for row in &rows.rows {
        let detail = made_up::detail(row.topic.topic_id).expect("every made-up client opens");
        assert_eq!(&detail.row, row);
        assert_eq!(detail.you_owe.len() as i64, row.you_owe);
        assert_eq!(detail.owed_to_you.len() as i64, row.owed_to_you);
    }
    assert!(made_up::detail(99).is_none());
}
