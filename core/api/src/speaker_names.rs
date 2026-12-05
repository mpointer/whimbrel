//! Speaker names (docs/superpowers/specs/2026-11-05-speaker-names-design.md): naming a
//! meeting's speakers after diarization. Shared by the C-ABI (`core/ffi`) and the Windows shell.

use std::cell::Cell;

use memory::speaker_match::{
    eliminate, group_same_voice, match_by_voice, mean_voice, Assignment, Candidate, NameStatus,
    SAME_PERSON, STRONG_MATCH,
};
use memory::speaker_names::{person_key, Attendee, MeetingSpeaker};
use memory::Store;

use crate::RoutingConfig;

/// The `usage_log` / spend-cap route for the conversation step.
const ROUTE: &str = "speaker_names";

/// Names a meeting's speakers that have no person yet: a strong voice match to an invitee is
/// confirmed; the rest are guesses, from one-and-one elimination or from `name_from_conversation`
/// (transcript, unnamed speaker ids, remaining invitee names; `None` names nobody). A speaker
/// already assigned (by an earlier run or by Mike) keeps its person, who is no longer a candidate.
/// Attendee lists already leave out the user; the core has no identity of its own to filter by.
pub fn assign_speakers(
    store: &Store,
    meeting_id: i64,
    voices: &[(i32, Vec<f32>)],
    remember: bool,
    name_from_conversation: impl FnMut(&str, &[i32], &[String]) -> Option<Vec<(i32, String)>>,
) -> rusqlite::Result<Vec<MeetingSpeaker>> {
    assign_speakers_in_chunks(
        store,
        meeting_id,
        voices,
        remember,
        llm::max_transcript_chars_per_chunk(),
        name_from_conversation,
    )
}

/// [`assign_speakers`] with the transcript chunk size given.
pub(crate) fn assign_speakers_in_chunks(
    store: &Store,
    meeting_id: i64,
    voices: &[(i32, Vec<f32>)],
    remember: bool,
    max_chunk_chars: usize,
    mut name_from_conversation: impl FnMut(&str, &[i32], &[String]) -> Option<Vec<(i32, String)>>,
) -> rusqlite::Result<Vec<MeetingSpeaker>> {
    if voices.is_empty() {
        return store.meeting_speakers(meeting_id);
    }
    store.save_meeting_voices(meeting_id, voices, remember)?;
    let existing = store.meeting_speakers(meeting_id)?;
    let taken: Vec<&str> = existing
        .iter()
        .filter_map(|s| s.person_key.as_deref())
        .collect();
    let open: Vec<(i32, Vec<f32>)> = voices
        .iter()
        .filter(|(id, _)| {
            existing
                .iter()
                .any(|s| s.speaker_id == *id && s.person_key.is_none())
        })
        .cloned()
        .collect();
    // Clusters that sound like one person (another part of the meeting, or a split voice) are
    // matched and eliminated as one speaker and named together.
    let groups = group_same_voice(&open, SAME_PERSON);
    let reps: Vec<(i32, Vec<f32>)> = groups
        .iter()
        .map(|g| {
            let prints: Vec<&[f32]> = open
                .iter()
                .filter(|(id, _)| g.contains(id))
                .map(|(_, v)| v.as_slice())
                .collect();
            (g[0], mean_voice(&prints))
        })
        .collect();
    let members = |rep: i32| -> Vec<i32> {
        groups
            .iter()
            .find(|g| g[0] == rep)
            .cloned()
            .unwrap_or_else(|| vec![rep])
    };
    let write_groups = |assignments: &[Assignment]| -> rusqlite::Result<()> {
        let all: Vec<Assignment> = assignments
            .iter()
            .flat_map(|a| {
                members(a.speaker_id).into_iter().map(move |id| Assignment {
                    speaker_id: id,
                    ..a.clone()
                })
            })
            .collect();
        write(store, meeting_id, &all)
    };

    let mut free: Vec<Candidate> = Vec::new();
    for a in store.meeting_attendee_details(meeting_id)? {
        let name = a.name.trim();
        let key = person_key(&a);
        if name.is_empty() || free.iter().any(|c| c.person_key == key) {
            continue;
        }
        store.upsert_person(
            &key,
            name,
            a.email.as_deref().map(str::trim).filter(|e| !e.is_empty()),
        )?;
        if !taken.contains(&key.as_str()) {
            let print = store.voice_print(&key)?;
            free.push(Candidate {
                person_key: key,
                name: name.to_string(),
                print,
            });
        }
    }

    // Written before the conversation step, so its transcript shows these names.
    let matched = match_by_voice(&reps, &free, STRONG_MATCH);
    write_groups(&matched)?;
    free.retain(|c| !matched.iter().any(|a| a.person_key == c.person_key));
    let left_reps: Vec<i32> = reps
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| !matched.iter().any(|a| a.speaker_id == *id))
        .collect();

    if let Some(a) = eliminate(&left_reps, &free) {
        return write_groups(&[a]).and_then(|()| store.meeting_speakers(meeting_id));
    }
    let mut left: Vec<i32> = left_reps.iter().flat_map(|r| members(*r)).collect();
    left.sort_unstable();
    if left.is_empty() || free.is_empty() {
        return store.meeting_speakers(meeting_id);
    }
    // Every chunk, so a late joiner introduced an hour in is named too. A speaker named in one
    // chunk and an invitee taken are not offered to the next.
    let text = store.meeting_transcript_text(meeting_id)?;
    if text.trim().is_empty() {
        return store.meeting_speakers(meeting_id);
    }
    // Not the "Invitees:" header line, which names everyone.
    let lowered = text
        .lines()
        .filter(|l| !l.starts_with("Invitees: "))
        .collect::<Vec<_>>()
        .join("\n")
        .to_lowercase();
    let mut all_free = free.clone();
    // Many more invitees than unnamed speakers (an all-hands): offer only those the
    // conversation mentions by name. A wrong guess costs more than a blank.
    if all_free.len() > 2 * left.len() {
        let mentioned: Vec<Candidate> = all_free
            .iter()
            .filter(|c| mentioned_in(&c.name, &lowered))
            .cloned()
            .collect();
        if !mentioned.is_empty() {
            all_free = mentioned;
        }
    }
    let mut guesses: Vec<Assignment> = Vec::new();
    for transcript in llm::chunk_transcript(&text, max_chunk_chars)
        .into_iter()
        .take(MAX_NAMING_CHUNKS)
    {
        let ids: Vec<i32> = left
            .iter()
            .copied()
            .filter(|id| !guesses.iter().any(|g| g.speaker_id == *id))
            .collect();
        let pool: Vec<&Candidate> = all_free
            .iter()
            .filter(|c| !guesses.iter().any(|g| g.person_key == c.person_key))
            .collect();
        if ids.is_empty() || pool.is_empty() || transcript.trim().is_empty() {
            break;
        }
        let names: Vec<String> = pool.iter().map(|c| c.name.clone()).collect();
        let picks = name_from_conversation(&transcript, &ids, &names).unwrap_or_default();
        for (speaker_id, name) in picks {
            if !ids.contains(&speaker_id) {
                continue;
            }
            // Two invitees sharing a name can't be told apart: leave that speaker unnamed.
            let mut same = pool.iter().filter(|c| c.name == name);
            if let (Some(c), None) = (same.next(), same.next()) {
                if !guesses.iter().any(|g| g.person_key == c.person_key) {
                    guesses.push(Assignment {
                        speaker_id,
                        person_key: c.person_key.clone(),
                        status: NameStatus::Guess,
                    });
                }
            }
        }
    }
    // A cluster of the same voice shares its name.
    let spread: Vec<Assignment> = guesses
        .iter()
        .flat_map(|g| {
            let group = groups
                .iter()
                .find(|grp| grp.contains(&g.speaker_id))
                .cloned()
                .unwrap_or_default();
            group
                .into_iter()
                .filter(|id| *id != g.speaker_id)
                .map(|id| Assignment {
                    speaker_id: id,
                    ..g.clone()
                })
                .chain(std::iter::once(g.clone()))
        })
        .collect();
    write(store, meeting_id, &spread)?;
    store.meeting_speakers(meeting_id)
}

/// The most transcript chunks the conversation step reads (each is one model call).
const MAX_NAMING_CHUNKS: usize = 6;

/// Whether the transcript (already lower-cased) names this invitee: their first or last name
/// as a word, ignoring names of two letters or fewer.
fn mentioned_in(name: &str, lowered_transcript: &str) -> bool {
    name.to_lowercase()
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.chars().count() > 2)
        .any(|w| {
            lowered_transcript
                .split(|c: char| !c.is_alphanumeric())
                .any(|t| t == w)
        })
}

fn write(store: &Store, meeting_id: i64, assignments: &[Assignment]) -> rusqlite::Result<()> {
    for a in assignments {
        store.set_meeting_speaker(
            meeting_id,
            a.speaker_id,
            Some(&a.person_key),
            Some(a.status),
        )?;
    }
    Ok(())
}

/// Mike's pick for a speaker, confirmed. Without an email, an invitee with that name
/// (trimmed, any case) is the person, so a pick from the menu keeps the invitee's email key.
pub fn confirm_speaker(
    store: &Store,
    meeting_id: i64,
    speaker_id: i32,
    name: &str,
    email: Option<&str>,
) -> rusqlite::Result<()> {
    let picked = Attendee {
        name: name.trim().to_string(),
        email: email
            .map(str::trim)
            .filter(|e| !e.is_empty())
            .map(str::to_string),
    };
    let person = match picked.email {
        Some(_) => picked,
        None => store
            .meeting_attendee_details(meeting_id)?
            .into_iter()
            .find(|a| a.name.trim().to_lowercase() == picked.name.to_lowercase())
            .unwrap_or(picked),
    };
    let key = person_key(&person);
    store.upsert_person(&key, person.name.trim(), person.email.as_deref())?;
    store.set_meeting_speaker(
        meeting_id,
        speaker_id,
        Some(&key),
        Some(NameStatus::Confirmed),
    )
}

/// Counts the tokens of the last completion, since the conversation step returns names only.
struct Metered<'a> {
    client: &'a dyn llm::LlmClient,
    usage: Cell<llm::TokenUsage>,
}

impl llm::LlmClient for Metered<'_> {
    fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
        let c = self.client.complete(prompt)?;
        self.usage.set(c.token_usage);
        Ok(c)
    }
}

/// The conversation step through the governed chain: spend cap, provider fallback, usage
/// logged under `speaker_names`. Any failure names nobody.
fn governed_names(
    store: &Store,
    cap: &llm::SpendCapConfig,
    chain: &[llm::ChainLink],
    transcript: &str,
    speaker_ids: &[i32],
    invitees: &[String],
    calendar_text_policy: Option<llm::limited_use::GoogleDataPolicy>,
) -> Option<Vec<(i32, String)>> {
    llm::check_spend_cap(store, cap, None, Some(ROUTE), crate::util::now_unix_ms()).ok()?;
    let ((names, usage), link) = llm::try_chain(chain, |link| {
        // Limited Use: the invitees' names (and the transcript, named from them) are Google
        // Calendar text when the meeting may have come from there; a link that may not
        // receive it is skipped.
        if calendar_text_policy
            .is_some_and(|policy| !llm::limited_use::link_may_receive_google_data(link, policy))
        {
            return Err(llm::limited_use::withheld_from_link());
        }
        let metered = Metered {
            client: link.client.as_ref(),
            usage: Cell::default(),
        };
        llm::name_speakers_from_conversation(&metered, transcript, speaker_ids, invitees)
            .map(|n| (n, metered.usage.get()))
    })?;
    crate::util::log_link_usage(store, link, ROUTE, usage);
    Some(names)
}

/// `assign_speakers` with the governed model call for the conversation step (task
/// `MeetingSummary`, `model` and `routing` as the summary's). A model failure or spend cap
/// leaves the rest unnamed, still `Ok`.
pub fn assign_meeting_speakers(
    store: &Store,
    meeting_id: i64,
    voices: &[(i32, Vec<f32>)],
    model: &str,
    routing: &RoutingConfig,
    remember: bool,
) -> rusqlite::Result<Vec<MeetingSpeaker>> {
    assign_meeting_speakers_with(
        store,
        meeting_id,
        voices,
        routing,
        remember,
        || {
            crate::routing::build_chain_for(
                llm::TaskKind::MeetingSummary,
                model,
                routing,
                &crate::exclusion::current_gate(store),
            )
        },
        || crate::routing::build_local_chain(model, routing),
    )
}

/// [`assign_meeting_speakers`] with the chains injected. Classify first: an excluded client's
/// meeting is named by `local_chain` (on this computer) or not at all, decided once over the
/// whole transcript and the invitees.
pub(crate) fn assign_meeting_speakers_with(
    store: &Store,
    meeting_id: i64,
    voices: &[(i32, Vec<f32>)],
    routing: &RoutingConfig,
    remember: bool,
    chain: impl FnOnce() -> Vec<llm::ChainLink>,
    local_chain: impl FnOnce() -> Vec<llm::ChainLink>,
) -> rusqlite::Result<Vec<MeetingSpeaker>> {
    // The chain is built on the first model call and reused for every chunk.
    let mut built: Option<Option<Vec<llm::ChainLink>>> = None;
    let (mut chain, mut local_chain) = (Some(chain), Some(local_chain));
    assign_speakers(
        store,
        meeting_id,
        voices,
        remember,
        |transcript, ids, invitees| {
            let built = built.get_or_insert_with(|| {
                // The whole transcript, not this chunk: the chain chosen here is reused for every
                // later chunk. Unreadable counts as the client's.
                let excluded = match store.meeting_transcript_text(meeting_id) {
                    Ok(whole) => crate::summary::meeting_is_excluded(
                        store,
                        meeting_id,
                        &[&whole, transcript, &invitees.join("\n")],
                    ),
                    Err(_) => true,
                };
                let links = if excluded {
                    (local_chain.take()?)()
                } else {
                    (chain.take()?)()
                };
                crate::budget::apply_budgets(store, links, false, crate::util::now_unix_ms()).ok()
            });
            let calendar_text = store
                .meeting_may_hold_google_calendar_data(meeting_id)
                .then(|| routing.google_data_policy());
            governed_names(
                store,
                &routing.spend_cap_config(),
                built.as_ref()?,
                transcript,
                ids,
                invitees,
                calendar_text,
            )
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meeting(store: &Store, invitees: &[(&str, Option<&str>)]) -> i64 {
        let id = store
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: 1_000,
                end_unix_ms: Some(2_000),
                title: "Sync".into(),
                attendees: invitees.iter().map(|(n, _)| n.to_string()).collect(),
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        let details: Vec<Attendee> = invitees
            .iter()
            .map(|(n, e)| Attendee {
                name: n.to_string(),
                email: e.map(str::to_string),
            })
            .collect();
        store.set_meeting_attendee_details(id, &details).unwrap();
        id
    }

    fn said(store: &Store, meeting_id: i64, label: &str, text: &str) {
        store
            .insert_transcript_segments(&[memory::NewTranscriptSegment {
                meeting_id,
                start_cs: 0,
                speaker_label: label.into(),
                text: text.into(),
            }])
            .unwrap();
    }

    fn no_model(_: &str, _: &[i32], _: &[String]) -> Option<Vec<(i32, String)>> {
        panic!("the model must not be asked")
    }

    fn named(speakers: &[MeetingSpeaker], id: i32) -> (Option<&str>, Option<NameStatus>) {
        let s = speakers.iter().find(|s| s.speaker_id == id).unwrap();
        (s.name.as_deref(), s.status)
    }

    #[test]
    fn assign_confirms_known_voice() {
        let s = Store::open_in_memory().unwrap();
        let m1 = meeting(&s, &[("Sam", Some("sam@x.com"))]);
        assign_speakers(&s, m1, &[(0, vec![1.0, 0.0])], true, no_model).unwrap();
        confirm_speaker(&s, m1, 0, "Sam", None).unwrap();

        let m2 = meeting(
            &s,
            &[
                ("Sam", Some("sam@x.com")),
                ("Ana", Some("ana@x.com")),
                ("Bo", None),
            ],
        );
        let got = assign_speakers(
            &s,
            m2,
            &[(0, vec![0.0, 1.0]), (1, vec![0.99, 0.05])],
            true,
            |_, _, _| None,
        )
        .unwrap();
        assert_eq!(named(&got, 1), (Some("Sam"), Some(NameStatus::Confirmed)));
        assert_eq!(named(&got, 0), (None, None));
    }

    #[test]
    fn assign_eliminates_one_and_one() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None)]);
        let got = assign_speakers(&s, m, &[(0, vec![1.0, 0.0])], true, no_model).unwrap();
        assert_eq!(named(&got, 0), (Some("Ana"), Some(NameStatus::Guess)));
        assert_eq!(got[0].person_key.as_deref(), Some("name:ana"));
    }

    #[test]
    fn no_voices_writes_nothing() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None)]);
        assert!(assign_speakers(&s, m, &[], true, no_model)
            .unwrap()
            .is_empty());
        assert!(s.meeting_speakers(m).unwrap().is_empty());
    }

    #[test]
    fn model_failure_leaves_unnamed_and_ok() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None), ("Bo", None)]);
        said(&s, m, "Speaker 1", "Thanks, Bo.");
        let got = assign_speakers(
            &s,
            m,
            &[(0, vec![1.0, 0.0]), (1, vec![0.0, 1.0])],
            true,
            |_, _, _| None,
        )
        .unwrap();
        assert_eq!(got.len(), 2);
        assert!(got.iter().all(|sp| sp.person_key.is_none()));
    }

    #[test]
    fn conversation_names_only_unassigned_from_remaining_invitees() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None), ("Bo", None), ("Cy", None)]);
        said(&s, m, "Speaker 1", "Thanks, Bo.");
        s.set_meeting_speaker(m, 2, Some("name:cy"), Some(NameStatus::Confirmed))
            .unwrap();
        let voices = [
            (0, vec![1.0, 0.0]),
            (1, vec![0.0, 1.0]),
            (2, vec![0.7, 0.7]),
        ];
        let got = assign_speakers(&s, m, &voices, true, |transcript, ids, invitees| {
            assert!(transcript.contains("Thanks, Bo."));
            assert_eq!(ids, &[0, 1]);
            assert_eq!(invitees, &["Ana".to_string(), "Bo".to_string()]);
            Some(vec![(1, "Bo".into())])
        })
        .unwrap();
        assert_eq!(named(&got, 1), (Some("Bo"), Some(NameStatus::Guess)));
        assert_eq!(named(&got, 0), (None, None));
        assert_eq!(named(&got, 2), (Some("Cy"), Some(NameStatus::Confirmed)));
    }

    #[test]
    fn conversation_reads_past_the_first_chunk() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None), ("Bo", None)]);
        said(
            &s,
            m,
            "Speaker 1",
            "Hello everyone, welcome to the weekly sync.",
        );
        said(&s, m, "Speaker 2", "Thanks, Bo.");
        let voices = [(0, vec![1.0, 0.0]), (1, vec![0.0, 1.0])];
        let mut calls = 0;
        let got = assign_speakers_in_chunks(&s, m, &voices, true, 50, |transcript, _, _| {
            calls += 1;
            transcript
                .contains("Thanks, Bo.")
                .then(|| vec![(1, "Bo".to_string())])
        })
        .unwrap();
        assert!(calls >= 2, "asked {calls} time(s)");
        assert_eq!(named(&got, 1), (Some("Bo"), Some(NameStatus::Guess)));
    }

    #[test]
    fn only_invitees_who_plausibly_spoke_go_to_the_model() {
        let s = Store::open_in_memory().unwrap();
        let crowd: Vec<(String, Option<&str>)> =
            (0..10).map(|i| (format!("Guest{i} Smith"), None)).collect();
        let mut invitees: Vec<(&str, Option<&str>)> =
            crowd.iter().map(|(n, e)| (n.as_str(), *e)).collect();
        invitees.push(("Bobby Lee", None));
        let m = meeting(&s, &invitees);
        said(&s, m, "Speaker 1", "Thanks, Bobby.");
        let voices = [(0, vec![1.0, 0.0]), (1, vec![0.0, 1.0])];
        assign_speakers(&s, m, &voices, true, |_, _, names| {
            assert_eq!(names, &["Bobby Lee".to_string()]);
            None
        })
        .unwrap();
    }

    #[test]
    fn two_clusters_of_one_voice_get_one_person() {
        let s = Store::open_in_memory().unwrap();
        let m = meeting(&s, &[("Ana", None)]);
        let voices = [(0, vec![1.0, 0.0]), (5, vec![0.99, 0.1])];
        let got = assign_speakers(&s, m, &voices, true, no_model).unwrap();
        assert_eq!(named(&got, 0), (Some("Ana"), Some(NameStatus::Guess)));
        assert_eq!(named(&got, 5), (Some("Ana"), Some(NameStatus::Guess)));
    }

    #[test]
    fn rerun_keeps_a_confirmed_speaker() {
        let s = Store::open_in_memory().unwrap();
        let m1 = meeting(&s, &[("Bo", Some("bo@x.com"))]);
        assign_speakers(&s, m1, &[(0, vec![1.0, 0.0])], true, no_model).unwrap();
        confirm_speaker(&s, m1, 0, "Bo", None).unwrap();

        let m2 = meeting(&s, &[("Ana", Some("ana@x.com")), ("Bo", Some("bo@x.com"))]);
        confirm_speaker(&s, m2, 0, "Ana", None).unwrap();
        // Speaker 0 sounds like Bo, but Mike said Ana.
        let got = assign_speakers(&s, m2, &[(0, vec![1.0, 0.0])], true, no_model).unwrap();
        assert_eq!(named(&got, 0), (Some("Ana"), Some(NameStatus::Confirmed)));
    }

    struct Replies(&'static str);
    impl llm::LlmClient for Replies {
        fn complete(&self, _: &str) -> Result<llm::Completion, llm::LlmError> {
            let token_usage = llm::TokenUsage {
                input_tokens: Some(100),
                output_tokens: Some(10),
            };
            Ok(llm::Completion {
                text: self.0.into(),
                token_usage,
            })
        }
    }

    #[test]
    fn governed_names_logs_usage_and_respects_the_cap() {
        let chain = [llm::ChainLink {
            provider: llm::Provider::Ollama,
            model: "m".into(),
            client: Box::new(Replies(
                r#"{"speakers":[{"speaker":"Speaker 1","name":"Bo"}]}"#,
            )),
        }];
        let invitees = ["Ana".to_string(), "Bo".to_string()];
        let s = Store::open_in_memory().unwrap();
        let open = llm::SpendCapConfig {
            user_daily_cents: Some(0),
            global_daily_cents: Some(0),
        };
        assert_eq!(
            governed_names(&s, &open, &chain, "x", &[0, 1], &invitees, None),
            Some(vec![(0, "Bo".to_string())])
        );
        let rows = crate::usage::list(&s, 0, i64::MAX, 10);
        assert_eq!((rows.len(), rows[0].task.as_str()), (1, ROUTE));

        s.log_usage(&memory::NewUsageLogEntry {
            user_id: None,
            provider: "anthropic".into(),
            model: "m".into(),
            route: Some("ask".into()),
            input_tokens: None,
            output_tokens: None,
            estimated_cost_cents: 500,
            cache_hit: false,
            trace_id: "t".into(),
            ts_unix_ms: crate::util::now_unix_ms(),
        })
        .unwrap();
        let capped = llm::SpendCapConfig {
            user_daily_cents: Some(0),
            global_daily_cents: Some(1),
        };
        assert_eq!(
            governed_names(&s, &capped, &chain, "x", &[0, 1], &invitees, None),
            None
        );
        assert_eq!(crate::usage::list(&s, 0, i64::MAX, 10).len(), 2);
    }

    struct Recorder(std::sync::Arc<std::sync::Mutex<usize>>);
    impl llm::LlmClient for Recorder {
        fn complete(&self, _: &str) -> Result<llm::Completion, llm::LlmError> {
            *self.0.lock().unwrap() += 1;
            Ok(llm::Completion {
                text: r#"{"speakers":[]}"#.into(),
                token_usage: Default::default(),
            })
        }
    }

    /// Limited Use: the invitees of a meeting that may be from Google Calendar are named to
    /// the model only by a link that may receive Google data.
    #[test]
    fn invitee_names_of_a_google_calendar_meeting_skip_a_restricted_link() {
        let s = Store::open_in_memory().unwrap();
        let calls = std::sync::Arc::new(std::sync::Mutex::new(0));
        let chain = vec![llm::ChainLink {
            provider: llm::Provider::OpenRouter,
            model: "m".into(),
            client: Box::new(Recorder(calls.clone())),
        }];
        let cap = RoutingConfig::default().spend_cap_config();
        let policy = Some(llm::limited_use::GoogleDataPolicy::default());
        assert!(governed_names(
            &s,
            &cap,
            &chain,
            "Speaker 1: hi",
            &[0],
            &["Ana".to_string()],
            policy
        )
        .is_none());
        assert_eq!(*calls.lock().unwrap(), 0, "OpenRouter was asked");
        let _ = governed_names(
            &s,
            &cap,
            &chain,
            "Speaker 1: hi",
            &[0],
            &["Ana".to_string()],
            None,
        );
        assert_eq!(
            *calls.lock().unwrap(),
            1,
            "a meeting not from Google Calendar is unchanged"
        );
    }
}
