import XCTest
@testable import Whimbrel

@MainActor
final class TopicsModelTests: XCTestCase {
    private func sync(_ store: FakeStore?) -> SyncModel { SyncModel(store: store, credentials: FakeCredentials()) }

    /// As core's `whimbrel_topic_snapshot_json` writes it.
    private let fixture = #"""
    {"topic_key":"acme","name":"Acme renewal","kind":"customer","deleted":false,
     "lead":{"kind":"step","text":"Send the SOW","due_date":"2026-11-14"},
     "role":{"text":"Account lead","edited":true},
     "next_meeting":{"title":"Acme weekly","start_unix_ms":1763460000000,"attendees_by_org":[["acme.com",3],["partner.io",1]],"me":1},
     "you_owe":[
       {"text":"Send the SOW","source_kind":"meeting","source_title":"Acme kickoff","asked_at_unix_ms":1762000000000,"due_date":"2026-11-14","meeting":{"device_id":"mac-1","source_meeting_id":42}},
       {"text":"Share pricing","source_kind":"email","source_title":"Re: pricing","asked_at_unix_ms":null,"due_date":null,"meeting":null}
     ],
     "owed_to_you":[],"done":[],
     "recent":[{"kind":"email","title":"Re: pricing","sender":"Priya Nair","ts_unix_ms":1762100000000,"meeting":null}],
     "recent_total":1,"truncated":false,"built_at_unix_ms":1762200000000,"built_by":"MacBook"}
    """#

    func testDecodesSnapshotJSON() throws {
        let snap = try JSONDecoder().decode(PhoneTopicSnapshot.self, from: Data(fixture.utf8))
        XCTAssertEqual(snap.id, "acme")
        XCTAssertEqual(snap.name, "Acme renewal")
        XCTAssertEqual(snap.lead, .step(text: "Send the SOW", dueDate: "2026-11-14"))
        XCTAssertEqual(snap.youOwe.map(\.text), ["Send the SOW", "Share pricing"])
        XCTAssertEqual(snap.youOwe[0].meeting, PhoneMeetingRef(deviceId: "mac-1", sourceMeetingId: 42))
        XCTAssertNil(snap.youOwe[1].meeting)
        XCTAssertEqual(snap.recent.count, 1)
        XCTAssertEqual(snap.recent[0].kind, "email")
        XCTAssertEqual(snap.recent[0].sender, "Priya Nair")
        XCTAssertEqual(snap.nextMeeting?.attendeesByOrg, [.init(domain: "acme.com", count: 3), .init(domain: "partner.io", count: 1)])
        XCTAssertEqual(snap.nextMeeting.map(TopicText.attendees), "1 you · 3 acme.com · 1 partner.io")
        XCTAssertEqual(snap.role?.text, "Account lead")
        XCTAssertEqual(snap.builtBy, "MacBook")
        XCTAssertFalse(snap.truncated)

        let dated = try JSONDecoder().decode(PhoneTopicSnapshot.Lead.self, from: Data(#"{"kind":"date","label":"SOW due","date":"2026-11-14"}"#.utf8))
        XCTAssertEqual(dated, .date(label: "SOW due", date: "2026-11-14"))
    }

    /// Upcoming next meetings soonest first, then the rest by name. A next meeting that has
    /// already started counts as none, so Delta sorts by name after Beta, not first.
    func testSortsUpcomingMeetingsSoonestFirstThenByName() async {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let hourMs: Int64 = 3_600_000
        func meeting(_ offsetMs: Int64) -> PhoneTopicSnapshot.NextMeeting {
            .init(title: "Weekly", startUnixMs: nowMs + offsetMs, attendeesByOrg: [], me: 1)
        }
        let store = FakeStore()
        store.topics = [
            PhoneTopicSnapshot(topicKey: "d", name: "Delta", nextMeeting: meeting(-hourMs)),
            PhoneTopicSnapshot(topicKey: "b", name: "Beta"),
            PhoneTopicSnapshot(topicKey: "c", name: "Cobalt", nextMeeting: meeting(2 * hourMs)),
            PhoneTopicSnapshot(topicKey: "a", name: "Acme", nextMeeting: meeting(hourMs)),
        ]
        let model = TopicsModel()
        await model.reload(sync: sync(store))
        XCTAssertEqual(model.topics.map(\.id), ["a", "c", "b", "d"])
        XCTAssertTrue(model.loaded)
    }

    func testEmptyWhenNoSnapshots() async {
        let model = TopicsModel()
        await model.reload(sync: sync(FakeStore()))
        XCTAssertTrue(model.topics.isEmpty)
        XCTAssertTrue(model.loaded)

        let unopened = TopicsModel()
        await unopened.reload(sync: sync(nil))
        XCTAssertTrue(unopened.topics.isEmpty)
    }

    func testNotesSplitByTopicAndHideWithTheSwitch() async {
        func note(_ id: String, _ keys: [String]) -> PhoneNoteSummary {
            PhoneNoteSummary(id: id, title: "Made up", preview: "", editedMs: 1, conflictOf: nil, topicKeys: keys)
        }
        let store = FakeStore()
        store.topics = [PhoneTopicSnapshot(topicKey: "acme", name: "Acme")]
        store.noteList = [note("filed", ["acme"]), note("loose", [])]

        let off = TopicsModel()
        await off.reload(sync: sync(store))
        XCTAssertTrue(off.unfiled.isEmpty)
        let offPage = TopicPageModel(key: "acme")
        await offPage.reload(sync: sync(store))
        XCTAssertTrue(offPage.notes.isEmpty)

        store.notesOn = true
        let tab = TopicsModel()
        await tab.reload(sync: sync(store))
        XCTAssertEqual(tab.unfiled.map(\.id), ["loose"])
        let page = TopicPageModel(key: "acme")
        await page.reload(sync: sync(store))
        XCTAssertEqual(page.notes.map(\.id), ["filed"])
    }

    func testAnOpenNoteClosesWhenDeletedButNotOnAFailedRead() async {
        let store = FakeStore()
        store.notesOn = true
        store.noteReads["n"] = .note(PhoneNote(id: "n", body: "Made up", editedMs: 1, conflictOf: nil))
        let sync = sync(store)
        let model = NoteModel(id: "n")
        await model.reload(sync: sync)
        XCTAssertEqual(model.note?.body, "Made up")

        store.noteReads["n"] = .failed
        await model.reload(sync: sync)
        XCTAssertEqual(model.note?.body, "Made up")
        XCTAssertFalse(model.gone)

        store.noteReads["n"] = .missing
        await model.reload(sync: sync)
        XCTAssertNil(model.note)
        XCTAssertTrue(model.gone)
    }

    func testPageLoadsAndResolvesItsMeetings() async {
        let store = FakeStore()
        let ref = PhoneMeetingRef(deviceId: "mac-1", sourceMeetingId: 42)
        store.meetingIds[ref] = 7
        store.topics = [PhoneTopicSnapshot(topicKey: "acme", name: "Acme",
                                           youOwe: [.init(text: "Send the SOW", sourceKind: "meeting", meeting: ref)])]
        let model = TopicPageModel(key: "acme")
        await model.reload(sync: sync(store))
        XCTAssertEqual(model.snapshot?.name, "Acme")
        XCTAssertEqual(model.meetingIds, [ref: 7])
        XCTAssertTrue(model.loaded)
    }

    func testMissingTopicIsLoadedNotLoading() async {
        let missing = TopicPageModel(key: "gone")
        await missing.reload(sync: sync(FakeStore()))
        XCTAssertNil(missing.snapshot)
        XCTAssertTrue(missing.loaded, "an absent page shows the missing state")

        let unopened = TopicPageModel(key: "acme")
        await unopened.reload(sync: sync(nil))
        XCTAssertNil(unopened.snapshot)
        XCTAssertTrue(unopened.loaded, "no store open shows the missing state, not Loading forever")
    }

    func testChipsResolveRecentMeetingsThroughTheSyncMap() {
        let store = FakeStore()
        let ref = PhoneMeetingRef(deviceId: "mac-1", sourceMeetingId: 42)
        store.meetingIds[ref] = 7
        let topics = [
            PhoneTopicSnapshot(topicKey: "acme", name: "Acme", recent: [.init(kind: "meeting", title: "Kickoff", tsUnixMs: 1, meeting: ref)]),
            PhoneTopicSnapshot(topicKey: "beta", name: "Beta", recent: [
                .init(kind: "meeting", title: "Kickoff", tsUnixMs: 1, meeting: ref),
                .init(kind: "meeting", title: "Not here", tsUnixMs: 1, meeting: PhoneMeetingRef(deviceId: "mac-2", sourceMeetingId: 42)),
            ]),
        ]
        let chips = TopicsModel.chipsByMeeting(topics, in: store)
        XCTAssertEqual(chips, [7: PhoneTopicChip(key: "acme", name: "Acme")], "first topic wins; an unknown ref names nothing")

        let copy = PhoneMeeting(id: 9, deviceId: "phone", startUnixMs: 0, title: "Kickoff",
                                alsoRecorded: [PhoneMeetingCopy(id: 7, deviceId: "mac-1", title: "Kickoff")])
        XCTAssertEqual(TopicsModel.chip(for: copy, in: chips)?.key, "acme", "a grouped call matches through its copies")
        XCTAssertNil(TopicsModel.chip(for: PhoneMeeting(id: 3, deviceId: "mac-1", startUnixMs: 0, title: "Other"), in: chips))
    }

    // MARK: The Clients list (issue 1403). Made-up clients.

    /// As core's `whimbrel_client_threads_phone_json` writes it.
    private let threadsFixture = #"""
    {"rows":[
      {"topic_key":"acme co","name":"Acme Co","kind":"customer","status":"overdue","overdue":2,"due_date":null,"quiet_days":null,
       "quiet_here_only":false,"you_owe":3,"owed_to_you":1,"excluded":false,"next_meeting":{"title":"Acme weekly","start_unix_ms":1799935200000}},
      {"topic_key":"northside","name":"Northside Clinic","kind":"customer","status":"due_soon","overdue":0,"due_date":"2027-01-14","quiet_days":null,
       "quiet_here_only":false,"you_owe":1,"owed_to_you":0,"excluded":false,"next_meeting":null},
      {"topic_key":"birch","name":"Birch Legal","kind":"customer","status":"waiting","overdue":0,"due_date":null,"quiet_days":null,
       "quiet_here_only":false,"you_owe":0,"owed_to_you":2,"excluded":true,"next_meeting":null},
      {"topic_key":"offsite","name":"Offsite 2027","kind":"project","status":"on_track","overdue":0,"due_date":null,"quiet_days":null,
       "quiet_here_only":false,"you_owe":0,"owed_to_you":0,"excluded":false,"next_meeting":null},
      {"topic_key":"delta","name":"Delta Group","kind":null,"status":"quiet","overdue":0,"due_date":null,"quiet_days":14,
       "quiet_here_only":false,"you_owe":0,"owed_to_you":0,"excluded":false,"next_meeting":null},
      {"topic_key":"elm","name":"Elm Street","kind":null,"status":null,"overdue":0,"due_date":null,"quiet_days":null,
       "quiet_here_only":false,"you_owe":0,"owed_to_you":0,"excluded":false,"next_meeting":null}
    ]}
    """#

    private func threads() throws -> PhoneClientThreads {
        try JSONDecoder().decode(PhoneClientThreads.self, from: Data(threadsFixture.utf8))
    }

    private var english: Calendar {
        var calendar = Calendar(identifier: .gregorian)
        calendar.locale = Locale(identifier: "en_US")
        calendar.timeZone = TimeZone(identifier: "America/New_York")!
        return calendar
    }

    func testDecodesTheClientsListInTheCoresOrder() throws {
        let list = try threads()
        XCTAssertEqual(list.rows.map(\.topicKey), ["acme co", "northside", "birch", "offsite", "delta", "elm"])
        XCTAssertEqual(list.rows.map(\.status), [.overdue, .dueSoon, .waiting, .onTrack, .quiet, nil])
        XCTAssertEqual(list.rows[0].nextMeeting, .init(title: "Acme weekly", startUnixMs: 1_799_935_200_000))
        XCTAssertEqual(list.rows[0].youOwe, 3)
        XCTAssertEqual(list.rows[0].owedToYou, 1)
        XCTAssertEqual(list.rows[4].quietDays, 14)
    }

    func testAStatusThisBuildDoesNotKnowReadsAsNone() throws {
        let json = #"{"rows":[{"topic_key":"a","name":"Acme Co","status":"paused"}]}"#
        let list = try JSONDecoder().decode(PhoneClientThreads.self, from: Data(json.utf8))
        XCTAssertEqual(list.rows.map(\.name), ["Acme Co"])
        XCTAssertNil(list.rows[0].status)
        XCTAssertTrue(list.shown.isEmpty)
    }

    func testTheListShowsOnlyWhenSomeRowHasAStatus() throws {
        XCTAssertEqual(try threads().shown.count, 6)
        let none = PhoneClientThreads(rows: [PhoneClientThread(topicKey: "a", name: "Acme Co"), PhoneClientThread(topicKey: "b", name: "Birch Legal")])
        XCTAssertTrue(none.shown.isEmpty)
        XCTAssertTrue(PhoneClientThreads(rows: []).shown.isEmpty)
    }

    func testStatusWords() throws {
        let rows = try threads().rows
        let words = rows.compactMap { row in row.status.map { ClientThreadText.status(row, status: $0, calendar: english) } }
        XCTAssertEqual(words, ["2 overdue", "Due Thu", "Waiting on them", "On track", "Quiet 14 days"])
        let here = PhoneClientThread(topicKey: "d", name: "Delta Group", status: .quiet, quietDays: 14, quietHereOnly: true)
        XCTAssertEqual(ClientThreadText.status(here, status: .quiet, calendar: english), "Quiet on your computer")
        let oneDay = PhoneClientThread(topicKey: "d", name: "Delta Group", status: .quiet, quietDays: 1)
        XCTAssertEqual(ClientThreadText.status(oneDay, status: .quiet, calendar: english), "Quiet 1 day")
        let undated = PhoneClientThread(topicKey: "n", name: "Northside Clinic", status: .dueSoon)
        XCTAssertEqual(ClientThreadText.status(undated, status: .dueSoon, calendar: english), "Due")
    }

    func testCountsEachWay() throws {
        let rows = try threads().rows
        XCTAssertEqual(ClientThreadText.counts(rows[0]), "You owe 3, Owed to you 1")
        XCTAssertEqual(ClientThreadText.counts(rows[2]), "You owe 0, Owed to you 2")
        // Both numbers show also when they are 0.
        XCTAssertEqual(ClientThreadText.counts(rows[3]), "You owe 0, Owed to you 0")
    }

    func testTheNextMeetingShowsItsTitle() throws {
        let next = try XCTUnwrap(try threads().rows[0].nextMeeting)
        XCTAssertEqual(ClientThreadText.next(next), "Next: Acme weekly")
    }

    func testARowIsSpokenAsOneSentence() throws {
        let rows = try threads().rows
        let when: (Int64) -> String = { _ in "Tue, Jan 12, 10:00" }
        XCTAssertEqual(ClientThreadText.spoken(rows[0], calendar: english, dayTime: when),
                       "Acme Co. 2 overdue. You owe 3, owed to you 1. Next meeting Tue, Jan 12, 10:00.")
        XCTAssertEqual(ClientThreadText.spoken(rows[1], calendar: english, dayTime: when), "Northside Clinic. Due Thu. You owe 1, owed to you 0.")
        XCTAssertEqual(ClientThreadText.spoken(rows[3], calendar: english, dayTime: when), "Offsite 2027. On track. You owe 0, owed to you 0.")
        // No status: only the name.
        XCTAssertEqual(ClientThreadText.spoken(rows[5], calendar: english, dayTime: when), "Elm Street")
    }

    func testEveryStatusHasAShapeAndAColor() {
        let shapes = Set(PhoneClientThread.Status.allCases.map(ClientThreadText.symbol))
        XCTAssertEqual(shapes.count, PhoneClientThread.Status.allCases.count)
        XCTAssertEqual(PhoneClientThread.Status.allCases.map { ClientThreadText.color($0) }, [.danger, .warning, .waiting, .success, .textSecondary])
    }

    func testUnderHighContrastStatusIsTheTextColor() {
        XCTAssertEqual(PhoneClientThread.Status.allCases.map { ClientThreadText.color($0, plain: true) },
                       [.textPrimary, .textPrimary, .textPrimary, .textPrimary, .textSecondary])
    }

    func testTheHeadingFollowsTheChosenWord() {
        XCTAssertEqual(PhoneWorkWord(word: "", many: "").heading, "Clients and topics")
        XCTAssertEqual(PhoneWorkWord(word: "client", many: "").heading, "Clients and topics")
        XCTAssertEqual(PhoneWorkWord(word: "customer", many: "").heading, "Customers and topics")
        XCTAssertEqual(PhoneWorkWord(word: "project", many: "").heading, "Projects and topics")
        XCTAssertEqual(PhoneWorkWord(word: "engagement", many: "").heading, "Engagements and topics")
        XCTAssertEqual(PhoneWorkWord(word: "product", many: "").heading, "Products and topics")
        XCTAssertEqual(PhoneWorkWord(word: "matter", many: "").heading, "Matters and topics")
        XCTAssertEqual(PhoneWorkWord(word: "case", many: "").heading, "Cases and topics")
        XCTAssertEqual(PhoneWorkWord(word: "account", many: "").heading, "Accounts and topics")
        XCTAssertEqual(PhoneWorkWord(word: "custom", many: "Patients").heading, "Patients and topics")
        // A custom word with nothing typed, and a word a later build adds, read as the default.
        XCTAssertEqual(PhoneWorkWord(word: "custom", many: "").heading, "Clients and topics")
        XCTAssertEqual(PhoneWorkWord(word: "portfolio", many: "").heading, "Clients and topics")
    }

    func testTheTabListsClientsOnceARowHasAStatus() async throws {
        let store = FakeStore()
        store.topics = [PhoneTopicSnapshot(topicKey: "acme co", name: "Acme Co")]
        let model = TopicsModel(defaults: UserDefaults(suiteName: "TopicsModelTests.\(UUID().uuidString)")!)

        // No summaries yet: the tab is the list it was.
        store.threads = PhoneClientThreads(rows: [PhoneClientThread(topicKey: "acme co", name: "Acme Co")])
        await model.reload(sync: sync(store))
        XCTAssertTrue(model.clients.isEmpty)
        XCTAssertEqual(model.topics.map(\.name), ["Acme Co"])

        store.threads = try threads()
        await model.reload(sync: sync(store))
        XCTAssertEqual(model.clients.map(\.name), ["Acme Co", "Northside Clinic", "Birch Legal", "Offsite 2027", "Delta Group", "Elm Street"])
        XCTAssertEqual(model.heading, "Clients and topics")
        // Acme Co is a client row, so nothing is left for "Older".
        XCTAssertTrue(model.older.isEmpty)

        // Topics the client rows leave out follow under "Older", in the tab's own order.
        let soon = PhoneTopicSnapshot.NextMeeting(title: "Weekly", startUnixMs: Int64(Date().timeIntervalSince1970 * 1000) + 3_600_000, attendeesByOrg: [], me: 1)
        store.topics = [
            PhoneTopicSnapshot(topicKey: "zinc", name: "Zinc Works"),
            PhoneTopicSnapshot(topicKey: "acme co", name: "Acme Co"),
            PhoneTopicSnapshot(topicKey: "harbor", name: "Harbor Fund"),
            PhoneTopicSnapshot(topicKey: "pine", name: "Pine Labs", nextMeeting: soon),
        ]
        await model.reload(sync: sync(store))
        XCTAssertEqual(model.older.map(\.name), ["Pine Labs", "Harbor Fund", "Zinc Works"])

        // A read that fails falls back to the list it was.
        store.threads = nil
        await model.reload(sync: sync(store))
        XCTAssertTrue(model.clients.isEmpty)
        XCTAssertTrue(model.older.isEmpty)
        XCTAssertEqual(model.topics.count, 4)
    }
}
