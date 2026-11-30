//! The Mac proof job's sample library (`examples/proof_seed.rs`) fills what the pictures need:
//! meetings with and without a transcript or a summary, conversations, routine output and
//! captured text. Runs on the plain store, like the library the job opens.

#[path = "../examples/proof_seed.rs"]
#[allow(dead_code)]
mod proof_seed;

use std::path::Path;

use memory::Store;

#[test]
fn seeds_every_state_the_pictures_need() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(&dir.path().join("core-memory.sqlite"), Path::new("")).unwrap();
    let now = chrono::Utc::now().timestamp_millis();
    let seed = proof_seed::seed(&store, dir.path(), now, 3);

    let meetings = store.recent_meetings(500).unwrap();
    // 12 specs plus 3 extras.
    assert_eq!(meetings.len(), 15);

    let featured = store.get_meeting(seed["featured_meeting_id"].as_i64().unwrap()).unwrap().unwrap();
    assert!(featured.summary_tldr.is_some());
    assert_eq!(featured.attendees.len(), 4);
    assert!(store.list_meeting_action_items(featured.id).unwrap().len() >= 5);
    assert!(store.get_transcript_segments_page(featured.id, 0, 100).unwrap().1 > 0);

    let summary_only = store.get_meeting(seed["summary_only_meeting_id"].as_i64().unwrap()).unwrap().unwrap();
    assert!(summary_only.summary_tldr.is_some());
    assert!(summary_only.transcript_path.is_none());
    assert_eq!(store.get_transcript_segments_page(summary_only.id, 0, 100).unwrap().1, 0);

    let transcript_only = store.get_meeting(seed["transcript_only_meeting_id"].as_i64().unwrap()).unwrap().unwrap();
    assert!(transcript_only.summary_tldr.is_none());
    assert!(store.get_transcript_segments_page(transcript_only.id, 0, 100).unwrap().1 > 0);

    assert!(store.list_conversations().unwrap().len() >= 3);
    assert_eq!(store.list_routines().unwrap().len(), 2);
    assert!(dir.path().join("proof-seed.json").exists());

    // Every meeting ended before "now", so Today never shows a recording that is still going.
    assert!(meetings.iter().all(|m| m.end_unix_ms.is_some_and(|e| e < now)));
}
