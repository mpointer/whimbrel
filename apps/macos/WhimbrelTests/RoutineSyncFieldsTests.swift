import XCTest
@testable import Whimbrel

final class RoutineSyncFieldsTests: XCTestCase {
    private func routine(_ id: Int64, _ template: String, enabled: Bool, at hhmm: String, model: String = "default") -> CoreRoutine {
        CoreRoutine(id: id, name: template, template: template, scheduleHhmm: hhmm, enabled: enabled, autoApproveWriteActions: false, modelPref: model, createdAtUnixMs: 0)
    }

    /// A custom routine syncs as its own `routine_def` content row (core), never as `routine.<template>.*` settings keys:
    /// there can be ten of them, and the keys are one per template.
    func testCustomRoutinesAreLeftToCoreAndNeverBecomeSettingsKeys() {
        let routines = [routine(1, "daily_brief", enabled: true, at: "08:30"), routine(2, "custom", enabled: true, at: "16:00")]
        XCTAssertFalse(RoutineSyncFields.values(from: routines).keys.contains { $0.hasPrefix("routine.custom.") })
        XCTAssertNil(RoutineSyncFields.change(key: "routine.custom.enabled", value: "false", routines: routines))
        XCTAssertFalse(RoutineSyncFields.isRoutineKey("routine.custom.schedule"))
    }

    /// The list core returns carries a custom routine's own part; a built-in has none.
    func testACustomRoutineDecodesWithItsOwnPart() throws {
        let json = """
        [{"id":1,"name":"Daily Brief","template":"daily_brief","schedule_hhmm":"08:00","enabled":true,"auto_approve_write_actions":false,"model_pref":"default","created_at_unix_ms":0},
         {"id":9,"name":"Promises","template":"custom","schedule_hhmm":"16:00","enabled":false,"auto_approve_write_actions":false,"model_pref":"cheapest","created_at_unix_ms":1,
          "custom":{"uid":"u1","instructions":"List them.","cadence":{"kind":"weekdays","days":[1,5]},"sources":["meetings","gmail"],"window":"last_week","notify":false,"propose_gmail_draft":true,"updated_at_unix_ms":2}}]
        """
        let routines = try JSONDecoder().decode([CoreRoutine].self, from: Data(json.utf8))
        XCTAssertNil(routines[0].custom)
        XCTAssertFalse(routines[0].isCustom)
        let custom = try XCTUnwrap(routines[1].custom)
        XCTAssertTrue(routines[1].isCustom)
        XCTAssertEqual(custom.cadence.kind, "weekdays")
        XCTAssertEqual(custom.cadence.days, [1, 5])
        XCTAssertEqual(custom.sources, ["meetings", "gmail"])
        XCTAssertFalse(custom.notify)
        let draft = try XCTUnwrap(CustomRoutineAdapter.draft(routines[1]))
        XCTAssertEqual(draft.cadence, .weekdays)
        XCTAssertEqual(draft.days, [1, 5])
        XCTAssertEqual(draft.sources, [.meetings, .gmail])
        XCTAssertEqual(draft.window, .lastWeek)
        XCTAssertTrue(draft.proposeGmailDraft)
        XCTAssertFalse(draft.enabled)
        XCTAssertFalse(StarterRoutinesAdapter.starters(routines).contains { $0.isCustom })
    }

    func testRunNowIsOfferedOnEveryRoutineButMeetingPrepAndAwayFollowUp() {
        for t in ["daily_brief", "focus_time", "eod_recap", "weekly_digest", "reply_priorities", "custom"] {
            XCTAssertTrue(CustomRoutineAdapter.offersRunNow(template: t), t)
        }
        XCTAssertFalse(CustomRoutineAdapter.offersRunNow(template: "meeting_prep"))
        XCTAssertFalse(CustomRoutineAdapter.offersRunNow(template: "away_follow_up"))
    }

    func testTheCoreDraftLinesAreRebuiltAndOthersAreLeftAlone() {
        XCTAssertNotNil(RoutineRunText.draftLine("Drafted an email \"Deck \"v2\"\" to ana@example.com. Open it in Gmail to send it yourself."))
        XCTAssertNotNil(RoutineRunText.draftLine("Opened the draft \"Deck\" to ana@example.com in Gmail. Whimbrel did not send it."))
        XCTAssertNotNil(RoutineRunText.draftLine("A custom routine may only propose an email draft. Nothing was done."))
        XCTAssertNil(RoutineRunText.draftLine("Three meetings today."))
        XCTAssertEqual(RoutineRunText.summary("Three meetings today.", outputJson: "{}"), "Three meetings today.")
    }

    func testRunNowAndSaveRepliesDecode() {
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":true,"data":{"outcome":"recording","runs":[]}}"#), .recording)
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":true,"data":{"outcome":"ran","runs":[]}}"#), .ran([], skipped: []))
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":true,"data":{"outcome":"not_runnable","runs":[]}}"#), .notRunnable)
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":false,"error":{"kind":"db","detail":"database is locked"}}"#),
                       .failed(kind: "db", detail: "database is locked"))
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":false,"error":{"kind":"bad_input"}}"#), .failed(kind: "bad_input", detail: ""))
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":true,"data":{"outcome":"later","runs":[]}}"#), .unreadable)
        XCTAssertEqual(CoreMemoryStore.runNowOutcome("not json"), .unreadable)
    }

    func testRunNowSaysWhyItDidNotRun() {
        XCTAssertEqual(CustomRoutineAdapter.runNowText(.failed(kind: "db", detail: "database is locked"), name: "EOD Recap"),
                       "Couldn't run EOD Recap. The database said: database is locked")
        XCTAssertEqual(CustomRoutineAdapter.runNowText(.failed(kind: "bad_input", detail: "Today's calendar events did not read."), name: "EOD Recap"),
                       "Couldn't run EOD Recap. Today's calendar events did not read.")
        XCTAssertEqual(CustomRoutineAdapter.runNowText(.failed(kind: "db", detail: ""), name: "EOD Recap"), "Couldn't run it. Try again.")
        XCTAssertTrue(CustomRoutineAdapter.runNowText(.paused, name: "EOD Recap").hasPrefix("Routines are paused"))
        XCTAssertTrue(CustomRoutineAdapter.runNowText(.notStarted, name: "EOD Recap").hasPrefix("Routines have not started"))
        XCTAssertTrue(CustomRoutineAdapter.runNowText(.unreadable, name: "EOD Recap").hasPrefix("Couldn't read what the run did"))
        XCTAssertEqual(CoreMemoryStore.customEnvelope(#"{"ok":true,"data":{"id":42}}"#), .success(42))
        XCTAssertEqual(CoreMemoryStore.customEnvelope(#"{"ok":false,"error":{"kind":"limit_reached"}}"#), .failure(CoreCustomRoutineError(code: "limit_reached")))
    }

    func testScheduledCheckThatCannotRunSaysWhy() {
        XCTAssertEqual(RoutineTickProblem.kind(tick: .paused, prepFailed: false), .paused)
        XCTAssertEqual(RoutineTickProblem.kind(tick: .noAnswer, prepFailed: false), .failed)
        XCTAssertNil(RoutineTickProblem.kind(tick: .ran([], skipped: []), prepFailed: false))
        XCTAssertEqual(RoutineTickProblem.kind(tick: .ran([], skipped: []), prepFailed: true), .failed, "Meeting Prep's check failing counts")
        XCTAssertNil(RoutineTickProblem.kind(tick: nil, prepFailed: false), "waiting for the person's own model request is not a problem")

        let start = Date(timeIntervalSince1970: 1_765_300_000)
        let first = RoutineTickProblem.next(current: nil, kind: .paused, now: start)
        XCTAssertEqual(first, RoutineTickProblem(kind: .paused, since: start))
        XCTAssertEqual(first?.isShown, false, "one paused check shows nothing")
        let second = RoutineTickProblem.next(current: first, kind: .paused, now: start.addingTimeInterval(60))
        XCTAssertEqual(second?.isShown, true, "two paused checks in a row show the note")
        XCTAssertEqual(second?.since, start, "since the first missed check")
        XCTAssertEqual(RoutineTickProblem.next(current: second, kind: .paused, now: start.addingTimeInterval(120)), second, "more of the same changes nothing")
        XCTAssertNil(RoutineTickProblem.next(current: first, kind: nil, now: start.addingTimeInterval(60)), "paused then a check that ran clears it")
        let afterSuccess = RoutineTickProblem.next(current: nil, kind: .paused, now: start.addingTimeInterval(120))
        XCTAssertEqual(afterSuccess?.isShown, false, "a check that ran resets the count")
        let failed = RoutineTickProblem.next(current: first, kind: .failed, now: start.addingTimeInterval(60))
        XCTAssertEqual(failed?.since, start.addingTimeInterval(60), "a new problem restarts")
        XCTAssertEqual(failed?.isShown, true, "couldn't check shows at once")
        XCTAssertEqual(RoutineTickProblem.next(current: nil, kind: .noStore, now: start)?.isShown, true, "no database shows at once")

        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/New_York")!
        let paused = CustomRoutineAdapter.tickProblemText(RoutineTickProblem(kind: .paused, since: start), now: start, calendar: calendar)
        XCTAssertTrue(paused.hasPrefix("Scheduled routines haven't run since "))
        XCTAssertTrue(paused.hasSuffix("Routines are paused while a client's items are deleted. If this lasts, quit and reopen Whimbrel."))
        XCTAssertTrue(CustomRoutineAdapter.tickProblemText(RoutineTickProblem(kind: .failed, since: start), now: start, calendar: calendar)
            .hasSuffix("Whimbrel couldn't check which routines are due. It tries again every minute."))
        XCTAssertEqual(CustomRoutineAdapter.tickProblemText(RoutineTickProblem(kind: .noStore, since: start), now: start, calendar: calendar),
                       "Scheduled routines can't run because Whimbrel's database didn't open. Quit and reopen Whimbrel.")
    }

    // MARK: Why a routine was skipped (#1273)

    func testATickReplyReadsItsSkipsAndItsError() {
        let reply = #"""
        {"ok":true,"data":[],"skipped":[
          {"routine_id":1,"reason":"spend_cap","reset_at_unix_ms":1765411200000},
          {"routine_id":2,"reason":"budget_spent","provider":"openai"},
          {"routine_id":3,"reason":"no_model_answered","failures":[{"kind":"network","provider":"openai"},{"kind":"ollama_not_running"}]},
          {"routine_id":4,"reason":"last_run_unreadable","detail":"database is locked"},
          {"routine_id":5,"reason":"not_saved","detail":"disk I/O error"},
          {"routine_id":6,"reason":"a_later_reason"},
          {"reason":"spend_cap"}
        ]}
        """#
        XCTAssertEqual(CoreTickOutcome.parse(reply), .ran([], skipped: [
            CoreRoutineSkip(routineId: 1, reason: .spendCap(resetAt: Date(timeIntervalSince1970: 1_765_411_200))),
            CoreRoutineSkip(routineId: 2, reason: .budgetSpent(provider: "openai")),
            CoreRoutineSkip(routineId: 3, reason: .noModelAnswered(.ollamaNotRunning)),
            CoreRoutineSkip(routineId: 4, reason: .lastRunUnreadable(detail: "database is locked")),
            CoreRoutineSkip(routineId: 5, reason: .notSaved(detail: "disk I/O error")),
            CoreRoutineSkip(routineId: 6, reason: .other),
        ]), "an entry that does not read is left out, not the whole list")
        XCTAssertEqual(CoreTickOutcome.parse(#"{"ok":true,"data":[]}"#), .ran([], skipped: []), "an older core has no list")
        XCTAssertEqual(CoreTickOutcome.parse(#"{"ok":false,"error":{"kind":"db","detail":"database is locked"}}"#),
                       .failed(kind: "db", detail: "database is locked"))
        XCTAssertEqual(CoreTickOutcome.parse("not json"), .noAnswer)
        XCTAssertEqual(CoreMemoryStore.runNowOutcome(#"{"ok":true,"data":{"outcome":"ran","runs":[],"skipped":[{"routine_id":2,"reason":"budget_spent","provider":"openai"}]}}"#),
                       .ran([], skipped: [CoreRoutineSkip(routineId: 2, reason: .budgetSpent(provider: "openai"))]))
    }

    func testEachReasonSaysWhyInItsApprovedWords() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/New_York")!
        let now = Date(timeIntervalSince1970: 1_765_380_000) // Dec 10, 2025, 10:20 AM in New York
        let reset = Date(timeIntervalSince1970: 1_765_411_200) // the next UTC midnight, 7:00 PM in New York
        let spend = CustomRoutineAdapter.skipReasonText(.spendCap(resetAt: reset), now: now, calendar: calendar)
        XCTAssertEqual(spend, "Today's AI spending limit is reached. It resets at \(reset.formatted(date: .omitted, time: .shortened)).")
        XCTAssertEqual(CustomRoutineAdapter.skipReasonText(.budgetSpent(provider: "openai")), "Your monthly OpenAI budget is used up.")
        XCTAssertEqual(CustomRoutineAdapter.skipReasonText(.noModelAnswered(.ollamaNotRunning)),
                       CoreLLMError.providerFailureBecause(.ollamaNotRunning).userFacingMessage)
        XCTAssertEqual(CustomRoutineAdapter.skipReasonText(.noModelAnswered(nil)), CoreLLMError.providerFailure.userFacingMessage)
        XCTAssertEqual(CustomRoutineAdapter.skipReasonText(.lastRunUnreadable(detail: "database is locked")),
                       "Whimbrel couldn't read this routine's last run. The database said: database is locked")
        XCTAssertEqual(CustomRoutineAdapter.skipReasonText(.notSaved(detail: "disk I/O error")),
                       "The answer couldn't be saved. The database said: disk I/O error")
        XCTAssertNil(CustomRoutineAdapter.skipReasonText(.other))

        let note = RoutineSkipNote(reason: .budgetSpent(provider: "openai"), since: now)
        XCTAssertEqual(CustomRoutineAdapter.skipNoteText(note, now: now, calendar: calendar),
                       "Didn't run at \(now.formatted(date: .omitted, time: .shortened)). Your monthly OpenAI budget is used up.")
        XCTAssertNil(CustomRoutineAdapter.skipNoteText(RoutineSkipNote(reason: .other, since: now), now: now, calendar: calendar))

        XCTAssertEqual(CustomRoutineAdapter.runNowText(.ran([], skipped: [CoreRoutineSkip(routineId: 2, reason: .budgetSpent(provider: "openai"))]), name: "EOD Recap"),
                       "EOD Recap didn't run. Your monthly OpenAI budget is used up.")
        XCTAssertEqual(CustomRoutineAdapter.runNowText(.ran([], skipped: []), name: "EOD Recap"),
                       "EOD Recap didn't run. The spend cap or a budget stopped it.", "no reason given keeps the old line")
    }

    func testSkipsLastUntilACheckNoLongerSkipsTheRoutine() {
        let start = Date(timeIntervalSince1970: 1_765_380_000)
        let later = start.addingTimeInterval(60)
        let spend = CoreSkipReason.spendCap(resetAt: start.addingTimeInterval(3600))
        let first = RoutineSkipNote.next(current: [:], tick: .ran([], skipped: [CoreRoutineSkip(routineId: 1, reason: spend)]), now: start)
        XCTAssertEqual(first, [1: RoutineSkipNote(reason: spend, since: start)])
        let budget = CoreSkipReason.budgetSpent(provider: "openai")
        let second = RoutineSkipNote.next(current: first, tick: .ran([], skipped: [CoreRoutineSkip(routineId: 1, reason: budget)]), now: later)
        XCTAssertEqual(second, [1: RoutineSkipNote(reason: budget, since: start)], "the latest reason, since the first skip")
        XCTAssertEqual(RoutineSkipNote.next(current: second, tick: .paused, now: later), second, "a paused check says nothing new")
        XCTAssertEqual(RoutineSkipNote.next(current: second, tick: .noAnswer, now: later), second, "nor does a failed one")
        XCTAssertEqual(RoutineSkipNote.next(current: second, tick: nil, now: later), second, "nor one that waited")
        XCTAssertEqual(RoutineSkipNote.next(current: second, tick: .ran([], skipped: []), now: later), [:], "a check that no longer skips it clears it")
    }

    func testAFailedCheckSaysWhatTheDatabaseSaid() {
        XCTAssertEqual(RoutineTickProblem.databaseDetail(tick: .failed(kind: "db", detail: "database is locked")), "database is locked")
        XCTAssertNil(RoutineTickProblem.databaseDetail(tick: .failed(kind: "bad_input", detail: "x")), "only the database's own words")
        XCTAssertNil(RoutineTickProblem.databaseDetail(tick: .failed(kind: "db", detail: " ")))
        XCTAssertNil(RoutineTickProblem.databaseDetail(tick: .ran([], skipped: [])))

        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "America/New_York")!
        let start = Date(timeIntervalSince1970: 1_765_300_000)
        let first = RoutineTickProblem.next(current: nil, kind: .failed, detail: "database is locked.", now: start)
        XCTAssertTrue(CustomRoutineAdapter.tickProblemText(first!, now: start, calendar: calendar)
            .hasSuffix("Whimbrel couldn't check which routines are due. The database said: database is locked. It tries again every minute."))
        let next = RoutineTickProblem.next(current: first, kind: .failed, detail: "disk I/O error", now: start.addingTimeInterval(60))
        XCTAssertEqual(next?.since, start, "a new detail does not restart the problem")
        XCTAssertEqual(next?.databaseDetail, "disk I/O error", "it shows the latest")
    }

    func testKeysAreStable() {
        XCTAssertEqual(RoutineSyncFields.key(template: "daily_brief", field: .enabled), "routine.daily_brief.enabled")
        XCTAssertEqual(RoutineSyncFields.key(template: "reply_priorities", field: .schedule), "routine.reply_priorities.schedule")
        XCTAssertEqual(RoutineSyncFields.key(template: "daily_brief", field: .modelPref), "routine.daily_brief.model_pref")
    }

    func testModelPrefSyncsInTheThreeShapesCoreAccepts() {
        let routines = [routine(7, "daily_brief", enabled: true, at: "08:30", model: "cheapest")]
        XCTAssertEqual(RoutineSyncFields.values(from: routines)["routine.daily_brief.model_pref"], "cheapest")
        for good in ["default", "cheapest", "anthropic/claude-sonnet-5", "ollama/gemma4:12b", "openrouter/vendor/model:free"] {
            XCTAssertEqual(RoutineSyncFields.change(key: "routine.daily_brief.model_pref", value: good, routines: routines), .modelPref(id: 7, good), good)
        }
        for bad in ["", "cheap", "anthropic", "anthropic/", "venice/llama"] {
            XCTAssertNil(RoutineSyncFields.change(key: "routine.daily_brief.model_pref", value: bad, routines: routines), bad)
        }
    }

    /// The four routines that may run in the cloud (the runner needs their on/off, time and model) and Reply
    /// Priorities (it fails over). Focus Time writes to the calendar: its settings stay on this device.
    func testTheCloudTemplatesAndReplyPrioritiesAreSyncedButNotFocusTime() {
        let routines = [
            routine(1, "daily_brief", enabled: true, at: "08:30"),
            routine(2, "focus_time", enabled: true, at: "09:00"),
            routine(3, "eod_recap", enabled: true, at: "17:00"),
            routine(4, "reply_priorities", enabled: false, at: "10:00"),
            routine(5, "weekly_digest", enabled: false, at: "16:00"),
            routine(6, "meeting_prep", enabled: true, at: "08:00"),
        ]
        let values = RoutineSyncFields.values(from: routines)
        XCTAssertEqual(values, [
            "routine.daily_brief.enabled": "true", "routine.daily_brief.schedule": "08:30", "routine.daily_brief.model_pref": "default",
            "routine.reply_priorities.enabled": "false", "routine.reply_priorities.schedule": "10:00", "routine.reply_priorities.model_pref": "default",
            "routine.eod_recap.enabled": "true", "routine.eod_recap.schedule": "17:00", "routine.eod_recap.model_pref": "default",
            "routine.weekly_digest.enabled": "false", "routine.weekly_digest.schedule": "16:00", "routine.weekly_digest.model_pref": "default",
            "routine.meeting_prep.enabled": "true", "routine.meeting_prep.schedule": "08:00", "routine.meeting_prep.model_pref": "default",
        ])
        XCTAssertEqual(RoutineSyncFields.change(key: "routine.eod_recap.enabled", value: "false", routines: routines), .enabled(id: 3, false))
    }

    func testCloudCloudGrantAndReadyByRoundTripForEodRecapAndMeetingPrep() {
        let cloud = ["eod_recap": true, "meeting_prep": false]
        let readyBy = ["eod_recap": "17:45"]
        let grants = ["eod_recap": ["meeting", "items:transcript", "routine_run"], "meeting_prep": ["meeting", "meeting_prep"]]
        let values = RoutineSyncFields.cloudValues(cloud: cloud, readyBy: readyBy, grants: grants)
        XCTAssertEqual(values["routine.eod_recap.cloud"], "true")
        XCTAssertEqual(values["routine.meeting_prep.cloud"], "false")
        XCTAssertEqual(values["routine.eod_recap.readyBy"], "17:45")
        XCTAssertNil(values["routine.meeting_prep.readyBy"], "no ready-by chosen: nothing pushed")
        // The grant is pushed only while the routine is in the cloud, as core's list.
        XCTAssertEqual(values["routine.meeting_prep.cloudGrant"], "[]")
        for (key, value) in values {
            XCTAssertNotNil(RoutineSyncFields.cloudChange(key: key, value: value), key)
        }
        XCTAssertEqual(RoutineSyncFields.cloudChange(key: "routine.eod_recap.cloud", value: values["routine.eod_recap.cloud"]!), .cloud(template: "eod_recap", true))
        XCTAssertEqual(RoutineSyncFields.cloudChange(key: "routine.meeting_prep.cloud", value: "false"), .cloud(template: "meeting_prep", false))
        XCTAssertEqual(RoutineSyncFields.cloudChange(key: "routine.eod_recap.readyBy", value: "17:45"), .readyBy(template: "eod_recap", "17:45"))
        XCTAssertEqual(RoutineSyncFields.cloudChange(key: "routine.eod_recap.cloudGrant", value: values["routine.eod_recap.cloudGrant"]!),
                       .cloudGrant(template: "eod_recap", ["meeting", "items:transcript", "routine_run"]))
        XCTAssertEqual(RoutineSyncFields.cloudKey(template: "meeting_prep", field: .cloudGrant), "routine.meeting_prep.cloudGrant")
        // Malformed values are not applied, so they are pulled again.
        XCTAssertNil(RoutineSyncFields.cloudChange(key: "routine.eod_recap.cloud", value: "yes"))
        XCTAssertNil(RoutineSyncFields.cloudChange(key: "routine.eod_recap.readyBy", value: "5pm"))
        XCTAssertNil(RoutineSyncFields.cloudChange(key: "routine.eod_recap.cloudGrant", value: "meeting"))
        // Cloud fields are not routine-row fields: they never go to the store path.
        XCTAssertFalse(RoutineSyncFields.isRoutineKey("routine.eod_recap.cloud"))
        XCTAssertTrue(RoutineSyncFields.isCloudKey("routine.eod_recap.readyBy"))
    }

    func testAnUnknownTemplateKeyIsIgnored() {
        let routines = [routine(1, "daily_brief", enabled: true, at: "08:30"), routine(2, "focus_time", enabled: true, at: "09:00")]
        for key in ["routine.reply_priorities.cloud", "routine.focus_time.cloud", "routine.away_follow_up.readyBy", "routine.someday.cloud"] {
            XCTAssertFalse(RoutineSyncFields.isCloudKey(key), key)
            XCTAssertNil(RoutineSyncFields.cloudChange(key: key, value: "true"), key)
        }
        for key in ["routine.focus_time.enabled", "routine.someday.enabled", "routine.daily_brief.colour", "routine.daily_brief"] {
            XCTAssertFalse(RoutineSyncFields.isRoutineKey(key), key)
            XCTAssertNil(RoutineSyncFields.change(key: key, value: "true", routines: routines), key)
        }
        XCTAssertNil(RoutineSyncFields.cloudValues(cloud: ["reply_priorities": true, "focus_time": true], readyBy: [:], grants: [:])["routine.reply_priorities.cloud"])
        XCTAssertTrue(RoutineSyncFields.cloudValues(cloud: ["focus_time": true], readyBy: ["focus_time": "09:00"], grants: [:]).keys.allSatisfy { !$0.contains("focus_time") })
    }

    func testAPulledValueMapsToTheLocalRoutineOfThatTemplate() {
        let routines = [routine(7, "daily_brief", enabled: true, at: "08:30")]
        XCTAssertEqual(RoutineSyncFields.change(key: "routine.daily_brief.enabled", value: "false", routines: routines), .enabled(id: 7, false))
        XCTAssertEqual(RoutineSyncFields.change(key: "routine.daily_brief.schedule", value: "12:00", routines: routines), .schedule(id: 7, "12:00"))
    }

    func testBadOrUnknownInputIsRejectedSoItRetriesNextSync() {
        let routines = [routine(7, "daily_brief", enabled: true, at: "08:30")]
        XCTAssertNil(RoutineSyncFields.change(key: "routine.daily_brief.schedule", value: "25:99", routines: routines))
        XCTAssertNil(RoutineSyncFields.change(key: "routine.daily_brief.schedule", value: "8:30", routines: routines))
        XCTAssertNil(RoutineSyncFields.change(key: "routine.daily_brief.enabled", value: "yes", routines: routines))
        XCTAssertNil(RoutineSyncFields.change(key: "routine.focus_time.enabled", value: "true", routines: [routine(1, "focus_time", enabled: false, at: "17:00")]))
        XCTAssertNil(RoutineSyncFields.change(key: "routine.reply_priorities.enabled", value: "true", routines: routines), "not seeded yet")
        XCTAssertNil(RoutineSyncFields.change(key: "other.key", value: "true", routines: routines))
    }

    /// Task 0's carry: the runner writes `cloud.runner.lastRun`, and later versions may write other `cloud.*`
    /// keys. This Mac keeps the last-run time for Settings, ignores what it does not know, and never pushes them.
    @MainActor
    func testUnknownCloudPulledKeysAreToleratedAndTheRunnersLastRunIsKept() {
        let suite = "RoutineSyncFieldsTests.cloud"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let cloud = CloudRoutineSettings(defaults: defaults)
        let sync = SettingsSyncCoordinator(
            routing: RoutingSettings(), retention: RetentionSettings(), promptLibrary: PromptLibrarySettings(),
            profile: ProfileSettings(defaults: defaults), routineHost: RoutineHostSettings(defaults: defaults),
            syncState: SyncState(signIn: nil, worker: nil), cloudRoutines: cloud
        )
        func field(_ v: String, deleted: Bool = false) -> CoreMemoryStore.SyncSettingsField {
            CoreMemoryStore.SyncSettingsField(value: v, updatedAtUnixMs: 5, isDeleted: deleted)
        }
        XCTAssertTrue(sync.apply(fieldKey: "cloud.runner.lastRun", field: field("1763190000000")))
        XCTAssertEqual(cloud.runnerLastRunMs, 1_763_190_000_000)
        XCTAssertEqual(CloudRoutineSettings(defaults: defaults).runnerLastRunMs, 1_763_190_000_000, "kept across launches")
        XCTAssertFalse(sync.apply(fieldKey: "cloud.runner.lastRun", field: field("soon")))
        XCTAssertEqual(cloud.runnerLastRunMs, 1_763_190_000_000, "an unreadable value keeps the last good time")
        XCTAssertFalse(sync.apply(fieldKey: "cloud.run_request.abc", field: field("{}")))
        XCTAssertFalse(sync.apply(fieldKey: "cloud.somethingNew", field: field("x")))
        XCTAssertFalse(sync.apply(fieldKey: "routine.eod_recap.cloud", field: field("true", deleted: true)))
        XCTAssertTrue(sync.apply(fieldKey: "routine.eod_recap.cloud", field: field("true")))
        XCTAssertTrue(cloud.isCloud("eod_recap"))
        XCTAssertTrue(sync.apply(fieldKey: "routine.eod_recap.readyBy", field: field("17:30")))
        XCTAssertEqual(cloud.readyBy["eod_recap"], "17:30")
        XCTAssertTrue(sync.apply(fieldKey: "profile.timeZone", field: field("Europe/Paris")), "another device's zone is accepted, not an error")

        let pushed = sync.gatherLocalSettings().fields
        XCTAssertNil(pushed["cloud.runner.lastRun"], "the heartbeat is the runner's; this Mac never pushes it")
        XCTAssertEqual(pushed["profile.timeZone"]?.value, TimeZone.current.identifier)
        XCTAssertEqual(pushed["routine.eod_recap.cloud"]?.value, "true")
        XCTAssertEqual(pushed["routine.eod_recap.readyBy"]?.value, "17:30")
        XCTAssertTrue(pushed["routine.eod_recap.cloudGrant"]?.value.contains("\"meeting\"") == true, "core's grant list")
        XCTAssertNil(pushed["routine.reply_priorities.cloud"])
    }

    func testRoutineKeysAreRecognised() {
        XCTAssertTrue(RoutineSyncFields.isRoutineKey("routine.daily_brief.enabled"))
        XCTAssertFalse(RoutineSyncFields.isRoutineKey("routines.primaryDeviceId"))
    }
}
