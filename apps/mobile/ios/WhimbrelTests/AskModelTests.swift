import XCTest
@testable import Whimbrel

/// Scripted backend: records every call, replays the events it is given.
final class FakeAskBackend: AskBackend, @unchecked Sendable {
    var prepareResult: PrepareResult = .ok(prepareId: "p1", prompt: "PROMPT")
    /// When set, successive `prepare` calls hand out these ids in order (then `prepareResult`).
    var prepareIds: [String] = []
    var events: [InferenceEvent] = []
    /// When true the stream stays open until it is cancelled (a run the user stops).
    var holdOpen = false
    /// Nanoseconds `prepare` takes, so a test can stop mid-prepare.
    var prepareDelay: UInt64 = 0
    var finalizeResult: [CitationCard]? = []
    private let lock = NSLock()
    private var _discards: [String] = []
    private var _finalizes: [String] = []
    private var _finalizeModels: [String] = []
    private var _notes: [(provider: AskProvider, requested: String, answered: String)] = []
    private var _streams: [(model: String, provider: AskProvider, key: String)] = []
    private var _routing: [String] = []
    private var _history: [String] = []
    var discards: [String] { lock.lock(); defer { lock.unlock() }; return _discards }
    var finalizes: [String] { lock.lock(); defer { lock.unlock() }; return _finalizes }
    var finalizeModels: [String] { lock.lock(); defer { lock.unlock() }; return _finalizeModels }
    var notes: [(provider: AskProvider, requested: String, answered: String)] { lock.lock(); defer { lock.unlock() }; return _notes }
    var streams: [(model: String, provider: AskProvider, key: String)] { lock.lock(); defer { lock.unlock() }; return _streams }
    var routingJSONs: [String] { lock.lock(); defer { lock.unlock() }; return _routing }
    var historyJSONs: [String] { lock.lock(); defer { lock.unlock() }; return _history }

    func prepare(query: String, historyJSON: String, routingJSON: String) async -> PrepareResult {
        lock.lock(); _routing.append(routingJSON); _history.append(historyJSON); lock.unlock()
        if prepareDelay > 0 { try? await Task.sleep(nanoseconds: prepareDelay) }
        lock.lock(); defer { lock.unlock() }
        if !prepareIds.isEmpty { return .ok(prepareId: prepareIds.removeFirst(), prompt: "PROMPT") }
        return prepareResult
    }

    func finalize(prepareId: String, text: String, model: String, inputTokens: Int64, outputTokens: Int64) async -> [CitationCard]? {
        lock.lock(); _finalizes.append(prepareId); _finalizeModels.append(model); lock.unlock()
        return finalizeResult
    }

    func noteAnswer(provider: AskProvider, requested: String, answered: String) {
        lock.lock(); _notes.append((provider, requested, answered)); lock.unlock()
    }

    func discard(prepareId: String) {
        lock.lock(); _discards.append(prepareId); lock.unlock()
    }

    func resolve(refs: [CitationRef]) async -> [CitationCard] { [] }

    func stream(prompt: String, model: String, provider: AskProvider, key: String) -> AsyncStream<InferenceEvent> {
        lock.lock(); _streams.append((model, provider, key)); lock.unlock()
        let events = events, hold = holdOpen
        return AsyncStream { c in
            for e in events { c.yield(e) }
            if !hold { c.finish() }
        }
    }
}

@MainActor
final class AskModelTests: XCTestCase {
    private var suite = ""
    private var defaults: UserDefaults!
    private let p = PhoneRoutingPrefs.prefix

    override func setUp() {
        suite = "AskModelTests-\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() { defaults.removePersistentDomain(forName: suite) }

    private func prefs() -> PhoneRoutingPrefs { PhoneRoutingPrefs(defaults: defaults) }
    private func set(_ field: String, _ value: String) { defaults.set(value, forKey: p + field) }
    /// Core's current default for a provider (the built-in table in tests).
    private func coreDefault(_ provider: String) -> String { HostedModelDefaults.resolve(provider: provider, stored: nil) }

    private func terminal(_ outcome: InferenceEvent.TerminalOutcome = .completed, text: String) -> InferenceEvent {
        .terminal(runId: "r", outcome: outcome, atUnixMs: 0, finalText: text, usage: .init(inputTokens: 10, outputTokens: 5))
    }

    private func model(_ backend: FakeAskBackend, keys: [AskProvider: String] = [.anthropic: "sk-a"]) -> AskModel {
        AskModel(backend: backend, prefs: prefs(), keys: { keys[$0] })
    }

    /// Lets the model's task run to its end (or to where it waits on the held-open stream).
    private func settle(_ m: AskModel, until done: () -> Bool) async {
        for _ in 0..<200 where !done() { try? await Task.sleep(nanoseconds: 5_000_000) }
    }

    // MARK: route

    func test_route_prefers_synced_provider_with_key() {
        set("routing.preferredProvider", "openai")
        let r = AskModel.route(prefs: prefs(), keys: { [.anthropic: "a", .openai: "o"][$0] })
        XCTAssertEqual(r, .ready(provider: .openai, model: coreDefault("openai"), key: "o"))
    }

    func test_route_falls_back_in_order_when_preferred_has_no_key() {
        set("routing.preferredProvider", "openai")
        XCTAssertEqual(AskModel.route(prefs: prefs(), keys: { [.google: "g", .openrouter: "r"][$0] }),
                       .ready(provider: .google, model: coreDefault("google"), key: "g"))
        // "ollama" is not a hosted provider: same fallback order.
        set("routing.preferredProvider", "ollama")
        XCTAssertEqual(AskModel.route(prefs: prefs(), keys: { [.anthropic: "a", .google: "g"][$0] }),
                       .ready(provider: .anthropic, model: coreDefault("anthropic"), key: "a"))
    }

    func test_route_local_only_wins() {
        set("routing.localOnlyMode", "true")
        XCTAssertEqual(AskModel.route(prefs: prefs(), keys: { _ in "k" }), .localOnly)
    }

    func test_route_no_key_is_noHostedKey() {
        XCTAssertEqual(AskModel.route(prefs: prefs(), keys: { _ in nil }), .noHostedKey)
        // OpenRouter has no Mac default model: a key without a synced model is no route.
        XCTAssertEqual(AskModel.route(prefs: prefs(), keys: { [.openrouter: "r"][$0] }), .noHostedKey)
    }

    func test_model_falls_back_to_cores_defaults() {
        let keys: [AskProvider: String] = [.anthropic: "a", .openai: "o", .google: "g"]
        for preferred in ["anthropic", "openai", "google"] {
            set("routing.preferredProvider", preferred)
            guard case .ready(_, let m, _) = AskModel.route(prefs: prefs(), keys: { keys[$0] }) else { return XCTFail(preferred) }
            XCTAssertEqual(m, coreDefault(preferred))
            XCTAssertFalse(m.isEmpty)
        }
        // An earlier default synced from a computer not yet updated counts as never chosen.
        set("routing.anthropicDefaultModel", "claude-haiku-4-5")
        set("routing.preferredProvider", "anthropic")
        guard case .ready(_, let old, _) = AskModel.route(prefs: prefs(), keys: { keys[$0] }) else { return XCTFail() }
        XCTAssertEqual(old, coreDefault("anthropic"))
        set("routing.anthropicDefaultModel", "claude-opus-x")
        set("routing.preferredProvider", "anthropic")
        guard case .ready(_, let m, _) = AskModel.route(prefs: prefs(), keys: { keys[$0] }) else { return XCTFail() }
        XCTAssertEqual(m, "claude-opus-x")
    }

    // MARK: engine

    func test_stream_then_finalize_attaches_citations() async {
        let backend = FakeAskBackend()
        backend.events = [.textDelta(runId: "r", sequence: 1, text: "Hel"), terminal(text: "Hello [1]")]
        let card = CitationCard(kind: "capture", id: 7, title: "t", subtitle: "s", tsUnixMs: nil, meetingId: nil, deviceId: nil, found: true)
        backend.finalizeResult = [card]
        let m = model(backend)
        m.send("what?")
        XCTAssertEqual(m.turns.count, 1)
        XCTAssertEqual(m.turns[0].state, .streaming)
        await settle(m) { m.turns.first?.state != .streaming }
        XCTAssertEqual(m.turns[0].state, .done)
        XCTAssertEqual(m.turns[0].answer, "Hello [1]")
        XCTAssertEqual(m.turns[0].citations, [card])
        XCTAssertEqual(backend.finalizes, ["p1"])
        XCTAssertEqual(backend.discards, [])
        XCTAssertEqual(backend.streams.first?.model, coreDefault("anthropic"))
        XCTAssertEqual(backend.streams.first?.key, "sk-a")
    }

    func test_routing_json_and_history_shape() async throws {
        set("routing.userDailyCapCents", "50")
        set("summary.customPromptInstructions", "Be brief")
        let backend = FakeAskBackend()
        backend.events = [terminal(text: "A1")]
        let m = model(backend)
        m.send("Q1")
        await settle(m) { m.turns.first?.state == .done }
        m.send("Q2")
        await settle(m) { m.turns.count == 2 && m.turns[1].state == .done }

        let routing = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(backend.routingJSONs[0].utf8)) as? [String: Any])
        XCTAssertEqual(routing["anthropic_key"] as? String, "sk-a")
        XCTAssertEqual(routing["preferred_provider"] as? String, "anthropic")
        XCTAssertEqual(routing["preferred_model"] as? String, coreDefault("anthropic"))
        XCTAssertEqual(routing["sensitive"] as? Bool, false)
        XCTAssertEqual(routing["user_daily_cap_cents"] as? Int, 50)
        XCTAssertNil(routing["global_daily_cap_cents"])
        XCTAssertEqual(routing["custom_instructions"] as? String, "Be brief")
        XCTAssertEqual(routing["use_local_model"] as? Bool, false)

        XCTAssertEqual(backend.historyJSONs[0], "[]")
        let history = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(backend.historyJSONs[1].utf8)) as? [[String: String]])
        XCTAssertEqual(history, [["role": "User", "text": "Q1"], ["role": "Assistant", "text": "A1"]])
    }

    func test_stop_discards_exactly_once_and_marks_stopped() async {
        let backend = FakeAskBackend()
        backend.events = [.textDelta(runId: "r", sequence: 1, text: "par")]
        backend.holdOpen = true
        let m = model(backend)
        m.send("q")
        await settle(m) { m.turns.first?.answer == "par" }
        m.stop()
        m.stop()
        await settle(m) { !backend.discards.isEmpty }
        XCTAssertEqual(m.turns[0].state, .stopped)
        XCTAssertEqual(backend.discards, ["p1"])
        XCTAssertEqual(backend.finalizes, [])
    }

    func test_drop_before_any_text_is_failed() async {
        let backend = FakeAskBackend()
        backend.events = [terminal(.failed(classification: "x", message: "boom"), text: "")]
        let m = model(backend)
        m.send("q")
        await settle(m) { m.turns.first?.state != .streaming }
        XCTAssertEqual(m.turns[0].state, .failed)
        XCTAssertEqual(backend.discards, ["p1"])
        XCTAssertEqual(backend.finalizes, [])
    }

    func test_drop_after_partial_answer_is_stopped() async {
        for outcome in [InferenceEvent.TerminalOutcome.failed(classification: "net", message: "lost"), .cancelled] {
            let backend = FakeAskBackend()
            backend.events = [.textDelta(runId: "r", sequence: 1, text: "par"), terminal(outcome, text: "")]
            let m = model(backend)
            m.send("q")
            await settle(m) { m.turns.first?.state != .streaming }
            XCTAssertEqual(m.turns[0].state, .stopped)
            XCTAssertEqual(m.turns[0].answer, "par")
            XCTAssertEqual(backend.discards, ["p1"])
            XCTAssertEqual(backend.finalizes, [])
        }
    }

    func test_stopped_run_cleanup_never_discards_next_turns_prepare() async {
        let backend = FakeAskBackend()
        backend.prepareIds = ["p1", "p2"]
        backend.events = [.textDelta(runId: "r", sequence: 1, text: "a")]
        backend.holdOpen = true
        let m = model(backend)
        m.send("q1")
        await settle(m) { m.turns.first?.answer == "a" }
        m.stop()
        m.send("q2")
        await settle(m) { backend.streams.count == 2 }
        try? await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(backend.discards, ["p1"])
        m.stop()
        await settle(m) { backend.discards.count == 2 }
        XCTAssertEqual(backend.discards, ["p1", "p2"])
    }

    func test_spend_cap_shows_state_and_never_streams() async {
        let backend = FakeAskBackend()
        backend.prepareResult = .spendCap
        let m = model(backend)
        m.send("q")
        await settle(m) { m.turns.first?.state != .streaming }
        XCTAssertEqual(m.turns[0].state, .spendCap)
        XCTAssertTrue(backend.streams.isEmpty)
        XCTAssertTrue(backend.discards.isEmpty)
    }

    func test_model_line_reads_model_dot_your_key() {
        let backend = FakeAskBackend()
        backend.holdOpen = true
        let m = model(backend)
        m.send("q")
        XCTAssertEqual(m.turns[0].modelLine, "\(coreDefault("anthropic")) · your key")
    }

    /// The "streaming" state names the model that answered (the provider's default when
    /// the requested one doesn't exist there): the line says it, usage is logged under it,
    /// and core is told about the substitution.
    func test_answering_model_from_the_streaming_state() async {
        set("routing.anthropicDefaultModel", "claude-opus-x")
        let backend = FakeAskBackend()
        backend.events = [
            .state(runId: "r", state: .streaming, atUnixMs: 0, provider: "anthropic", model: "claude-sonnet-y", attempt: 1),
            .textDelta(runId: "r", sequence: 1, text: "Hi"), terminal(text: "Hi"),
        ]
        let m = model(backend)
        m.send("q")
        await settle(m) { m.turns.first?.state != .streaming }
        XCTAssertEqual(m.turns[0].state, .done)
        XCTAssertEqual(m.turns[0].modelLine, "claude-sonnet-y · your key")
        XCTAssertEqual(backend.finalizeModels, ["claude-sonnet-y"])
        XCTAssertEqual(backend.notes.map(\.requested), ["claude-opus-x"])
        XCTAssertEqual(backend.notes.map(\.answered), ["claude-sonnet-y"])
    }

    func test_send_without_a_route_adds_no_turn() {
        let m = model(FakeAskBackend(), keys: [:])
        m.send("q")
        XCTAssertTrue(m.turns.isEmpty)
    }

    func test_stop_during_prepare_discards_once_and_stays_stopped() async {
        let backend = FakeAskBackend()
        backend.prepareDelay = 50_000_000
        let m = model(backend)
        m.send("q")
        await settle(m) { backend.routingJSONs.count == 1 }
        m.stop()
        await settle(m) { !backend.discards.isEmpty }
        try? await Task.sleep(nanoseconds: 100_000_000)
        XCTAssertEqual(m.turns[0].state, .stopped)
        XCTAssertEqual(backend.discards, ["p1"])
        XCTAssertEqual(backend.finalizes, [])
        XCTAssertTrue(backend.streams.isEmpty)
    }

    func test_stop_during_prepare_then_spend_cap_stays_stopped() async {
        let backend = FakeAskBackend()
        backend.prepareDelay = 50_000_000
        backend.prepareResult = .spendCap
        let m = model(backend)
        m.send("q")
        await settle(m) { backend.routingJSONs.count == 1 }
        m.stop()
        try? await Task.sleep(nanoseconds: 150_000_000)
        XCTAssertEqual(m.turns[0].state, .stopped)
        XCTAssertTrue(backend.discards.isEmpty)
    }

    func test_stream_ending_without_terminal_event_discards_and_fails() async {
        let backend = FakeAskBackend()
        backend.events = [.textDelta(runId: "r", sequence: 1, text: "par")]
        let m = model(backend)
        m.send("q")
        await settle(m) { m.turns.first?.state != .streaming }
        XCTAssertEqual(m.turns[0].state, .failed)
        XCTAssertEqual(backend.discards, ["p1"])
        XCTAssertEqual(backend.finalizes, [])
    }

    func test_stop_with_nothing_streaming_is_safe() {
        let m = model(FakeAskBackend())
        m.stop()
        XCTAssertTrue(m.turns.isEmpty)
    }
}

/// The calendar a phone's Ask carries: the meetings its computers synced, today and tomorrow.
final class PhoneAskCalendarTests: XCTestCase {
    private var utc: Calendar { var c = Calendar(identifier: .gregorian); c.timeZone = TimeZone(identifier: "UTC")!; return c }
    /// 2026-11-29 15:00 UTC.
    private let now = Date(timeIntervalSince1970: 1_795_964_400)

    private func ms(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }
    private func event(_ id: String, _ title: String, hoursFromNow: Double, rowId: Int64? = nil) -> PhoneCalendarEvent {
        PhoneCalendarEvent(externalId: id, source: "google_calendar", title: title, startUnixMs: ms(now.addingTimeInterval(hoursFromNow * 3600)), attendees: ["Ann Lee"], rowId: rowId)
    }

    func test_the_window_is_today_and_tomorrow_in_local_time() {
        let w = PhoneAskCalendar.window(now: now, calendar: utc)
        XCTAssertEqual(w.from, ms(utc.startOfDay(for: now)))
        XCTAssertEqual(w.until - w.from, 2 * 86_400_000)
    }

    func test_events_are_listed_with_a_default_length_and_marked_meetings_only() throws {
        let object = PhoneAskCalendar.object(events: [event("a", "Standup", hoursFromNow: 18), event("far", "Next week", hoursFromNow: 24 * 6)], hasCalendarData: true, now: now, calendar: utc, connectHint: "Connect one.")
        XCTAssertEqual(object["connected"] as? Bool, true)
        XCTAssertEqual(object["meetings_only"] as? Bool, true)
        XCTAssertEqual(object["connect_hint"] as? String, "Connect one.")
        let events = try XCTUnwrap(object["events"] as? [[String: Any]])
        XCTAssertEqual(events.map { $0["title"] as? String }, ["Standup"])
        XCTAssertEqual(events[0]["source"] as? String, "google_calendar")
        XCTAssertEqual(events[0]["attendees"] as? [String], ["Ann Lee"])
        XCTAssertEqual((events[0]["end_unix_ms"] as? Int64 ?? 0) - (events[0]["start_unix_ms"] as? Int64 ?? 0), 30 * 60_000)
    }

    func test_same_title_on_consecutive_days_is_listed_twice_and_no_data_means_not_connected() throws {
        let first = event("a", "Standup", hoursFromNow: 1, rowId: 1), second = event("b", "Standup", hoursFromNow: 18, rowId: 2)
        let both = PhoneAskCalendar.object(events: [first, second], hasCalendarData: true, now: now, calendar: utc, connectHint: "x")
        XCTAssertEqual((both["events"] as? [[String: Any]])?.map { $0["id"] as? String }, ["a", "b"])
        let none = PhoneAskCalendar.object(events: [], hasCalendarData: false, now: now, calendar: utc, connectHint: "x")
        XCTAssertEqual(none["connected"] as? Bool, false)
        // A connected computer with nothing on tomorrow is connected, with nothing on it.
        XCTAssertEqual(PhoneAskCalendar.object(events: [], hasCalendarData: true, now: now, calendar: utc, connectHint: "x")["connected"] as? Bool, true)
    }

    func test_the_calendar_is_read_from_the_replica_and_any_event_counts_as_data() throws {
        let store = FakeStore()
        let empty = PhoneAskCalendar.object(store: store, now: now, calendar: utc)
        XCTAssertEqual(empty["connected"] as? Bool, false)
        // Only an old event: nothing today or tomorrow, but a computer has synced a calendar.
        store.events = [event("old", "Last month", hoursFromNow: -24 * 30)]
        let quiet = PhoneAskCalendar.object(store: store, now: now, calendar: utc)
        XCTAssertEqual(quiet["connected"] as? Bool, true)
        XCTAssertEqual((quiet["events"] as? [[String: Any]])?.count, 0)
    }

    func test_the_calendar_joins_the_routing_json_once() throws {
        let calendar: [String: Any] = ["connected": true]
        let routed = PhoneAskCalendar.routing(#"{"sensitive":false}"#, adding: calendar)
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(routed.utf8)) as? [String: Any])
        XCTAssertEqual(object["sensitive"] as? Bool, false)
        XCTAssertEqual((object["calendar"] as? [String: Any])?["connected"] as? Bool, true)
        XCTAssertEqual(PhoneAskCalendar.routing(routed, adding: ["connected": false]), routed)
        XCTAssertEqual(PhoneAskCalendar.routing("not json", adding: calendar), "not json")
    }

    /// Through the real core: with no synced calendar the answer says none is connected; with meetings synced from a
    /// Google and an Apple calendar, tomorrow's are listed at their local time and a later day's are not.
    func test_core_answers_a_schedule_question_from_the_phone_replica() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent("PhoneAskCalendarTests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = try XCTUnwrap(CoreMemoryStore(path: dir.appendingPathComponent("memory.sqlite")))
        let routing = #"{"sensitive":false,"preferred_provider":"anthropic","preferred_model":"m","anthropic_key":"sk-test","custom_instructions":"","use_local_model":false,"output_language":""}"#
        func prompt(_ question: String = "what meetings do I have tomorrow?") throws -> String {
            guard case .ok(let id, let prompt) = store.prepareAsk(query: question, historyJSON: "[]", routingJSON: routing) else {
                XCTFail("prepare failed"); return ""
            }
            store.discardAsk(prepareId: id)
            return prompt
        }
        let none = try prompt()
        XCTAssertTrue(none.contains("no calendar is connected"), none)
        XCTAssertTrue(none.contains("Whimbrel on your computer"), none)

        let cal = Calendar.current
        func day(_ n: Int, hour: Int) -> Int64 {
            let d = cal.date(byAdding: .day, value: n, to: cal.startOfDay(for: Date()))!
            return Int64(cal.date(bySettingHour: hour, minute: 0, second: 0, of: d)!.timeIntervalSince1970 * 1000)
        }
        let rows: [[String: Any]] = [
            ["device_id": "mac", "source": "google_calendar", "external_id": "g1#1", "ts_unix_ms": day(1, hour: 9), "title": "Zebra planning sync", "actors": ["Ann Lee"]],
            ["device_id": "mac", "source": "apple_calendar", "external_id": "a1#1", "ts_unix_ms": day(1, hour: 14), "title": "Dentist", "actors": [String]()],
            ["device_id": "mac", "source": "google_calendar", "external_id": "g2#1", "ts_unix_ms": day(3, hour: 9), "title": "Later in the week", "actors": [String]()],
        ]
        let json = String(decoding: try JSONSerialization.data(withJSONObject: rows), as: UTF8.self)
        XCTAssertTrue(json.withCString { whimbrel_memory_upsert_calendar_event_items(store.handle, $0) })
        let listed = try prompt()
        XCTAssertTrue(listed.contains("YOUR CALENDAR") && listed.contains("Zebra planning sync") && listed.contains("Ann Lee") && listed.contains("Dentist"), listed)
        XCTAssertTrue(listed.contains("9:00 AM") && listed.contains("2:00 PM"), listed)
        XCTAssertFalse(listed.contains("Later in the week"), listed)
        // Only meetings are on a phone, so an empty stretch is never called free.
        XCTAssertTrue(try prompt("what meetings do I have today?").contains("No meetings on your calendar today."))
    }
}
