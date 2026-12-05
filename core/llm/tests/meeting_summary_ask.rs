//! Ask finds a fact that a meeting's summary holds, even when no single spoken line says it.
//!
//! A question about a meeting's subject ("the most important instrument of a pilot in Lantern
//! Command") is matched line by line against the transcript. Short lines from other meetings that
//! repeat the question's own words fill every transcript leg, and a meeting from weeks ago is
//! decayed below them, so the meeting that taught the answer never reached the prompt. Its summary
//! says what the meeting covered, so a summary is a source of its own.

use llm::{gather_and_assemble_context, ContextFilter, ContextItem};
use memory::{MeetingStatus, MeetingTrigger, NewMeeting, NewTranscriptSegment, Store};

const DAY: i64 = 24 * 60 * 60 * 1000;
const NOW: i64 = 2_000_000_000_000;
/// What the app passes as the context limit.
const ASK_LIMIT: usize = 5;
const QUESTION: &str =
    "What is the most important instrument of a pilot in Harbor Lantern Command?";

fn meeting(s: &Store, title: &str, start: i64, lines: &[&str]) -> i64 {
    let id = s
        .insert_meeting(&NewMeeting {
            device_id: "d".into(),
            start_unix_ms: start,
            end_unix_ms: Some(start + 60_000),
            title: title.into(),
            attendees: vec![],
            trigger: MeetingTrigger::Manual,
            audio_path: None,
            status: MeetingStatus::Completed,
        })
        .unwrap();
    let segments: Vec<NewTranscriptSegment> = lines
        .iter()
        .enumerate()
        .map(|(i, t)| NewTranscriptSegment {
            meeting_id: id,
            start_cs: i as i64 * 100,
            speaker_label: "Speaker 1".into(),
            text: (*t).into(),
        })
        .collect();
    s.insert_transcript_segments(&segments).unwrap();
    id
}

/// A library in which the answer is only in one old meeting's summary, and recent meetings repeat the
/// question's words in short lines.
fn library() -> (Store, i64) {
    let s = Store::open_in_memory().unwrap();
    let target = meeting(
        &s,
        "Lantern Instruments Overview",
        NOW - 18 * DAY,
        &[
            "Welcome everyone, let us start with the harbor logistics.",
            "Please add your name to the roster.",
        ],
    );
    s.update_meeting_summary(
        target,
        "Senior leads trained the new Lantern pilot crew on tide troubleshooting. They covered the Sextant browser plugin, the Marlin Toolkit skill in Harborpad, buoy log queries, and the chart replay history.",
        &["Harborpad is the main tooling for the dockside team.".to_string()],
        &[],
        &["Is the Marlin Toolkit the same kit that drives the beacons today?".to_string()],
        "p",
        "m",
    )
    .unwrap();
    for i in 0..10 {
        meeting(
            &s,
            &format!("Pilot sync {i}"),
            NOW - (1 + i) * DAY,
            &[
                "What is the most important thing for a pilot in Harbor Lantern Command?",
                "That is the most important instrument, I think, and what is the next one?",
                "Is the Harbor Lantern Command pilot the most important role of the crew?",
            ],
        );
    }
    (s, target)
}

fn summaries_of(items: &[ContextItem], meeting_id: i64) -> Vec<String> {
    items
        .iter()
        .filter_map(|i| match i {
            ContextItem::Transcript(t)
                if t.meeting_id == meeting_id && t.speaker_label == "summary" =>
            {
                Some(t.text.clone())
            }
            _ => None,
        })
        .collect()
}

#[test]
fn the_summary_of_the_meeting_that_covered_the_subject_reaches_the_prompt() {
    let (s, target) = library();
    let items = gather_and_assemble_context(
        &s,
        QUESTION,
        NOW,
        ASK_LIMIT,
        true,
        true,
        &ContextFilter::none(),
    );
    let found = summaries_of(&items, target);
    assert_eq!(
        found.len(),
        1,
        "the Lantern Instruments Overview summary is in the prompt"
    );
    assert!(
        found[0].contains("Marlin Toolkit"),
        "with its text: {}",
        found[0]
    );
}

#[test]
fn a_question_no_summary_is_about_adds_no_summary() {
    let (s, _) = library();
    let items = gather_and_assemble_context(
        &s,
        "Where did the quokka put the umbrella?",
        NOW,
        ASK_LIMIT,
        true,
        true,
        &ContextFilter::none(),
    );
    let n = items
        .iter()
        .filter(|i| matches!(i, ContextItem::Transcript(t) if t.speaker_label == "summary"))
        .count();
    assert_eq!(
        n, 0,
        "no summary is padded in when none matches the question's own words"
    );
}

#[test]
fn a_summary_is_meeting_content_and_stays_out_when_transcripts_are_not_allowed() {
    let (s, target) = library();
    let items = gather_and_assemble_context(
        &s,
        QUESTION,
        NOW,
        ASK_LIMIT,
        false,
        true,
        &ContextFilter::none(),
    );
    assert!(summaries_of(&items, target).is_empty());
}

#[test]
fn a_summary_of_a_google_calendar_meeting_stays_out_of_a_prompt_that_may_not_hold_google_data() {
    let (s, target) = library();
    s.set_meeting_calendar_source(target, memory::limited_use::CALENDAR_SOURCE_GOOGLE)
        .unwrap();
    let items = gather_and_assemble_context(
        &s,
        QUESTION,
        NOW,
        ASK_LIMIT,
        true,
        true,
        &ContextFilter::none(),
    );
    assert_eq!(summaries_of(&items, target).len(), 1, "retrieved");
    let barred = llm::limited_use::filter_context_in(&s, &items, false);
    assert!(
        summaries_of(&barred, target).is_empty(),
        "dropped for a link that may not receive Google data"
    );
    let allowed = llm::limited_use::filter_context_in(&s, &items, true);
    assert_eq!(
        summaries_of(&allowed, target).len(),
        1,
        "kept for one that may"
    );
}

#[test]
fn a_summary_of_an_excluded_clients_meeting_is_left_out_of_a_hosted_prompt() {
    let (s, target) = library();
    // The client is named in the meeting's title ("Lantern Instruments Overview").
    let client = s.create_seed_topic("Lantern", &[], None).unwrap();
    s.set_client_control(
        &client.key,
        &memory::topics::client_controls::ClientControl {
            exclude_hosted: true,
            keep_months: None,
        },
    )
    .unwrap();
    let filter = ContextFilter::load(&s);
    assert!(filter.is_active());
    let hosted = gather_and_assemble_context(&s, QUESTION, NOW, ASK_LIMIT, true, true, &filter);
    assert!(
        summaries_of(&hosted, target).is_empty(),
        "left out of what a hosted model gets"
    );
    let local = gather_and_assemble_context(
        &s,
        QUESTION,
        NOW,
        ASK_LIMIT,
        true,
        true,
        &ContextFilter::none(),
    );
    assert_eq!(
        summaries_of(&local, target).len(),
        1,
        "still there for a model on this computer"
    );
}
