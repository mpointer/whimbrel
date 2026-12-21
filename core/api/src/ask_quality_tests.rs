//! What Ask and Library search find for the two questions that failed on a real library (made-up data).

#[cfg(test)]
mod cases {
    use llm::{ContextFilter, ContextItem};

    const DAY: i64 = 86_400_000;
    const T0: i64 = 1_797_000_000_000;

    struct Fx {
        _dir: tempfile::TempDir,
        s: memory::Store,
        c: rusqlite::Connection,
    }

    fn fx() -> Fx {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("q.db");
        let s = crate::test_store::open(&path, dir.path());
        let c = crate::test_store::raw(&path);
        Fx { _dir: dir, s, c }
    }

    fn capture(s: &memory::Store, n: i64, ts: i64, title: &str, text: &str) {
        s.insert_capture_item(&memory::NewCaptureItem {
            device_id: "d".into(),
            ts_unix_ms: ts,
            app_bundle_id: "com.google.Chrome".into(),
            window_title: title.into(),
            url: None,
            text: text.into(),
            hash: n,
            source: "ax".into(),
        })
        .unwrap();
    }

    fn episode(c: &rusqlite::Connection, end: i64, title: &str, summary: &str) {
        c.execute(
            "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, summary, status, created_at_unix_ms, updated_at_unix_ms) \
             VALUES ('d', 'com.google.Chrome', ?1, ?2, ?3, 900001, 900002, 2, ?4, 'summarized', 1, 1)",
            rusqlite::params![title, end - 1_000_000, end, summary],
        )
        .unwrap();
    }

    fn meeting(s: &memory::Store, start: i64, title: &str, tldr: &str, lines: usize) {
        let id = s
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: start,
                end_unix_ms: Some(start + 36 * 60_000),
                title: title.into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        let segs: Vec<_> = (0..lines)
            .map(|i| memory::NewTranscriptSegment {
                meeting_id: id,
                start_cs: (i as i64) * 36 * 6_000 / lines as i64,
                speaker_label: "Me".into(),
                text: if i + 3 >= lines { "Bye.".into() } else { format!("Okay, so line {i} of the talk.") },
            })
            .collect();
        s.insert_transcript_segments(&segs).unwrap();
        s.update_meeting_summary(id, tldr, &[], &[], &[], "p", "m").unwrap();
    }

    fn describe(items: &[ContextItem]) -> String {
        let mut kinds = std::collections::BTreeMap::<&str, (usize, usize)>::new();
        for i in items {
            let k = match i {
                ContextItem::Capture(_) => "capture",
                ContextItem::Transcript(t) if t.id < 0 => "meeting summary",
                ContextItem::Transcript(_) => "transcript line",
                ContextItem::Episode(_) => "episode",
                _ => "other",
            };
            let e = kinds.entry(k).or_default();
            e.0 += 1;
            e.1 += i.prompt_text().len();
        }
        format!("{kinds:?}")
    }

    /// "Summarize what happened today across my meetings and captures."
    #[test]
    fn a_whole_day_question_reads_every_meeting_summary_and_the_days_episodes() {
        let f = fx();
        let now = T0 + 16 * 3_600_000;
        for (i, (title, tldr)) in [("Roadmap", "Agreed to ship the heron release."), ("Budget", "Approved the osprey budget."), ("Hiring", "Offer goes to the curlew candidate.")]
            .into_iter()
            .enumerate()
        {
            meeting(&f.s, T0 + (9 + 2 * i as i64) * 3_600_000, title, tldr, 400);
        }
        for i in 0..8 {
            episode(&f.c, T0 + (8 + i) * 3_600_000, "Work", &format!("Episode {i}: worked on the sandpiper plan."));
        }
        for i in 0..200 {
            capture(&f.s, i, T0 + 8 * 3_600_000 + i * 140_000, "W", &format!("screen {i} {}", "x ".repeat(150)));
        }
        let items = llm::day_ask::gather_day_ask_context(&f.s, "Summarize what happened today across my meetings and captures.", now, T0, now, 5, 8_000, &ContextFilter::none()).unwrap();
        let text: String = items.iter().map(|i| format!("{}\n", i.prompt_text())).collect();
        let missing: Vec<&str> = ["heron", "osprey", "curlew", "sandpiper"].into_iter().filter(|w| !text.contains(w)).collect();
        assert!(missing.is_empty(), "missing {missing:?}; packed {}", describe(&items));
    }

    /// The EIN question, with the number in a capture of the given age and length.
    fn ein_question(age_days: i64, pad: usize) -> Vec<ContextItem> {
        let f = fx();
        let now = T0 + 100 * DAY;
        let text = format!("IRS notice. Future Me, Answered LLC. EIN 00-0000000. {}", "form text ".repeat(pad));
        capture(&f.s, 1, now - age_days * DAY, "notice.pdf", &text);
        for i in 0..60 {
            capture(&f.s, 100 + i, now - i * 3_600_000, "Dashboard", &format!("futuremeanswered.com analytics, number {i} for me. {}", "row ".repeat(100)));
        }
        for i in 0..10 {
            episode(&f.c, now - i * 3_600_000, "Work", &format!("Episode {i}: reviewed pages. {}", "detail ".repeat(60)));
        }
        llm::gather_and_assemble_context(&f.s, "What's the EIN number for Future Me, Answered?", now, 5, true, true, &ContextFilter::none())
    }

    #[test]
    fn ein_a_recent_short_capture_is_found() {
        let items = ein_question(1, 0);
        assert!(items.iter().any(|i| i.text().contains("00-0000000")), "packed {}", describe(&items));
    }

    #[test]
    fn ein_an_old_capture_is_found() {
        let items = ein_question(60, 0);
        let at = items.iter().position(|i| i.text().contains("00-0000000"));
        assert!(at.is_some_and(|p| p < 3), "rank {at:?}; packed {}", describe(&items));
    }

    #[test]
    fn ein_a_long_capture_is_found() {
        let items = ein_question(1, 800);
        assert!(items.iter().any(|i| i.text().contains("00-0000000")), "packed {}", describe(&items));
    }

    #[test]
    fn ein_an_old_episode_that_says_it_is_found() {
        let f = fx();
        let now = T0 + 100 * DAY;
        episode(&f.c, now - 30 * DAY, "notice.pdf", "Read the IRS notice: the EIN for Future Me, Answered is 00-0000000.");
        for i in 0..12 {
            episode(&f.c, now - i * 3_600_000, "Work", &format!("Episode {i}: reviewed pages."));
        }
        let items = llm::gather_and_assemble_context(&f.s, "What's the EIN number for Future Me, Answered?", now, 5, true, true, &ContextFilter::none());
        assert!(items.iter().any(|i| i.text().contains("00-0000000")), "packed {}", describe(&items));
    }

    /// Library search for the same question: the capture with the number leads, over an episode and captures that only share its other
    /// words, and words that merely contain "ein" are not matches.
    #[test]
    fn library_search_puts_the_ein_first() {
        let f = fx();
        let now = T0 + 100 * DAY;
        capture(&f.s, 1, now - 60 * DAY, "notice.pdf", "IRS notice. Future Me, Answered LLC. EIN 00-0000000.");
        episode(&f.c, now, "Agenda.pdf", "Checked futuremeanswered.com analytics and a large number of folders.");
        episode(&f.c, now, "Notes", "Seeing a protein bar being eaten.");
        for i in 0..30 {
            capture(&f.s, 100 + i, now - i * 3_600_000, "Dashboard", &format!("future plans, number {i}, all answered"));
        }
        let page = f.s.find("What's the EIN number for Future Me, Answered?", &Default::default(), memory::find::FindOrder::Rank, 0, 20).unwrap();
        assert!(format!("{:?}", page.results[0]).contains("00-0000000"), "first: {:?}", page.results[0]);
        let ein = f.s.find("EIN", &Default::default(), memory::find::FindOrder::Rank, 0, 20).unwrap();
        assert!(!format!("{:?}", ein.results).contains("protein"), "{:?}", ein.results);
    }

    /// The afternoon so far: a meeting whose summary is not written yet, and an episode still waiting for its own. Their words come
    /// from the transcript and the screen text instead.
    #[test]
    fn a_day_question_reads_what_has_no_summary_yet() {
        let f = fx();
        let now = T0 + 16 * 3_600_000;
        meeting(&f.s, T0 + 9 * 3_600_000, "Roadmap", "Agreed to ship the heron release.", 400);
        let id = f
            .s
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: T0 + 15 * 3_600_000,
                end_unix_ms: Some(T0 + 15 * 3_600_000 + 1_800_000),
                title: "Vendors".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        let line = |i: i64| memory::NewTranscriptSegment { meeting_id: id, start_cs: i * 1_000, speaker_label: "Me".into(), text: "We pick the avocet vendor.".into() };
        f.s.insert_transcript_segments(&(0..20).map(line).collect::<Vec<_>>()).unwrap();
        f.c.execute(
            "INSERT INTO episodes (device_id, app_bundle_id, window_title, start_ts_unix_ms, end_ts_unix_ms, start_item_id, end_item_id, item_count, summary, status, created_at_unix_ms, updated_at_unix_ms) \
             VALUES ('d', 'com.google.Chrome', 'Plan', ?1, ?2, 1, 2, 2, NULL, 'pending_summary', 1, 1)",
            [now - 1_000_000, now - 1_000],
        )
        .unwrap();
        capture(&f.s, 1, now - 900_000, "Plan", "Drafting the dunlin plan for next quarter");
        for budget in [8_000, llm::day_ask::day_ask_budget_tokens([llm::Provider::Local])] {
            let items = llm::day_ask::gather_day_ask_context(&f.s, "Summarize what happened today", now, T0, now, 5, budget, &ContextFilter::none()).unwrap();
            let text: String = items.iter().map(|i| format!("{}\n", i.prompt_text())).collect();
            for word in ["heron", "avocet", "dunlin"] {
                assert!(text.contains(word), "budget {budget}: missing {word}; packed {}", describe(&items));
            }
            assert!(!text.contains("(summary pending)"));
            // Within what was asked for, give or take the recap's own least.
            assert!(text.len() < budget * 3 + 6_000, "budget {budget}: {} characters", text.len());
        }
    }

    /// An episode the person hid answers nothing: not a day question, not one whose words it holds, not as background.
    #[test]
    fn a_hidden_episode_is_never_read() {
        let f = fx();
        let now = T0 + 16 * 3_600_000;
        episode(&f.c, now - 3_600_000, "Work", "Worked on the sandpiper plan.");
        episode(&f.c, now - 7_200_000, "Work", "Booked the wigeon trip.");
        let id = f.s.recent_episodes(10).unwrap().into_iter().find(|e| e.summary.as_deref().unwrap_or("").contains("wigeon")).unwrap().id;
        assert!(f.s.set_episode_hidden(id, true, now).unwrap());
        let open = ContextFilter::none();
        let day = |q: &str| llm::day_ask::gather_day_ask_context(&f.s, q, now, T0, now, 5, 8_000, &open).unwrap();
        for items in [
            day("Summarize what happened today"),
            day("When is the wigeon trip I booked today?"),
            llm::gather_and_assemble_context(&f.s, "When is the wigeon trip?", now, 5, true, true, &open),
            // A day narrowed by a date filter (an app or person filter reads no episodes).
            {
                let dates = memory::find::FindFilter { start_unix_ms: Some(T0), end_unix_ms: Some(now), ..Default::default() };
                llm::scoped::gather_and_assemble_context_for_window_scoped(&f.s, now, T0, now, 5, true, &open, &f.s.scope_ctx(&dates).unwrap()).unwrap()
            },
        ] {
            assert!(items.iter().any(|i| i.text().contains("sandpiper")), "packed {}", describe(&items));
            assert!(!items.iter().any(|i| i.text().contains("wigeon")), "packed {}", describe(&items));
        }
    }

    /// A question about one thing in the day still finds the line that says it.
    #[test]
    fn a_narrow_question_about_a_day_finds_its_line() {
        let f = fx();
        let now = T0 + 16 * 3_600_000;
        for i in 0..200 {
            capture(&f.s, i, T0 + 8 * 3_600_000 + i * 140_000, &format!("W{i}"), &format!("screen {i} {}", "x ".repeat(150)));
        }
        capture(&f.s, 900, T0 + 9 * 3_600_000, "Mail", "Ana says the plover invoice is 412 dollars");
        let items = llm::day_ask::gather_day_ask_context(&f.s, "How much was the plover invoice today?", now, T0, now, 5, 8_000, &ContextFilter::none()).unwrap();
        assert!(items[0].text().contains("412"), "first: {:?}", items[0]);
    }

    /// An excluded client named only in the part of a long capture that its excerpt would cut off: the capture stays out of a hosted
    /// prompt, and a prompt on this computer that holds its excerpt is still known to carry the client.
    #[test]
    fn an_excerpt_never_hides_an_excluded_client() {
        let f = fx();
        let now = T0 + DAY;
        let client = f.s.create_seed_topic("Zephyrine", &[], None).unwrap();
        f.s.set_client_control(&client.key, &memory::topics::client_controls::ClientControl { exclude_hosted: true, keep_months: None }).unwrap();
        capture(&f.s, 1, now - 1_000, "notice.pdf", &format!("The EIN number is 00-0000000. {} Zephyrine", "form text ".repeat(800)));
        let filter = ContextFilter::load(&f.s);
        let ask = |filter: &ContextFilter| llm::gather_and_assemble_context(&f.s, "What is the EIN number?", now, 5, true, true, filter);
        assert!(ask(&filter).is_empty());
        let local = ask(&ContextFilter::none());
        assert!(local[0].text().contains("00-0000000") && !local[0].text().contains("Zephyrine"));
        assert!(!filter.keeps(&local[0]));
    }
}
