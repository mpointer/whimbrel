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

    /// Screen text that holds none of the questions' words, about `chars` long. Its numbers differ with `seed`, so two screens are not
    /// near-identical copies of one another.
    fn screen_text(seed: i64, chars: usize) -> String {
        let cities = ["Lisbon", "Porto", "Madrid", "Seville", "Valencia", "Bilbao", "Malaga", "Granada"];
        let mut out = String::new();
        for k in 0.. {
            if out.len() >= chars {
                break;
            }
            let n = seed * 97 + k * 13;
            out.push_str(&format!(
                "Row {seed}-{k}: {} from {} EUR, {} reviews, rated {}.{}, free cancellation until {} May, ref {n}. ",
                cities[(n % 8) as usize],
                40 + n % 160,
                n % 900,
                6 + n % 4,
                n % 10,
                1 + n % 28
            ));
        }
        out.chars().take(chars).collect()
    }

    /// A busy recent day around an old answer, all in the last few hours: long screen captures, transcript lines, slides and other
    /// meetings' summaries that hold most of the question's words but not the answer; routine runs and episodes that hold none of
    /// them; two waiting threads.
    fn a_busy_recent_day(f: &Fx, now: i64, screens: &[&str], lines: &[&str], slides: &[&str], summaries: &[&str]) {
        for (i, lead) in screens.iter().enumerate() {
            let i = i as i64;
            capture(&f.s, 200 + i, now - (i + 1) * 1_800_000, &format!("Tab {i}"), &format!("{lead} {}", screen_text(i, 1_850)));
        }
        let id = f
            .s
            .insert_meeting(&memory::NewMeeting {
                device_id: "d".into(),
                start_unix_ms: now - 6 * 3_600_000,
                end_unix_ms: Some(now - 5 * 3_600_000),
                title: "Standup".into(),
                attendees: vec![],
                trigger: memory::MeetingTrigger::Manual,
                audio_path: None,
                status: memory::MeetingStatus::Completed,
            })
            .unwrap();
        let segs: Vec<_> = lines
            .iter()
            .enumerate()
            .map(|(i, text)| memory::NewTranscriptSegment { meeting_id: id, start_cs: i as i64 * 1_000, speaker_label: "Me".into(), text: (*text).into() })
            .collect();
        f.s.insert_transcript_segments(&segs).unwrap();
        for (i, text) in slides.iter().enumerate() {
            f.s.insert_meeting_snapshot(&memory::NewMeetingSnapshot {
                meeting_id: id,
                captured_unix_ms: now - 6 * 3_600_000 + i as i64 * 60_000,
                file_path: format!("slide-{i}.png"),
                width: 1280,
                height: 720,
                ocr_text: (*text).into(),
            })
            .unwrap();
        }
        for (i, tldr) in summaries.iter().enumerate() {
            meeting(&f.s, now - (8 + i as i64) * 3_600_000, &format!("Sync {i}"), tldr, 4);
        }
        let routine = f
            .s
            .insert_routine(&memory::NewRoutine { name: "Daily Brief".into(), template: memory::RoutineTemplate::DailyBrief, schedule_hhmm: "08:00".into(), enabled: true })
            .unwrap();
        for i in 0..5 {
            f.s.insert_routine_run(&memory::NewRoutineRun {
                routine_id: routine,
                ran_at_unix_ms: now - i * 3_600_000,
                status: memory::RunStatus::Success,
                output_summary: format!("Morning brief {i}: three meetings today, standup at ten, design review after lunch. {}", screen_text(50 + i, 300)),
                output_json: "{}".into(),
            })
            .unwrap();
        }
        for i in 0..10 {
            episode(&f.c, now - i * 2_400_000, "Work", &format!("Episode {i}: reviewed pull requests and answered messages. {}", screen_text(80 + i, 250)));
        }
        for (i, subject) in ["Contract renewal", "Invoice question"].into_iter().enumerate() {
            let i = i as i64;
            f.c.execute(
                "INSERT INTO threads (source, external_thread_id, account_email, subject, message_count, last_activity_ts_unix_ms, last_message_from, status, summarize_status, summary, created_at_unix_ms, updated_at_unix_ms) \
                 VALUES ('gmail', ?1, 'me@example.com', ?2, 2, ?3, 'ana@example.com', 'waiting_on_me', 'summarized', ?4, ?3, ?3)",
                rusqlite::params![format!("t{i}"), subject, now - i * 3_600_000, format!("Ana asks for a reply about the {subject}.")],
            )
            .unwrap();
        }
    }

    /// The pre-1.0 miss the eval cannot score: an answer only a month-old episode's summary holds, on a day whose fresher items each
    /// hold two of the question's three words and fill the context.
    #[test]
    fn an_answer_only_an_episode_summary_holds_reaches_the_context() {
        let f = fx();
        let now = T0 + 100 * DAY;
        episode(
            &f.c,
            now - 30 * DAY,
            "Travel",
            "Planned the team trip with Sam and Ana: agreed to book the Alfama Lodge hotel for the offsite, twelve rooms from the 3rd to \
             the 6th with breakfast included. The deposit of 1,800 EUR is due at the end of the month, the rooming list goes to the front \
             desk a week before, and Ana checks the train times from Porto. A second option, Casa do Rio, was kept as a fallback.",
        );
        a_busy_recent_day(
            &f,
            now,
            &[
                "Hotel search for my sister's visit: book by Friday.",
                "Offsite agenda draft: book the speakers.",
                "Is the hotel near the offsite? Ask Sam.",
                "Hotel loyalty page: book with points.",
                "Offsite budget sheet, with the hotel line empty.",
            ],
            &[
                "I still have to book a hotel for the conference in May.",
                "The offsite schedule changed again, so book the room later.",
                "Is the hotel near the offsite venue, or across the river?",
                "Book the hotel shuttle before Friday.",
                "Book the offsite caterer once Sam confirms numbers.",
            ],
            &[
                "Offsite: goals, agenda and who will book the speakers.",
                "Hotel options for the sales kickoff: book before March.",
                "Offsite logistics: is a hotel even needed?",
                "Book the photographer and the hotel for the launch.",
                "Offsite survey results and next steps.",
            ],
            &[
                "Discussed the offsite agenda; Ana will book the speakers.",
                "Sales kickoff: the hotel shortlist is out, nobody has booked yet.",
                "Offsite budget review: the hotel line is still open.",
            ],
        );
        let items = llm::gather_and_assemble_context(&f.s, "Which hotel did we book for the offsite?", now, 5, true, true, &ContextFilter::none());
        assert!(items.iter().any(|i| matches!(i, ContextItem::Episode(_)) && i.text().contains("Alfama")), "packed {}", describe(&items));
    }

    /// The same, for a three-week-old meeting's summary (the meeting-632 miss, RESUME.md): the fresher items each hold four of the
    /// question's five words.
    #[test]
    fn an_answer_only_a_meeting_summary_holds_reaches_the_context() {
        let f = fx();
        let now = T0 + 100 * DAY;
        meeting(
            &f.s,
            now - 21 * DAY,
            "Events",
            "Agreed to pick Harbor Hall as the venue for the spring gala dinner on 14 March. It seats 220, the deposit of 4,000 EUR is \
             paid, and the contract allows a final headcount two weeks before. Ana handles catering and the menu tasting, Sam books the \
             band, and the old shortlist (Riverside Rooms, the Glasshouse) is dropped. Invitations go out on 1 February.",
            40,
        );
        a_busy_recent_day(
            &f,
            now,
            &[
                "Spring gala dinner: pick the menu.",
                "Venue floor plan for the gala dinner, pick a table layout.",
                "Spring venue tour: pick a dinner date.",
                "Pick the spring gala venue photos.",
                "Spring gala venue parking for the dinner crew.",
            ],
            &[
                "We should pick the menu for the spring gala dinner soon.",
                "The venue wants a headcount for the gala dinner, pick a date.",
                "Pick a dinner spot near the venue for the spring offsite.",
                "That venue had no parking for the spring gala.",
                "Spring gala dinner tickets went on sale at the venue.",
            ],
            &[
                "Spring gala: pick the dinner speakers.",
                "Venue options for the gala dinner.",
                "Spring dinner: who will pick the venue?",
                "Gala venue: pick the spring theme.",
                "Spring gala dinner budget by venue.",
            ],
            &[
                "Spring gala dinner: we still have to pick the speakers.",
                "Venue walk-through: the gala dinner needs a stage, pick one by Friday.",
            ],
        );
        let items = llm::gather_and_assemble_context(&f.s, "What venue did we pick for the spring gala dinner?", now, 5, true, true, &ContextFilter::none());
        assert!(
            items.iter().any(|i| matches!(i, ContextItem::Transcript(t) if t.id < 0) && i.text().contains("Harbor Hall")),
            "packed {}",
            describe(&items)
        );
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

    /// Texts holding "kite" embed to one unit vector and every other text to an orthogonal one (as in `memory`'s lib tests and
    /// `core/llm/tests/ask_floor.rs`), so "kitesurf" is near the question "kite" and shares no word with it.
    struct TwoAxisEmbedder;
    impl memory::Embedder for TwoAxisEmbedder {
        fn embed(&self, text: &str) -> Result<Vec<f32>, memory::EmbeddingError> {
            let mut v = vec![0.0; memory::EMBEDDING_OUTPUT_DIM];
            v[usize::from(!text.to_lowercase().contains("kite"))] = 1.0;
            Ok(v)
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    /// Keeps every prompt it is sent, then fails, so the chain walk reaches every link.
    struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<(llm::Provider, String)>>>, llm::Provider);
    impl llm::LlmClient for Recorder {
        fn complete(&self, prompt: &str) -> Result<llm::Completion, llm::LlmError> {
            self.0.lock().unwrap().push((self.1, prompt.to_string()));
            Err(llm::LlmError::Network("next".into()))
        }
    }

    /// Limited Use holds for the meaning search too: a Gmail message found only by its meaning reaches a link that may receive
    /// Google data and never one that may not (Gemini without confirmed billing, the default), as the keyword search's does
    /// (`ask::tests::each_link_gets_gmail_text_only_when_it_may_receive_it`).
    #[test]
    fn a_link_not_allowed_google_data_gets_no_gmail_thread_found_by_meaning() {
        let dir = tempfile::tempdir().unwrap();
        let s = memory::Store::open_with_embedder(&dir.path().join("q.db"), std::sync::Arc::new(TwoAxisEmbedder)).unwrap();
        let now = crate::util::now_unix_ms();
        capture(&s, 1, now - 2_000, "Notes", "kitesurf gear list on screen");
        s.upsert_email_items(&[memory::NewEmailItem {
            device_id: "d".into(),
            external_id: "m-1".into(),
            ts_unix_ms: now - 1_000,
            from: "Priya <priya@x.com>".into(),
            to: "me@x.com".into(),
            subject: "Saturday".into(),
            body_text: "GMAILSECRET kitesurf lessons start at nine".into(),
            gmail_thread_id: "t-1".into(),
            account_email: "me@x.com".into(),
            ..Default::default()
        }])
        .unwrap();
        while s.run_thread_state_sync_job(now).unwrap() {}
        while s.reindex_batch(100).unwrap() > 0 {}
        assert!(s.search_email_thread_keyword("kite", 5).unwrap().is_empty(), "no word in common");
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let link = |provider: llm::Provider, model: &str| llm::ChainLink { provider, model: model.into(), client: Box::new(Recorder(seen.clone(), provider)) };
        let chain = vec![link(llm::Provider::Google, "gemini-2.5-flash"), link(llm::Provider::Anthropic, "claude")];
        let _ = crate::ask::answer_with(&s, "kite", &crate::exclusion::RequestOrigin::AskBar, 10, &[], &crate::routing::RoutingConfig::default(), || chain, Vec::new);
        let prompts = seen.lock().unwrap().clone();
        let prompt = |p: llm::Provider| prompts.iter().find(|(q, _)| *q == p).map(|(_, text)| text.clone()).unwrap_or_else(|| panic!("{p:?} got no prompt: {prompts:?}"));
        let google = prompt(llm::Provider::Google);
        assert!(!google.contains("GMAILSECRET") && google.contains("kitesurf gear list"), "{google}");
        // Control: the link that may receive it gets the message, so the meaning search did find it.
        assert!(prompt(llm::Provider::Anthropic).contains("GMAILSECRET"));
    }
}
