//! Fills a fresh, unencrypted library with made-up content for the Mac proof job
//! (`.github/workflows/mac-proof.yml`, an internal runbook).
//!
//! Usage: `cargo run -p memory --example proof_seed -- <data-dir> [--extra-meetings N]`
//!
//! It writes `<data-dir>/core-memory.sqlite` through the real `memory::Store` API (the same
//! calls the app makes), plus `<data-dir>/proof-seed.json` naming the meetings the picture
//! driver opens. Everything is invented: the people, the company and the talk. It is an
//! example, so no app build and no Release artifact contains it.

use std::path::Path;

use memory::{
    MeetingStatus, MeetingTrigger, NewCalendarEventItem, NewCaptureItem, NewMeeting, NewRoutine, NewRoutineRun,
    NewTranscriptSegment, RoutineTemplate, RunStatus, Store,
};

const DEVICE: &str = "proof-device";
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

const PEOPLE: [&str; 6] = ["Pat Placeholder", "Sam Sample", "Riley Testwell", "Jo Mockson", "Alex Demoton", "Quinn Fakeman"];

/// One made-up meeting: title, days back, hour of day (local), length, who was there, what it was about.
#[derive(Clone, Copy)]
struct Spec {
    title: &'static str,
    days_back: i64,
    hour: i64,
    minutes: i64,
    people: &'static [usize],
    topic: &'static str,
    summary: &'static str,
    decisions: &'static [&'static str],
    actions: &'static [&'static str],
    questions: &'static [&'static str],
    /// 0: transcript and summary. 1: summary only (no transcript). 2: transcript only (no summary).
    kind: u8,
}

const SPECS: &[Spec] = &[
    Spec {
        title: "Roadmap review for the Examplia launch",
        days_back: 0, hour: 0, minutes: 48, people: &[0, 1, 2, 3], topic: "the launch plan",
        summary: "The group walked through the launch plan for the Examplia dashboard. The first release keeps the reports page and the share links, and moves the team workspace to the second release. Pat will confirm the date with the support team before Friday. Sam raised a worry about the import step being slow for large files, and Riley offered to measure it on a sample.",
        decisions: &["Ship reports and share links in the first release.", "Move the team workspace to the second release.", "Freeze the launch checklist on Thursday.", "Keep the price page unchanged until after launch."],
        actions: &["Pat: confirm the launch date with support by Friday.", "Riley: time the import on the 2 GB sample file.", "Sam: draft the short release note.", "Jo: update the launch checklist.", "Alex: book the review for next Tuesday."],
        questions: &["Does the import need a progress bar in the first release?", "Who answers questions from early users during launch week?", "Is the sample file typical for large customers?"],
        kind: 0,
    },
    Spec {
        title: "Standup",
        days_back: 0, hour: 0, minutes: 15, people: &[0, 4, 5], topic: "yesterday and today",
        summary: "A short check-in. Alex finished the sign-in fix and is waiting on review. Quinn is blocked on a test account and will ask Pat. Nothing else changed.",
        decisions: &["Review the sign-in fix before lunch."],
        actions: &["Quinn: ask Pat for a test account.", "Pat: review the sign-in fix."],
        questions: &[],
        kind: 0,
    },
    Spec {
        title: "Customer call: Examplia Labs onboarding",
        days_back: 1, hour: 10, minutes: 40, people: &[1, 2, 5], topic: "their onboarding",
        summary: "Examplia Labs described how their team would start using the product. They want to import a shared folder on day one and invite twelve people. They asked about export formats and about who can see private notes. The team promised a written answer on privacy by Wednesday.",
        decisions: &["Offer a guided import on the first day.", "Send the privacy answer in writing."],
        actions: &["Sam: send the written privacy answer by Wednesday.", "Quinn: prepare the guided import steps."],
        questions: &["Do they need single sign-on for twelve people?", "Which export format matters most to them?"],
        kind: 0,
    },
    Spec {
        title: "Budget check-in",
        days_back: 1, hour: 14, minutes: 30, people: &[0, 3], topic: "this quarter's spending",
        summary: "Pat and Jo compared spending against the plan. Hosting is slightly under plan and contractor hours are slightly over. They agreed to review again at the end of the month.",
        decisions: &["Hold contractor hours at the current level."],
        actions: &["Jo: send the updated sheet to Pat."],
        questions: &["Will hosting stay under plan after launch?"],
        kind: 0,
    },
    Spec {
        title: "Design critique: settings screen",
        days_back: 2, hour: 11, minutes: 55, people: &[2, 4, 5], topic: "the settings screen",
        summary: "The group reviewed the settings screen draft. Section names were too long and two toggles did the same thing. Alex will merge the toggles and shorten the names, then share a new draft.",
        decisions: &["Merge the two matching toggles.", "Shorten every section name to two words."],
        actions: &["Alex: share a new draft by Thursday.", "Riley: test the draft with two coworkers."],
        questions: &["Should advanced options live on a separate page?"],
        kind: 0,
    },
    Spec {
        title: "Quarterly planning notes (summary only)",
        days_back: 2, hour: 15, minutes: 60, people: &[0, 1, 3], topic: "next quarter",
        summary: "A planning session whose recording was never kept. The summary was written from notes: three goals for next quarter, a hiring pause until March, and a plan to revisit pricing in January.",
        decisions: &["Pause hiring until March.", "Revisit pricing in January."],
        actions: &["Pat: write up the three goals."],
        questions: &["What counts as done for goal two?"],
        kind: 1,
    },
    Spec {
        title: "Interview: support lead candidate",
        days_back: 3, hour: 9, minutes: 45, people: &[0, 3], topic: "the support lead role",
        summary: "A conversation with a candidate for the support lead role. They described how they ran a small team and handled a busy week. The team liked their clear examples and wants one more round.",
        decisions: &["Schedule a second round."],
        actions: &["Jo: schedule the second round.", "Pat: prepare questions about escalation."],
        questions: &["How would they handle weekend coverage?"],
        kind: 0,
    },
    Spec {
        title: "Retro: sprint nine",
        days_back: 3, hour: 13, minutes: 50, people: &[1, 2, 4, 5], topic: "what went well and what did not",
        summary: "The group listed what went well (fast fixes, clear tickets) and what did not (late reviews, unclear owners). They agreed on two small changes for the next sprint.",
        decisions: &["Name one owner per ticket.", "Review requests get an answer within a day."],
        actions: &["Sam: add an owner field to the ticket template."],
        questions: &["Is one day realistic during launch week?"],
        kind: 0,
    },
    Spec {
        title: "Vendor demo: scheduling tool",
        days_back: 4, hour: 10, minutes: 35, people: &[0, 5], topic: "a scheduling tool",
        summary: "A vendor showed a scheduling tool. It handles time zones well but has no calendar export. The team will not buy it now and will look again in spring.",
        decisions: &["Do not buy the tool now."],
        actions: &["Quinn: add a spring reminder to look again."],
        questions: &[],
        kind: 0,
    },
    Spec {
        title: "One on one: Riley and Pat",
        days_back: 4, hour: 16, minutes: 25, people: &[0, 2], topic: "workload and growth",
        summary: "Riley and Pat talked about workload and a possible move toward more design work. Pat will look for a small project to try.",
        decisions: &[],
        actions: &["Pat: find a small design project for Riley."],
        questions: &["How much time can Riley give to design each week?"],
        kind: 2,
    },
    Spec {
        title: "Support escalation: slow exports",
        days_back: 5, hour: 11, minutes: 42, people: &[1, 4, 5], topic: "slow exports",
        summary: "Three customers reported slow exports. The cause is a missing index on a large table. Alex will add it and Sam will tell the customers once it is live.",
        decisions: &["Add the index this week.", "Tell affected customers after the fix is live."],
        actions: &["Alex: add the index.", "Sam: write to the three customers."],
        questions: &["Are there other large tables with the same problem?"],
        kind: 0,
    },
    Spec {
        title: "Weekly sync with Examplia Labs",
        days_back: 6, hour: 14, minutes: 38, people: &[1, 2, 3], topic: "weekly progress",
        summary: "The weekly sync covered progress on the shared folder import and two open bugs. Both sides are on track. The next sync moves to Thursday because of a holiday.",
        decisions: &["Move the next sync to Thursday."],
        actions: &["Jo: send the new invite."],
        questions: &[],
        kind: 0,
    },
];

const OPENERS: [&str; 6] = [
    "Thanks for joining. Let's start with where things stand.",
    "I looked at this again last night and I have a few thoughts.",
    "Before we go on, can I check that we all mean the same thing by that?",
    "That matches what I saw on my side.",
    "I can take that one, but I need a day to look.",
    "Good point. Let's write that down so it does not get lost.",
];

fn transcript_lines(spec: &Spec, count: usize) -> Vec<(String, String)> {
    let mut lines = Vec::new();
    for i in 0..count {
        let who = PEOPLE[spec.people[i % spec.people.len()]];
        let text = match i % 5 {
            0 => OPENERS[(i / 5) % OPENERS.len()].to_string(),
            1 => format!("On {}, the main thing is that we keep the next step small and clear.", spec.topic),
            2 => format!("I think we can say more about {} once we have the numbers.", spec.topic),
            3 => format!("Agreed. If nobody objects, we go with the plan for {}.", spec.topic),
            _ => "Okay. I will send a note after this so everyone has it in writing.".to_string(),
        };
        lines.push((who.to_string(), text));
    }
    lines
}

fn local_midnight_ms(now_ms: i64) -> i64 {
    use chrono::{Local, TimeZone};
    let now = Local.timestamp_millis_opt(now_ms).single().expect("valid local time");
    let midnight = now.date_naive().and_hms_opt(0, 0, 0).expect("midnight");
    Local.from_local_datetime(&midnight).earliest().map(|d| d.timestamp_millis()).unwrap_or(now_ms - 12 * HOUR)
}

/// Seeds `store` and writes the helper file beside it. `now_ms` is a parameter so a test can pin the clock.
pub fn seed(store: &Store, data_dir: &Path, now_ms: i64, extra_meetings: usize) -> serde_json::Value {
    let midnight = local_midnight_ms(now_ms);
    let mut featured = 0i64;
    let mut summary_only = 0i64;
    let mut transcript_only = 0i64;
    let mut featured_conversation = 0i64;
    let mut ids = Vec::new();

    let mut specs: Vec<(String, Spec)> = Vec::new();
    for s in SPECS {
        specs.push((s.title.to_string(), Spec { ..*s }));
    }
    // Extra, plainer meetings to make the library bigger. They reuse the first spec's shape.
    for n in 0..extra_meetings {
        let base = &SPECS[(n % (SPECS.len() - 2)) + 2];
        specs.push((format!("{} ({})", base.title, n + 1), Spec { days_back: 7 + (n as i64 / 3), hour: 9 + (n as i64 % 8), ..*base }));
    }

    for (index, (title, spec)) in specs.iter().enumerate() {
        // Today's meetings are placed before "now", never before midnight, so Today shows them as earlier.
        let (start, end) = if spec.days_back == 0 {
            let slot = if index == 0 { 3 * HOUR } else { 90 * MINUTE };
            let start = (now_ms - slot).max(midnight + 5 * MINUTE * (index as i64 + 1));
            (start, start + spec.minutes * MINUTE)
        } else {
            let start = midnight - spec.days_back * DAY + spec.hour * HOUR;
            (start, start + spec.minutes * MINUTE)
        };
        let end = end.min(now_ms - MINUTE);
        let id = store
            .insert_meeting(&NewMeeting {
                device_id: DEVICE.to_string(),
                start_unix_ms: start,
                end_unix_ms: None,
                title: title.clone(),
                attendees: spec.people.iter().map(|&p| PEOPLE[p].to_string()).collect(),
                trigger: MeetingTrigger::Calendar,
                audio_path: None,
                status: MeetingStatus::Recording,
            })
            .expect("insert meeting");
        store.complete_meeting(id, end, None).expect("complete meeting");

        if spec.kind != 1 {
            let count = if index == 0 { 40 } else { 14 + (index % 5) * 3 };
            let segments: Vec<NewTranscriptSegment> = transcript_lines(spec, count)
                .into_iter()
                .enumerate()
                .map(|(i, (who, text))| NewTranscriptSegment { meeting_id: id, start_cs: (i as i64) * 900, speaker_label: who, text })
                .collect();
            store.insert_transcript_segments(&segments).expect("transcript");
            let path = data_dir.join("proof-transcripts").join(format!("meeting-{id}.txt"));
            std::fs::create_dir_all(path.parent().unwrap()).expect("transcript folder");
            let body: String = transcript_lines(spec, count).iter().map(|(w, t)| format!("{w}: {t}\n")).collect();
            std::fs::write(&path, body).expect("transcript file");
            store
                .update_meeting_transcript_and_notes(id, &path.to_string_lossy(), Some("Made-up notes for the proof library."))
                .expect("transcript path");
        }
        if spec.kind != 2 {
            let to_vec = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<_>>();
            let actions = to_vec(spec.actions);
            store
                .update_meeting_summary(id, spec.summary, &to_vec(spec.decisions), &actions, &to_vec(spec.questions), "proof", "made-up")
                .expect("summary");
            store.seed_meeting_action_items_from_generated(id, &actions, now_ms).expect("action items");
        }
        if index == 0 {
            featured = id;
        }
        if spec.kind == 1 && summary_only == 0 {
            summary_only = id;
        }
        if spec.kind == 2 && transcript_only == 0 {
            transcript_only = id;
        }
        ids.push(id);
    }

    // Two meetings still ahead, so Today shows an upcoming section.
    store
        .upsert_calendar_event_items(&[
            NewCalendarEventItem {
                device_id: DEVICE.to_string(),
                source: "apple_calendar".to_string(),
                external_id: "proof-upcoming-1".to_string(),
                ts_unix_ms: now_ms + 2 * HOUR,
                title: "Design review with Alex".to_string(),
                actors: vec![PEOPLE[4].to_string(), PEOPLE[2].to_string()],
            },
            NewCalendarEventItem {
                device_id: DEVICE.to_string(),
                source: "apple_calendar".to_string(),
                external_id: "proof-upcoming-2".to_string(),
                ts_unix_ms: now_ms + 26 * HOUR,
                title: "Weekly sync with Examplia Labs".to_string(),
                actors: vec![PEOPLE[1].to_string(), PEOPLE[3].to_string()],
            },
        ])
        .expect("calendar events");

    // Conversations: a few questions and answers, newest first in the list.
    let chats: [(&str, &str); 4] = [
        ("What did we decide about the launch plan?", "You decided to ship reports and share links in the first release and to move the team workspace to the second. The launch checklist freezes on Thursday."),
        ("Summarize what Examplia Labs asked for", "Examplia Labs wants a guided import on day one for twelve people, a list of export formats, and a written answer about who can see private notes."),
        ("Which action items are still open from last week?", "Four items are open: the privacy answer, the guided import steps, the settings draft and the hosting sheet."),
        ("When is the next sync with Examplia Labs?", "The next sync is on Thursday, moved from the usual day because of a holiday."),
    ];
    for (i, (q, a)) in chats.iter().enumerate() {
        let at = now_ms - (i as i64 + 1) * 3 * HOUR;
        let cid = store.insert_conversation(q, at).expect("conversation");
        store.append_conversation_exchange(cid, q, a, "[]", Some("made-up"), at + MINUTE).expect("exchange");
        if i == 0 {
            featured_conversation = cid;
            store.append_conversation_exchange(cid, "Who owns the checklist?", "Jo is updating the launch checklist.", "[]", Some("made-up"), at + 2 * MINUTE).expect("exchange");
        }
    }

    // Routine outputs. Both are scheduled for the end of the day, so the scheduler never finds one due during a run.
    let brief = store
        .insert_routine(&NewRoutine { name: "Daily brief".to_string(), template: RoutineTemplate::DailyBrief, schedule_hhmm: "23:55".to_string(), enabled: true })
        .expect("routine");
    let recap = store
        .insert_routine(&NewRoutine { name: "End of day recap".to_string(), template: RoutineTemplate::EodRecap, schedule_hhmm: "23:55".to_string(), enabled: true })
        .expect("routine");
    for (routine, hours_back, text) in [
        (brief, 6, "Two meetings today. The roadmap review is the big one: bring the import timing. Open from yesterday: the written privacy answer for Examplia Labs."),
        (recap, 24, "Yesterday: a customer call, a budget check-in and a design critique. Four decisions, six action items, two still open."),
        (brief, 30, "Three meetings. The budget check-in needs the updated sheet from Jo."),
    ] {
        store
            .insert_routine_run(&NewRoutineRun {
                routine_id: routine,
                ran_at_unix_ms: now_ms - hours_back * HOUR,
                status: RunStatus::Success,
                output_summary: text.to_string(),
                output_json: "{}".to_string(),
            })
            .expect("routine run");
    }

    // Captured text for the Library: made-up pages and documents.
    let apps = ["com.apple.Notes", "com.apple.TextEdit", "com.apple.Terminal", "com.apple.Preview"];
    for i in 0..60i64 {
        let app = apps[(i % 4) as usize];
        store
            .insert_capture_item(&NewCaptureItem {
                device_id: DEVICE.to_string(),
                ts_unix_ms: now_ms - i * 37 * MINUTE,
                app_bundle_id: app.to_string(),
                window_title: format!("Example notes {}", i / 4 + 1),
                url: None,
                text: format!("Made-up capture {i}: a short note about the launch plan, the import timing and the privacy answer for Examplia Labs. Item number {i}."),
                hash: 1000 + i,
                source: "ax".to_string(),
            })
            .expect("capture item");
    }

    let seed = serde_json::json!({
        "featured_meeting_id": featured,
        "summary_only_meeting_id": summary_only,
        "transcript_only_meeting_id": transcript_only,
        "featured_conversation_id": featured_conversation,
        "meeting_ids": ids,
        "seeded_at_unix_ms": now_ms,
    });
    std::fs::write(data_dir.join("proof-seed.json"), serde_json::to_vec_pretty(&seed).unwrap()).expect("seed json");
    seed
}

#[allow(dead_code)]
fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: proof_seed <data-dir> [--extra-meetings N]");
    let mut extra = 0usize;
    while let Some(a) = args.next() {
        if a == "--extra-meetings" {
            extra = args.next().and_then(|n| n.parse().ok()).expect("--extra-meetings needs a number");
        }
    }
    let dir = Path::new(&dir);
    std::fs::create_dir_all(dir).expect("data dir");
    let db = dir.join("core-memory.sqlite");
    assert!(!db.exists(), "refusing to seed over an existing library at {}", db.display());
    let store = Store::open(&db, Path::new("")).expect("open store");
    let now_ms = chrono::Utc::now().timestamp_millis();
    let seed = seed(&store, dir, now_ms, extra);
    println!("{seed}");
}
