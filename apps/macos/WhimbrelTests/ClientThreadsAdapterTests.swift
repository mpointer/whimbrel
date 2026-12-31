import WhimbrelUI
import XCTest
@testable import Whimbrel

/// The Clients tab of Home (issue 1403), on the made-up rows only.
final class ClientThreadsAdapterTests: XCTestCase {
    private var calendar: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "America/New_York")!
        c.locale = Locale(identifier: "en_US")
        return c
    }

    private func read() throws -> ClientThreadsSource.Read {
        let threads = try XCTUnwrap(ClientThreadsSource.decode(MadeUpClientThreads.json))
        return ClientThreadsSource.Read(threads: threads, now: ClientThreadsSource.madeUpNow(calendar: calendar))
    }

    private func model(pinned: Set<String> = []) throws -> WClientThreadsModel {
        ClientThreadsAdapter.model(read: try read(), failed: false, pinned: pinned, next: nil, calendar: calendar)
    }

    // MARK: What is read

    func testTheReadCoversSevenDaysEachSideOfToday() {
        let now = ClientThreadsSource.madeUpNow(calendar: calendar)
        let (start, end) = ClientThreadsSource.window(now: now, calendar: calendar)
        let startDay = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: Date(timeIntervalSince1970: Double(start) / 1000))
        XCTAssertEqual([startDay.year, startDay.month, startDay.day, startDay.hour, startDay.minute], [2027, 1, 6, 0, 0])
        let endDay = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: Date(timeIntervalSince1970: Double(end) / 1000))
        XCTAssertEqual([endDay.year, endDay.month, endDay.day, endDay.hour, endDay.minute], [2027, 1, 20, 23, 59])
    }

    func testOnlyMadeUpRowsUseTheMadeUpDay() {
        // Real rows are true for now, whatever the variable says when it is not "fixture".
        XCTAssertLessThan(abs(ClientThreadsSource.now(calendar: calendar, variable: "1").timeIntervalSinceNow), 5)
        XCTAssertLessThan(abs(ClientThreadsSource.now(calendar: calendar, variable: nil).timeIntervalSinceNow), 5)
    }

    func testDatesAreTheCoresOnAMacSetToAnotherCalendar() throws {
        for id in [Calendar.Identifier.buddhist, .japanese] {
            var other = Calendar(identifier: id)
            other.timeZone = calendar.timeZone
            let day = try XCTUnwrap(ClientThreadsAdapter.date("2027-01-20", calendar: other))
            XCTAssertEqual(day, ClientThreadsAdapter.date("2027-01-20", calendar: calendar))
            XCTAssertEqual(ClientThreadsAdapter.dayCode(day, calendar: other), "2027-01-20")
            XCTAssertEqual(ClientThreadsAdapter.dayOffset(day, now: ClientThreadsSource.madeUpNow(calendar: other), calendar: other), 7)
        }
    }

    // MARK: The JSON shape

    func testTheMadeUpRowsDecodeInThePlansShape() throws {
        let threads = try read().threads
        XCTAssertEqual(threads.namedTopics, 5)
        XCTAssertEqual(threads.rows.map(\.topic.key), ["acme", "northside", "birch", "offsite-2027", "delta"])
        let acme = threads.rows[0]
        XCTAssertEqual(acme.status, "overdue")
        XCTAssertEqual(acme.dueDate, "2027-01-15")
        XCTAssertEqual(acme.youOwe, 2)
        XCTAssertEqual(acme.owedToYou, 1)
        XCTAssertEqual(acme.toReview, 4)
        XCTAssertEqual(acme.nextMeeting?.eventId, "e1")
        XCTAssertEqual(acme.marks.first?.open, TopicOpenTarget(window: "meeting-detail", id: 12))
        XCTAssertTrue(threads.rows[2].excluded)
        XCTAssertEqual(threads.rows[4].quietDays, 14)
    }

    func testThePlansOwnExampleDecodes() {
        let json = #"""
        {"named_topics":5,"rows":[{"topic":{"topic_id":1,"key":"acme","name":"Acme Co"},"kind":"customer",
         "status":"overdue","overdue":1,"due_date":"2027-01-15","quiet_days":null,"quiet_here_only":false,
         "you_owe":2,"owed_to_you":1,"to_review":4,"excluded":false,
         "next_meeting":{"title":"Weekly call","start_unix_ms":1800000000000,"event_id":"e1"},
         "last_contact_unix_ms":1799900000000,"last_activity_unix_ms":1799900000000,
         "marks":[{"day":"2027-01-06","kind":"meeting","count":1,"at_unix_ms":1799300000000,"title":"Weekly call",
                   "open":{"window":"meeting-detail","id":12},"note_id":null,"tone":null}]}]}
        """#
        XCTAssertEqual(ClientThreadsSource.decode(json)?.rows.first?.marks.first?.title, "Weekly call")
        XCTAssertNil(ClientThreadsSource.decode("{}"))
    }

    // MARK: Rows

    func testRowsKeepTheCoresOrderAndStatus() throws {
        let m = try model()
        XCTAssertEqual(m.rows.map(\.name), ["Acme Co", "Northside Clinic", "Birch Legal", "Offsite 2027", "Delta Group"])
        XCTAssertEqual(m.rows.map(\.status), [.overdue, .dueSoon, .waiting, .onTrack, .quiet])
        XCTAssertEqual(m.load, .ready)
    }

    func testStatusWords() throws {
        let m = try model()
        XCTAssertEqual(m.rows.map(\.statusText), ["1 overdue", "Due Thu", "Waiting on them", "On track", "Quiet 14 days"])
    }

    func testAStatusThisBuildDoesNotKnowIsNeverRedOrAmber() {
        XCTAssertEqual(ClientThreadsAdapter.status("something_new"), .onTrack)
        XCTAssertNil(ClientThreadsAdapter.markKind("something_new"))
    }

    func testMarksSitOnTheirDayAndDueMarksCarryTheirTone() throws {
        let acme = try XCTUnwrap(try model().rows.first)
        XCTAssertEqual(acme.marks.map(\.dayOffset), [-7, -5, -2, -1, 0, 2])
        XCTAssertEqual(acme.marks.map(\.kind), [.meeting, .screenWork, .due, .screenWork, .nextMeeting, .due])
        XCTAssertEqual(acme.marks.map(\.tone), [nil, nil, .overdue, nil, nil, .dueSoon])
        XCTAssertEqual(acme.marks.map(\.count), [1, 1, 1, 2, 1, 1])
    }

    func testOnlyAMarkWithAPageOpens() throws {
        let acme = try XCTUnwrap(try model().rows.first)
        XCTAssertEqual(acme.marks.map(\.opens), [true, false, false, false, false, false])
        let threads = try read().threads
        XCTAssertEqual(ClientThreadsAdapter.openTarget(rowId: "acme", markId: acme.marks[0].id, in: threads), TopicOpenTarget(window: "meeting-detail", id: 12))
        XCTAssertNil(ClientThreadsAdapter.openTarget(rowId: "acme", markId: acme.marks[1].id, in: threads))
        XCTAssertNil(ClientThreadsAdapter.openTarget(rowId: "nobody", markId: acme.marks[0].id, in: threads))
    }

    func testSpokenRowsAndMarks() throws {
        let m = try model()
        XCTAssertTrue(m.rows[0].spoken.hasPrefix("Acme Co. 1 overdue. You owe 2, owed to you 1. Next meeting "))
        XCTAssertEqual(m.rows[3].spoken, "Offsite 2027. On track. You owe 0, owed to you 0.")
        XCTAssertEqual(m.rows[0].marks[0].spoken, "Meeting: Weekly call, Wed, Jan 6")
        XCTAssertEqual(m.rows[0].marks[3].spoken, "Screen work: 2, Tue, Jan 12")
        XCTAssertEqual(m.rows[0].marks[4].spoken, "Coming meeting: Weekly call, Today")
    }

    func testACustomerIsCalledAClientAndOtherKindsKeepTheirName() throws {
        XCTAssertEqual(try model().rows.map(\.kindLabel), ["Client", "Client", "Client", "Project", "Client"])
        XCTAssertNil(ClientThreadsAdapter.kindLabel(nil))
    }

    func testCountsBesideTheHeading() throws {
        let m = try model()
        XCTAssertEqual(m.heading, "Clients and topics")
        XCTAssertEqual(m.openCount, "5 open")
        XCTAssertEqual(m.overdueCount, "1 overdue")
        XCTAssertEqual(m.key.map(\.title), ["Meeting", "Screen work", "Email", "Note", "Coming meeting", "Due"])
    }

    // MARK: Pins, kept on this Mac

    func testAPinnedRowMovesToTheTopAndItsMenuSaysUnpin() throws {
        let m = try model(pinned: ["offsite-2027"])
        XCTAssertEqual(m.rows.map(\.id), ["offsite-2027", "acme", "northside", "birch", "delta"])
        XCTAssertEqual(m.rows[0].pinTitle, "Unpin")
        XCTAssertEqual(m.rows[1].pinTitle, "Pin to top")
    }

    func testPinsAndTheLastTabAreRemembered() throws {
        let suite = "ClientThreadsAdapterTests." + UUID().uuidString
        let defaults = try XCTUnwrap(UserDefaults(suiteName: suite))
        defer { defaults.removePersistentDomain(forName: suite) }
        XCTAssertEqual(ClientThreadsAdapter.lastTab(defaults), .clients)
        defaults.set(WHomeTab.today.rawValue, forKey: ClientThreadsAdapter.lastTabKey)
        XCTAssertEqual(ClientThreadsAdapter.lastTab(defaults), .today)
        XCTAssertEqual(ClientThreadsAdapter.togglePin("acme", defaults: defaults), ["acme"])
        XCTAssertEqual(ClientThreadsAdapter.pinned(defaults), ["acme"])
        XCTAssertEqual(ClientThreadsAdapter.togglePin("acme", defaults: defaults), [])
    }

    // MARK: Loading and failing

    func testBeforeTheFirstReadTheTabIsLoadingAndAFailedReadNamesWhatFailed() {
        let loading = ClientThreadsAdapter.model(read: nil, failed: false, pinned: [], next: nil, calendar: calendar)
        XCTAssertEqual(loading.load, .loading)
        XCTAssertTrue(loading.rows.isEmpty)
        let failed = ClientThreadsAdapter.model(read: nil, failed: true, pinned: [], next: nil, calendar: calendar)
        XCTAssertEqual(failed.load, .failed(title: "Clients could not be loaded.", help: ""))
    }

    // MARK: The next meeting

    func testTheNextMeetingNamesTwoPeopleAndACountAndItsClientsCounts() throws {
        let acme = try read().threads.rows[0]
        let next = ClientThreadsAdapter.next(
            id: "e:e1", title: "Acme Co weekly call", timeText: "2:00 PM", relative: "In 25m", attendees: ["Dana", "Lee", "Sam", "Ravi"],
            startTitle: "Start", briefTitle: "Open brief", eventRow: acme)
        XCTAssertEqual(next.title, "Next: Acme Co weekly call")
        XCTAssertEqual(next.when, "2:00 PM, In 25m")
        XCTAssertEqual(next.people, "with Dana, Lee +2")
        XCTAssertEqual(next.counts, "You owe 2, Owed to you 1")
        XCTAssertEqual(next.overdue, "1 overdue")
    }

    func testAMeetingOfNoClientHasNoCountsAndASmallOneNamesEveryone() {
        let next = ClientThreadsAdapter.next(
            id: "e:x", title: "Hiring sync", timeText: "4:00 PM", relative: nil, attendees: ["Dana", "Lee"], startTitle: nil, briefTitle: nil, eventRow: nil)
        XCTAssertEqual(next.people, "with Dana, Lee")
        XCTAssertNil(next.counts)
        XCTAssertNil(next.overdue)
        XCTAssertEqual(next.when, "4:00 PM")
        XCTAssertNil(ClientThreadsAdapter.next(id: "e:y", title: "t", timeText: "", relative: nil, attendees: [], startTitle: nil, briefTitle: nil, eventRow: nil).people)
    }
    // MARK: One client, opened (task 10)

    private func opened() throws -> CoreClientThreadDetail {
        try XCTUnwrap(ClientThreadsSource.decodeDetail(MadeUpClientThreads.detailJson))
    }

    private func detail(read: CoreClientThreadDetail?, failed: Bool = false, actionFailed: Bool = false, followups: [ClientFollowup] = [], hasBrief: Bool = false) throws -> WThreadDetail {
        let rows = try self.read()
        return ClientThreadsAdapter.detail(
            key: "acme", row: rows.threads.rows[0], read: read, failed: failed, actionFailed: actionFailed, followups: followups,
            hasBrief: hasBrief, now: rows.now, calendar: calendar)
    }

    func testAnOpenedClientWritesEachItemsDateAndSource() throws {
        let d = try detail(read: try opened(), hasBrief: true)
        XCTAssertEqual(d.youOwe.map(\.text), ["Send the revised scope", "Answer the security questions"])
        XCTAssertEqual(d.youOwe[0].dateText, "Overdue, was due Mon, Jan 11")
        XCTAssertEqual(d.youOwe[0].tone, .overdue)
        XCTAssertTrue(d.youOwe[0].sourceOpens)
        XCTAssertEqual(d.youOwe[1].dateText, "Due Fri, Jan 15")
        XCTAssertEqual(d.youOwe[1].tone, .dueSoon)
        XCTAssertFalse(d.youOwe[1].sourceOpens)
        XCTAssertEqual(d.owedToYou.map(\.dateText), ["No date"])
        XCTAssertNil(d.owedToYou[0].tone)
        XCTAssertEqual(d.nextMeeting, "Next: Weekly call")
        XCTAssertNotNil(d.nextWhen)
        XCTAssertEqual(d.briefTitle, "Open brief")
        XCTAssertEqual(d.lastContact, "Last contact Tue, Jan 12")
        XCTAssertEqual(d.toReview, "4 more to review.")
        XCTAssertEqual(d.reasons.map(\.id), ["not_mine", "not_task"])
        XCTAssertNil(d.actionError)
        XCTAssertEqual(d.load, .ready)
    }

    func testADateFromTheScreenIsNeverOverdueAndAsksToBeChecked() {
        let now = ClientThreadsSource.madeUpNow(calendar: calendar)
        let check = CoreThreadItem(key: "k", text: "Send the deck", direction: "mine", dueDate: "2027-01-08", dueState: "check", sourceKind: "episode", sourceTitle: "Deck", open: nil, askedAtUnixMs: 0)
        let item = ClientThreadsAdapter.item(check, now: now, calendar: calendar)
        XCTAssertEqual(item.dateText, "Due Fri, Jan 8")
        XCTAssertEqual(item.checkDate, "Check date")
        XCTAssertNil(item.tone)
        let owed = CoreThreadItem(key: "k2", text: "Dana sends the order", direction: "owed", dueDate: "2027-01-15", dueState: "later", sourceKind: "meeting", sourceTitle: "Call", open: nil, askedAtUnixMs: 0)
        XCTAssertEqual(ClientThreadsAdapter.item(owed, now: now, calendar: calendar).dateText, "Expected Fri, Jan 15")
    }

    func testAnOpenedClientBeforeItsItemsLandAndWhenTheyFail() throws {
        let loading = try detail(read: nil)
        XCTAssertEqual(loading.load, .loading)
        // The row's own facts show at once.
        XCTAssertEqual(loading.toReview, "4 more to review.")
        XCTAssertNil(loading.briefTitle)
        XCTAssertEqual(try detail(read: nil, failed: true).load, .failed(title: "Clients could not be loaded.", help: ""))
        XCTAssertEqual(try detail(read: try opened(), actionFailed: true).actionError, "Could not update that step.")
    }

    func testAnExcludedClientSaysNotSentToHostedAI() throws {
        let json = MadeUpClientThreads.json.replacingOccurrences(of: #""to_review":4,"excluded":false"#, with: #""to_review":4,"excluded":true"#)
        let threads = try XCTUnwrap(ClientThreadsSource.decode(json))
        let m = ClientThreadsAdapter.model(read: .init(threads: threads, now: ClientThreadsSource.madeUpNow(calendar: calendar)), failed: false, pinned: [], next: nil, calendar: calendar)
        XCTAssertEqual(m.rows[0].badge, "Not sent to hosted AI")
        XCTAssertNil(m.rows[1].badge)
    }

    func testChangingADateSendsTheLocalDayAndNoDateSendsNone() throws {
        let read = try opened()
        let day = try XCTUnwrap(calendar.date(from: DateComponents(year: 2027, month: 1, day: 20, hour: 23)))
        XCTAssertEqual(ClientThreadsAdapter.dayCode(day, calendar: calendar), "2027-01-20")
        let change = try XCTUnwrap(ClientThreadsAdapter.changeDate(itemKey: "made-up-step-1", to: day, in: read, calendar: calendar))
        let sent = String(decoding: try JSONEncoder().encode(change), as: UTF8.self)
        XCTAssertTrue(sent.contains(#""due_date":"2027-01-20""#), sent)
        XCTAssertTrue(sent.contains("Send the revised scope"), sent)
        let none = try XCTUnwrap(ClientThreadsAdapter.changeDate(itemKey: "made-up-step-1", to: nil, in: read, calendar: calendar))
        XCTAssertTrue(String(decoding: try JSONEncoder().encode(none), as: UTF8.self).contains(#""due_date":null"#))
        XCTAssertNil(ClientThreadsAdapter.changeDate(itemKey: "nobody", to: day, in: read, calendar: calendar))
        XCTAssertEqual(ClientThreadsAdapter.itemOpenTarget(itemKey: "made-up-step-1", in: read), TopicOpenTarget(window: "meeting-detail", id: 12))
        XCTAssertNil(ClientThreadsAdapter.itemOpenTarget(itemKey: "made-up-step-2", in: read))
    }

    // MARK: Follow-ups (task 10)

    func testAFollowUpWithAClientLeavesTodayAndOneWithoutStays() throws {
        let rows = try read().threads.rows
        let followups = [
            ClientFollowup(id: 1, text: "Send the notes", topicKey: "acme"),
            ClientFollowup(id: 2, text: "Book a room", topicKey: nil),
            // Its meeting has a topic, but that topic is not in the list: it stays on Today too.
            ClientFollowup(id: 3, text: "Old thing", topicKey: "not-in-the-list"),
        ]
        XCTAssertEqual(ClientThreadsAdapter.followupsUnderClients(followups, rows: rows), [1])
        let d = try detail(read: try opened(), followups: followups)
        XCTAssertEqual(d.followups, [WThreadFollowup(id: "1", text: "Send the notes", doneName: "Done, Send the notes")])
    }

    // MARK: Show only this client (task 10)

    func testShowOnlyThisClientKeepsThatRowAndTheChipClearsIt() throws {
        let read = try read()
        let filtered = ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, only: "birch", calendar: calendar)
        XCTAssertEqual(filtered.rows.map(\.id), ["birch"])
        XCTAssertEqual(filtered.filterChip, "Only \(filtered.rows[0].name). Show everyone")
        // Cleared, or naming a client that is not in the list: everyone, and no chip.
        for only in [nil, "nobody"] as [String?] {
            let all = ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, only: only, calendar: calendar)
            XCTAssertEqual(all.rows.count, 5)
            XCTAssertNil(all.filterChip)
        }
        // An open row that the filter hides is not drawn.
        let open = try detail(read: try opened())
        XCTAssertNil(ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, only: "birch", detail: open, calendar: calendar).detail)
        XCTAssertEqual(ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, only: "acme", detail: open, calendar: calendar).detail?.id, "acme")
    }

    func testTodaysScreenWorkForOneClientIsTheBlocksItsMarksFallIn() throws {
        let now = ClientThreadsSource.madeUpNow(calendar: calendar)
        let noon = Int64(try XCTUnwrap(calendar.date(from: DateComponents(year: 2027, month: 1, day: 13, hour: 12))).timeIntervalSince1970 * 1000)
        let hour: Int64 = 3_600_000
        let json = MadeUpClientThreads.detailJson.replacingOccurrences(
            of: #"{"day":"2027-01-13","kind":"next_meeting""#,
            with: #"{"day":"2027-01-13","kind":"screen_work","count":1,"at_unix_ms":\#(noon),"title":"Scope","open":null,"note_id":null,"tone":null},{"day":"2027-01-13","kind":"next_meeting""#)
        let row = try XCTUnwrap(ClientThreadsSource.decodeDetail(json)).row
        func block(_ start: Int64) -> CoreDayBlock { CoreDayBlock(startUnixMs: start, endUnixMs: start + hour, apps: [], moreApps: 0) }
        let blocks = [block(noon - 3 * hour), block(noon - hour / 2), block(noon + 2 * hour)]
        XCTAssertEqual(ClientThreadsAdapter.blocks(blocks, row: row, now: now, calendar: calendar).map(\.startUnixMs), [noon - hour / 2])
        // A client with no screen work today keeps no block.
        XCTAssertTrue(ClientThreadsAdapter.blocks(blocks, row: try opened().row, now: now, calendar: calendar).isEmpty)
    }


    // MARK: Notes on Home (task 17)

    func testANoteMarkOpensItsNoteByItsId() throws {
        let read = try read()
        XCTAssertEqual(ClientThreadsAdapter.noteToOpen(rowId: "offsite-2027", markId: "2027-01-12:note", in: read.threads), "n1")
        XCTAssertEqual(ClientThreadsAdapter.noteToOpen(rowId: "offsite-2027", markId: "2027-01-13:note", in: read.threads), "n2")
        // A note mark has no window of its own, and a mark of another kind is not a note.
        XCTAssertNil(ClientThreadsAdapter.openTarget(rowId: "offsite-2027", markId: "2027-01-12:note", in: read.threads))
        XCTAssertNil(ClientThreadsAdapter.noteToOpen(rowId: "acme", markId: "2027-01-06:meeting", in: read.threads))
        let row = try XCTUnwrap(try model().rows.first { $0.id == "offsite-2027" })
        XCTAssertEqual(row.marks.filter { $0.kind == .note }.map(\.opens), [true, true])
    }

    func testWithNotesOffThereIsNoButtonNoListAndNoNoteMark() throws {
        let read = try read()
        let notes = [note("n1", "Venue ideas", edited: 5, topics: ["offsite-2027"])]
        let off = ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, notes: notes, notesOn: false, calendar: calendar)
        XCTAssertTrue(off.recentNotes.isEmpty)
        XCTAssertFalse(off.rows.contains { $0.marks.contains { $0.kind == .note } })
        XCTAssertFalse(off.key.contains { $0.kind == .note })
        XCTAssertNil(ClientThreadsAdapter.topBar(selection: .clients, notesOn: false).newNoteTitle)

        let on = ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, notes: notes, notesOn: true, calendar: calendar)
        XCTAssertEqual(on.recentNotesTitle, "Recent notes")
        XCTAssertEqual(on.recentNotes.map(\.id), ["n1"])
        XCTAssertTrue(on.rows.contains { $0.marks.contains { $0.kind == .note } })
        XCTAssertTrue(on.key.contains { $0.kind == .note })
        XCTAssertEqual(ClientThreadsAdapter.topBar(selection: .clients, notesOn: true).newNoteTitle, "New note")
    }

    func testRecentNotesAreTheNewestFiveAndFollowTheFilter() {
        let now = ClientThreadsSource.madeUpNow(calendar: calendar)
        let today = Int64(now.timeIntervalSince1970 * 1000)
        var notes: [StoredNoteSummary] = []
        for n in 1...7 {
            let title: String = n == 7 ? "" : "Note \(n)"
            let edited: Int64 = today - Int64(7 - n) * 86_400_000
            let topics: [String] = n == 3 ? ["acme"] : []
            notes.append(note("n\(n)", title, edited: edited, topics: topics))
        }
        let recent: [WRecentNote] = ClientThreadsAdapter.recentNotes(notes, now: now, calendar: calendar)
        XCTAssertEqual(recent.map(\.id), ["n7", "n6", "n5", "n4", "n3"])
        // A note with no title yet is called "Note", as on the Notes page. The newest was edited today.
        XCTAssertEqual(recent[0].title, "Note")
        XCTAssertEqual(recent[0].dayText, "Today")
        XCTAssertEqual(recent[1].title, "Note 6")
        // "Show only this client" keeps that client's notes alone.
        XCTAssertEqual(ClientThreadsAdapter.recentNotes(notes, only: "acme", now: now, calendar: calendar).map(\.id), ["n3"])
        XCTAssertTrue(ClientThreadsAdapter.recentNotes(notes, only: "birch", now: now, calendar: calendar).isEmpty)
    }

    private func note(_ id: String, _ title: String, edited: Int64, topics: [String]) -> StoredNoteSummary {
        StoredNoteSummary(id: id, title: title, preview: "", createdMs: edited, editedMs: edited, conflictOf: nil, topicKeys: topics)
    }

}

/// Made-up clients, matching the five rows of the mockup (docs/ui-redesign/mockups/client-threads/index.html), in the
/// shape the core returns. Not real data.
enum MadeUpClientThreads {
    static let json = #"""
    {"named_topics":5,"rows":[
     {"topic":{"topic_id":1,"key":"acme","name":"Acme Co"},"kind":"customer","status":"overdue","overdue":1,"due_date":"2027-01-15","quiet_days":null,"quiet_here_only":false,"you_owe":2,"owed_to_you":1,"to_review":4,"excluded":false,"next_meeting":{"title":"Weekly call","start_unix_ms":1799866800000,"event_id":"e1"},"last_contact_unix_ms":1799773200000,"last_activity_unix_ms":1799773200000,"marks":[
       {"day":"2027-01-06","kind":"meeting","count":1,"at_unix_ms":1799254800000,"title":"Weekly call","open":{"window":"meeting-detail","id":12},"note_id":null,"tone":null},
       {"day":"2027-01-08","kind":"screen_work","count":1,"at_unix_ms":1799427600000,"title":"Pricing sheet","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-11","kind":"due","count":1,"at_unix_ms":1799686800000,"title":"Send the revised scope","open":null,"note_id":null,"tone":"overdue"},
       {"day":"2027-01-12","kind":"screen_work","count":2,"at_unix_ms":1799773200000,"title":"Scope document","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-13","kind":"next_meeting","count":1,"at_unix_ms":1799866800000,"title":"Weekly call","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-15","kind":"due","count":1,"at_unix_ms":1800032400000,"title":"Answer the security questions","open":null,"note_id":null,"tone":"due_soon"}
     ]},
     {"topic":{"topic_id":2,"key":"northside","name":"Northside Clinic"},"kind":"customer","status":"due_soon","overdue":0,"due_date":"2027-01-14","quiet_days":null,"quiet_here_only":false,"you_owe":1,"owed_to_you":0,"to_review":2,"excluded":false,"next_meeting":{"title":"Planning call","start_unix_ms":1800284400000,"event_id":"e2"},"last_contact_unix_ms":1799686800000,"last_activity_unix_ms":1799686800000,"marks":[
       {"day":"2027-01-07","kind":"screen_work","count":1,"at_unix_ms":1799341200000,"title":"Intake form draft","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-11","kind":"meeting","count":1,"at_unix_ms":1799686800000,"title":"Kickoff","open":{"window":"meeting-detail","id":15},"note_id":null,"tone":null},
       {"day":"2027-01-14","kind":"due","count":1,"at_unix_ms":1799946000000,"title":"Send the rollout dates","open":null,"note_id":null,"tone":"due_soon"},
       {"day":"2027-01-18","kind":"next_meeting","count":1,"at_unix_ms":1800284400000,"title":"Planning call","open":null,"note_id":null,"tone":null}
     ]},
     {"topic":{"topic_id":3,"key":"birch","name":"Birch Legal"},"kind":"customer","status":"waiting","overdue":0,"due_date":null,"quiet_days":null,"quiet_here_only":false,"you_owe":0,"owed_to_you":1,"to_review":0,"excluded":true,"next_meeting":{"title":"Follow-up call","start_unix_ms":1800388800000,"event_id":"e3"},"last_contact_unix_ms":1799427600000,"last_activity_unix_ms":1799427600000,"marks":[
       {"day":"2027-01-06","kind":"meeting","count":1,"at_unix_ms":1799254800000,"title":"Contract review","open":{"window":"meeting-detail","id":9},"note_id":null,"tone":null},
       {"day":"2027-01-07","kind":"screen_work","count":1,"at_unix_ms":1799341200000,"title":"Contract notes","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-08","kind":"email","count":1,"at_unix_ms":1799427600000,"title":"Marked-up contract","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-19","kind":"next_meeting","count":1,"at_unix_ms":1800388800000,"title":"Follow-up call","open":null,"note_id":null,"tone":null}
     ]},
     {"topic":{"topic_id":4,"key":"offsite-2027","name":"Offsite 2027"},"kind":"project","status":"on_track","overdue":0,"due_date":null,"quiet_days":null,"quiet_here_only":false,"you_owe":0,"owed_to_you":0,"to_review":1,"excluded":false,"next_meeting":null,"last_contact_unix_ms":null,"last_activity_unix_ms":1799848800000,"marks":[
       {"day":"2027-01-08","kind":"screen_work","count":1,"at_unix_ms":1799427600000,"title":"Venue search","open":null,"note_id":null,"tone":null},
       {"day":"2027-01-12","kind":"note","count":1,"at_unix_ms":1799773200000,"title":"Venue ideas","open":null,"note_id":"n1","tone":null},
       {"day":"2027-01-13","kind":"note","count":1,"at_unix_ms":1799848800000,"title":"Planning the offsite","open":null,"note_id":"n2","tone":null}
     ]},
     {"topic":{"topic_id":5,"key":"delta","name":"Delta Group"},"kind":"customer","status":"quiet","overdue":0,"due_date":null,"quiet_days":14,"quiet_here_only":false,"you_owe":0,"owed_to_you":0,"to_review":0,"excluded":false,"next_meeting":null,"last_contact_unix_ms":1798650000000,"last_activity_unix_ms":1798650000000,"marks":[]}
    ]}
    """#

    /// One made-up client opened, as `core/memory/testdata/client_thread_detail.json` has it.
    static let detailJson = #"""
    {"row":{"topic":{"topic_id":1,"key":"acme","name":"Acme Co"},"kind":"customer","status":"overdue","overdue":1,"due_date":"2027-01-15","quiet_days":null,"quiet_here_only":false,"you_owe":2,"owed_to_you":1,"to_review":4,"excluded":false,"next_meeting":{"title":"Weekly call","start_unix_ms":1799866800000,"event_id":"made-up-event-1"},"last_contact_unix_ms":1799769600000,"last_activity_unix_ms":1799787600000,"marks":[
       {"day":"2027-01-06","kind":"meeting","count":1,"at_unix_ms":1799262000000,"title":"Weekly call","open":{"window":"meeting-detail","id":12},"note_id":null,"tone":null},
       {"day":"2027-01-13","kind":"next_meeting","count":1,"at_unix_ms":1799866800000,"title":"Weekly call","open":null,"note_id":null,"tone":null}]},
     "you_owe":[
       {"key":"made-up-step-1","text":"Send the revised scope","direction":"mine","due_date":"2027-01-11","due_state":"overdue","source_kind":"meeting","source_title":"Weekly call","open":{"window":"meeting-detail","id":12},"asked_at_unix_ms":1799262000000},
       {"key":"made-up-step-2","text":"Answer the security questions","direction":"mine","due_date":"2027-01-15","due_state":"due_soon","source_kind":"email","source_title":"Security questions","open":null,"asked_at_unix_ms":1799769600000}],
     "owed_to_you":[
       {"key":"made-up-step-3","text":"Dana sends the signed order","direction":"owed","due_date":null,"due_state":"none","source_kind":"meeting","source_title":"Weekly call","open":{"window":"meeting-detail","id":12},"asked_at_unix_ms":1799262000000}]}
    """#
}

/// The store the Clients tab reads, in memory, on the made-up clients. A step action that works turns Acme Co from
/// overdue to due soon, as the core would after its overdue item is checked off.
final class FakeClientThreadsBackend: ClientThreadsBackend {
    var threadsJson: String? = MadeUpClientThreads.json
    var detailJson: String? = MadeUpClientThreads.detailJson
    var failsActions = false
    var followups: [ClientFollowup] = []
    /// Nil: the notes cannot be read.
    var notes: [StoredNoteSummary]? = []
    private(set) var noteListCalls = 0
    private(set) var actions: [String] = []
    let now: Date

    init(now: Date) { self.now = now }

    func clientThreadsRead() -> ClientThreadsSource.Read? {
        threadsJson.flatMap(ClientThreadsSource.decode).map { ClientThreadsSource.Read(threads: $0, now: now) }
    }

    func clientThreadDetail(topicId: Int64) -> CoreClientThreadDetail?? {
        guard let detailJson else { return nil }
        guard topicId == 1 else { return .some(nil) }
        return .some(ClientThreadsSource.decodeDetail(detailJson))
    }

    func topicStepAction(key: String, action: TopicStepAction) -> Bool {
        guard !failsActions else { return false }
        actions.append(key)
        for (old, new) in [(#""status":"overdue","overdue":1"#, #""status":"due_soon","overdue":0"#), (#""you_owe":2"#, #""you_owe":1"#)] {
            threadsJson = threadsJson?.replacingOccurrences(of: old, with: new)
            detailJson = detailJson?.replacingOccurrences(of: old, with: new)
        }
        // The item that was checked off is gone from the open row.
        if let json = detailJson, let start = json.range(of: #"{"key":"made-up-step-1""#), let end = json.range(of: #"{"key":"made-up-step-2""#) {
            detailJson = json.replacingCharacters(in: start.lowerBound..<end.lowerBound, with: "")
        }
        return true
    }

    func clientFollowups() -> [ClientFollowup] { followups }

    func noteList(query: String?) -> [StoredNoteSummary]? {
        noteListCalls += 1
        return notes
    }

    /// Nil: the suggestions cannot be read.
    var suggested: [TopicSuggestion]? = []
    private(set) var named: [String] = []

    func topicSuggestions(limit: Int) -> [TopicSuggestion]? { suggested.map { Array($0.prefix(limit)) } }

    func topicSuggestionAccept(topicId: Int64, name: String) -> Bool {
        guard !failsActions else { return false }
        named.append(name)
        suggested?.removeAll { $0.topicId == topicId }
        // The person now has a named topic: the rows take the place of first use.
        threadsJson = MadeUpClientThreads.json
        return true
    }

    func topicSuggestionDismiss(topicId: Int64) -> Bool {
        guard !failsActions else { return false }
        suggested?.removeAll { $0.topicId == topicId }
        return true
    }

    func completeFollowup(id: Int64) -> Bool {
        guard !failsActions else { return false }
        followups.removeAll { $0.id == id }
        return true
    }
}

/// The Clients tab's state against a store in memory (task 10).
@MainActor
final class ClientThreadsControllerTests: XCTestCase {
    private let queue = DispatchQueue(label: "client-threads-tests")
    private var calendar: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "America/New_York")!
        c.locale = Locale(identifier: "en_US")
        return c
    }

    private func controller(_ backend: FakeClientThreadsBackend) -> ClientThreadsController {
        let c = ClientThreadsController()
        c.attach(backend, queue: queue)
        return c
    }

    private func backend() -> FakeClientThreadsBackend {
        FakeClientThreadsBackend(now: ClientThreadsSource.madeUpNow(calendar: calendar))
    }

    private func row(_ c: ClientThreadsController, _ key: String) throws -> WThreadRow {
        let m = ClientThreadsAdapter.model(read: c.threads, failed: c.failed, pinned: [], next: nil, calendar: calendar)
        return try XCTUnwrap(m.rows.first { $0.id == key })
    }

    func testCheckingAnItemOffUpdatesTheRowsCountsWordsAndColor() async throws {
        let store = backend()
        let clients = controller(store)
        await clients.reload()
        await clients.toggleOpen("acme")
        XCTAssertEqual(clients.detail?.youOwe.count, 2)
        XCTAssertEqual(try row(clients, "acme").status, .overdue)
        XCTAssertEqual(try row(clients, "acme").statusText, "1 overdue")

        await clients.act(itemKey: "made-up-step-1", .done)
        XCTAssertFalse(clients.actionFailed)
        XCTAssertEqual(clients.openKey, "acme")
        XCTAssertEqual(clients.detail?.youOwe.map(\.key), ["made-up-step-2"])
        let after = try row(clients, "acme")
        // The status decides the row's color: overdue is the danger color, due soon the warning color.
        XCTAssertEqual(after.status, .dueSoon)
        XCTAssertEqual(after.statusText, "Due Fri")
        XCTAssertTrue(after.spoken.contains("You owe 1, owed to you 1."))
    }

    func testAFailedActionSaysSoAndChangesNothing() async throws {
        let store = backend()
        let clients = controller(store)
        await clients.reload()
        await clients.toggleOpen("acme")
        let (rows, items) = (clients.threads, clients.detail)
        store.failsActions = true

        await clients.act(itemKey: "made-up-step-1", .dismiss(reason: "not_mine"))
        XCTAssertTrue(clients.actionFailed)
        XCTAssertEqual(clients.threads, rows)
        XCTAssertEqual(clients.detail, items)
        XCTAssertEqual(store.actions, [])
        XCTAssertEqual(try row(clients, "acme").status, .overdue)

        // The next action that works clears the message.
        store.failsActions = false
        await clients.act(itemKey: "made-up-step-1", .done)
        XCTAssertFalse(clients.actionFailed)
    }

    func testTheRowsStayOnScreenWhenALaterReadFails() async {
        let store = backend()
        let clients = controller(store)
        await clients.reload()
        let rows = clients.threads
        XCTAssertNotNil(rows)
        store.threadsJson = nil
        await clients.reload()
        XCTAssertTrue(clients.failed)
        XCTAssertEqual(clients.threads, rows)
        store.threadsJson = MadeUpClientThreads.json
        await clients.reload()
        XCTAssertFalse(clients.failed)
    }

    func testWithNoStoreTheReadFails() async {
        let clients = ClientThreadsController()
        clients.attach(nil, queue: queue)
        await clients.reload()
        XCTAssertTrue(clients.failed)
        XCTAssertNil(clients.threads)
    }

    func testARowOpensInPlaceAndClosesAgain() async {
        let clients = controller(backend())
        await clients.reload()
        await clients.toggleOpen("acme")
        XCTAssertEqual(clients.openKey, "acme")
        XCTAssertEqual(clients.detail?.row.topic.key, "acme")
        await clients.toggleOpen("acme")
        XCTAssertNil(clients.openKey)
        XCTAssertNil(clients.detail)
        // A topic that is no longer a named topic closes again.
        await clients.toggleOpen("birch")
        XCTAssertNil(clients.openKey)
    }

    func testAnOpenRowWhoseItemsCannotBeReadSaysSo() async {
        let store = backend()
        let clients = controller(store)
        await clients.reload()
        store.detailJson = nil
        await clients.toggleOpen("acme")
        XCTAssertEqual(clients.openKey, "acme")
        XCTAssertTrue(clients.detailFailed)
        XCTAssertNil(clients.detail)
    }

    func testTheFilterIsSetClearedAndLeavesWithItsClient() async {
        let store = backend()
        let clients = controller(store)
        await clients.reload()
        clients.showOnly("acme")
        XCTAssertEqual(clients.only, "acme")
        clients.clearFilter()
        XCTAssertNil(clients.only)
        clients.showOnly("nobody")
        XCTAssertNil(clients.only)

        // The client leaves the list: its filter and its open row go with it.
        clients.showOnly("acme")
        await clients.toggleOpen("acme")
        store.threadsJson = store.threadsJson?.replacingOccurrences(of: #""key":"acme""#, with: #""key":"renamed""#)
        await clients.reload()
        XCTAssertNil(clients.only)
        XCTAssertNil(clients.openKey)
    }

    func testFinishingAFollowUpTakesItOffTheClient() async {
        let store = backend()
        store.followups = [ClientFollowup(id: 7, text: "Send the notes", topicKey: "acme"), ClientFollowup(id: 8, text: "Book a room", topicKey: nil)]
        let clients = controller(store)
        await clients.reload()
        XCTAssertEqual(clients.followups.map(\.id), [7, 8])
        await clients.completeFollowup(7)
        XCTAssertEqual(clients.followups.map(\.id), [8])
        XCTAssertFalse(clients.actionFailed)
        store.failsActions = true
        await clients.completeFollowup(8)
        XCTAssertTrue(clients.actionFailed)
        XCTAssertEqual(clients.followups.map(\.id), [8])
    }

    // MARK: Notes on Home (task 17)

    func testRecentNotesAreReadOnlyWhileNotesAreOn() async {
        let store = backend()
        store.notes = [StoredNoteSummary(id: "n1", title: "Venue ideas", preview: "", createdMs: 1, editedMs: 2, conflictOf: nil, topicKeys: ["offsite-2027"])]
        let off = controller(store)
        await off.reload()
        XCTAssertTrue(off.notes.isEmpty)
        XCTAssertEqual(store.noteListCalls, 0)

        let on = ClientThreadsController()
        on.attach(store, queue: queue, notesOn: true)
        await on.reload()
        XCTAssertEqual(on.notes.map(\.id), ["n1"])
        // A note deleted since is gone after the next read.
        store.notes = []
        await on.reload()
        XCTAssertTrue(on.notes.isEmpty)
    }

    func testTheNotesReadLastStayWhenALaterReadFails() async {
        let store = backend()
        store.notes = [StoredNoteSummary(id: "n1", title: "Venue ideas", preview: "", createdMs: 1, editedMs: 2, conflictOf: nil, topicKeys: [])]
        let clients = ClientThreadsController()
        clients.attach(store, queue: queue, notesOn: true)
        await clients.reload()
        store.notes = nil
        await clients.reload()
        XCTAssertEqual(clients.notes.map(\.id), ["n1"])
    }

}

/// The Clients tab before there are named topics (task 12).
@MainActor
final class ClientThreadsFirstUseTests: XCTestCase {
    private let queue = DispatchQueue(label: "client-threads-first-use-tests")
    private static let noTopics = #"{"named_topics":0,"rows":[]}"#

    private func suggestion(_ id: Int64, _ name: String) -> TopicSuggestion {
        try! JSONDecoder().decode(TopicSuggestion.self, from: Data(#"{"topic_id":\#(id),"name":"\#(name)","item_count":3}"#.utf8))
    }

    private func read(_ json: String) throws -> ClientThreadsSource.Read {
        ClientThreadsSource.Read(threads: try XCTUnwrap(ClientThreadsSource.decode(json)), now: ClientThreadsSource.madeUpNow())
    }

    func testWithNoNamedTopicsTheTabShowsTodaysWorkAndUpToFiveSuggestions() throws {
        let suggestions = (1...7).map { suggestion(Int64($0), "Topic \($0)") }
        let first = try XCTUnwrap(ClientThreadsAdapter.firstUse(read: try read(Self.noTopics), suggestions: suggestions, todayWork: ["Weekly call", "Pricing sheet"]))
        XCTAssertEqual(first.intro, "Name what you work on and it shows here.")
        XCTAssertEqual(first.todayWork, ["Weekly call", "Pricing sheet"])
        XCTAssertEqual(first.suggestedTitle, "Suggested")
        XCTAssertEqual(first.suggestions.map(\.name), ["Topic 1", "Topic 2", "Topic 3", "Topic 4", "Topic 5"])
        XCTAssertEqual([first.nameItTitle, first.notThisTitle], ["Name it", "Not this"])
        XCTAssertNil(first.nothingSaved)
        XCTAssertNil(first.actionError)
    }

    func testWithNothingSavedItIsOneLineAndStartRecording() throws {
        let first = try XCTUnwrap(ClientThreadsAdapter.firstUse(read: try read(Self.noTopics), suggestions: [], todayWork: []))
        XCTAssertEqual(first.nothingSaved, "Nothing saved yet.")
        XCTAssertEqual(first.startRecordingTitle, "Start recording")
    }

    func testOnceATopicIsNamedOrBeforeTheFirstReadThereIsNoFirstUse() throws {
        XCTAssertNil(ClientThreadsAdapter.firstUse(read: try read(MadeUpClientThreads.json), suggestions: [suggestion(1, "Acme")], todayWork: ["Weekly call"]))
        XCTAssertNil(ClientThreadsAdapter.firstUse(read: nil, suggestions: [], todayWork: []))
    }

    func testTodaysWorkIsTheMeetingsThenTheScreenWorkEachOnce() throws {
        let blocks = try JSONDecoder().decode([CoreDayBlock].self, from: Data(#"""
        [{"start_unix_ms":1,"end_unix_ms":2,"more_apps":0,"apps":[
          {"app_bundle_id":"a","items":["Pricing sheet"," Weekly call "],"more_items":0},
          {"app_bundle_id":"b","items":["Scope document","","Intake form","Budget","Roadmap"],"more_items":0}]}]
        """#.utf8))
        XCTAssertEqual(
            ClientThreadsAdapter.todayWork(meetings: ["Weekly call"], blocks: blocks),
            ["Weekly call", "Pricing sheet", "Scope document", "Intake form", "Budget"])
    }

    func testNameItAndNotThisAnswerASuggestionAndAFailureSaysSo() async throws {
        let store = FakeClientThreadsBackend(now: ClientThreadsSource.madeUpNow())
        store.threadsJson = Self.noTopics
        store.suggested = [suggestion(1, "Acme Co"), suggestion(2, "Birch Legal")]
        let clients = ClientThreadsController()
        clients.attach(store, queue: queue)
        await clients.reload()
        XCTAssertEqual(clients.suggestions.map(\.name), ["Acme Co", "Birch Legal"])

        // A failed answer says so and changes nothing.
        store.failsActions = true
        await clients.dismissSuggestion(2)
        XCTAssertTrue(clients.suggestionFailed)
        XCTAssertEqual(clients.suggestions.count, 2)
        XCTAssertNotNil(ClientThreadsAdapter.firstUse(read: clients.threads, suggestions: clients.suggestions, todayWork: [], failed: clients.suggestionFailed)?.actionError)

        store.failsActions = false
        await clients.dismissSuggestion(2)
        XCTAssertFalse(clients.suggestionFailed)
        XCTAssertEqual(clients.suggestions.map(\.name), ["Acme Co"])

        // Naming one gives the person a named topic: the suggestions go and the rows show.
        await clients.nameSuggestion(1)
        XCTAssertEqual(store.named, ["Acme Co"])
        XCTAssertTrue(clients.suggestions.isEmpty)
        XCTAssertEqual(clients.threads?.threads.rows.count, 5)
    }
}

/// Sections that collapse and stay as the person left them (task 12).
final class HomeClosedSectionsTests: XCTestCase {
    private func defaults() -> UserDefaults {
        let name = "home-closed-tests-\(UUID().uuidString)"
        let d = UserDefaults(suiteName: name)!
        addTeardownBlock { d.removePersistentDomain(forName: name) }
        return d
    }

    func testAClosedSectionIsRememberedAndOpensAgain() {
        let d = defaults()
        XCTAssertTrue(ClientThreadsAdapter.closedSections(d).isEmpty)
        XCTAssertEqual(ClientThreadsAdapter.toggleSection("recent", defaults: d), ["recent"])
        XCTAssertEqual(ClientThreadsAdapter.toggleSection(WClientThreadsModel.threadsSection, defaults: d), ["recent", WClientThreadsModel.threadsSection])
        XCTAssertEqual(ClientThreadsAdapter.closedSections(d), ["recent", WClientThreadsModel.threadsSection])
        XCTAssertEqual(ClientThreadsAdapter.toggleSection("recent", defaults: d), [WClientThreadsModel.threadsSection])
    }

    func testEveryTodaySectionCollapsesAndAClosedOneShowsItsCount() {
        var model = WHomeModel()
        model.sections = [
            WHomeSection(kind: .week, title: "Coming up", rows: [WHomeRow(id: "a", title: "One"), WHomeRow(id: "b", title: "Two")]),
            WHomeSection(kind: .recent, title: "Recent", rows: [WHomeRow(id: "c", title: "Three")]),
        ]
        let shown = ClientThreadsAdapter.collapsing(model, closed: ["recent"])
        XCTAssertEqual(shown.sections.map(\.collapses), [true, true])
        XCTAssertEqual(shown.sections.map(\.isClosed), [false, true])
        XCTAssertEqual(shown.sections.map(\.closedCount), ["2", "1"])
        // Without it, sections are as before: a plain label, never closed.
        XCTAssertEqual(model.sections.map(\.collapses), [false, false])
    }

    func testAClosedClientsSectionKeepsItsCountAndWhatIsOverdue() throws {
        let json = try XCTUnwrap(ClientThreadsSource.decode(MadeUpClientThreads.json))
        let read = ClientThreadsSource.Read(threads: json, now: ClientThreadsSource.madeUpNow())
        let notes = [StoredNoteSummary(id: "n1", title: "Venue ideas", preview: "", createdMs: 1, editedMs: 2, conflictOf: nil, topicKeys: [])]
        let closed: Set<String> = [WClientThreadsModel.threadsSection, WClientThreadsModel.notesSection]
        let m = ClientThreadsAdapter.model(read: read, failed: false, pinned: [], next: nil, notes: notes, notesOn: true, closed: closed)
        XCTAssertEqual(m.closed, closed)
        XCTAssertEqual(m.openCount, "5 open")
        XCTAssertEqual(m.overdueCount, "1 overdue")
        XCTAssertEqual(m.recentNotesCount, "1")
    }
}

/// The word the person chose for the work they track (task 12).
@MainActor
final class WorkWordTests: XCTestCase {
    private func defaults() -> UserDefaults {
        let name = "work-word-tests-\(UUID().uuidString)"
        let d = UserDefaults(suiteName: name)!
        addTeardownBlock { d.removePersistentDomain(forName: name) }
        return d
    }

    /// A word stored on this Mac, as a sync from a computer with the switch on would leave it.
    private func stored(_ word: String, one: String = "", many: String = "") -> UserDefaults {
        let d = defaults()
        d.set(word, forKey: ProfileSettings.defaultsPrefix + WorkWord.wordField)
        d.set(one, forKey: ProfileSettings.defaultsPrefix + WorkWord.oneField)
        d.set(many, forKey: ProfileSettings.defaultsPrefix + WorkWord.manyField)
        return d
    }

    func testWithTheSwitchOffAStoredWordChangesNothing() {
        for d in [defaults(), stored("account"), stored("project"), stored(WorkWord.custom, one: "Patient", many: "Patients")] {
            let word = WorkWord(defaults: d, on: false)
            // The kind is "Customer" and the topic page heading is "Client", as before there was a word to choose.
            XCTAssertEqual(word.customerKindLabel, "Customer")
            XCTAssertEqual(word.oneTitle, "Client")
            XCTAssertEqual(word.tabTitle, "Clients")
            XCTAssertEqual(word.searchWords, [])
            XCTAssertEqual(SettingsSearch.results(for: "account", word: word).map(\.id), SettingsSearch.results(for: "account", word: WorkWord(on: false)).map(\.id))
        }
        XCTAssertFalse(SettingsSearch.results(for: "patients", word: WorkWord(defaults: stored(WorkWord.custom, one: "Patient", many: "Patients"), on: false)).contains { $0.id == "topics.list" })
    }

    func testWithTheSwitchOnTheStoredWordIsUsed() {
        XCTAssertEqual(WorkWord(defaults: defaults(), on: true).customerKindLabel, "Client")
        let account = WorkWord(defaults: stored("account"), on: true)
        XCTAssertEqual([account.customerKindLabel, account.oneTitle, account.tabTitle], ["Account", "Account", "Accounts"])
        XCTAssertEqual(WorkWord(defaults: stored("project"), on: true).customerKindLabel, "Customer")
        let own = WorkWord(defaults: stored(WorkWord.custom, one: "Patient", many: "Patients"), on: true)
        XCTAssertEqual([own.oneTitle, own.tabTitle], ["Patient", "Patients"])
        XCTAssertTrue(SettingsSearch.results(for: "patients", word: own).contains { $0.id == "topics.list" })
    }

    func testEachListedWordHasItsOwnWords() {
        let expected: [(String, String, String, String, String, String)] = [
            ("client", "Clients", "Clients and topics", "Show only this client", "Clients could not be loaded.", "Client"),
            ("customer", "Customers", "Customers and topics", "Show only this customer", "Customers could not be loaded.", "Customer"),
            ("project", "Projects", "Projects and topics", "Show only this project", "Projects could not be loaded.", "Project"),
            ("engagement", "Engagements", "Engagements and topics", "Show only this engagement", "Engagements could not be loaded.", "Engagement"),
            ("product", "Products", "Products and topics", "Show only this product", "Products could not be loaded.", "Product"),
            ("matter", "Matters", "Matters and topics", "Show only this matter", "Matters could not be loaded.", "Matter"),
            ("case", "Cases", "Cases and topics", "Show only this case", "Cases could not be loaded.", "Case"),
            ("account", "Accounts", "Accounts and topics", "Show only this account", "Accounts could not be loaded.", "Account"),
        ]
        XCTAssertEqual(expected.map(\.0), WorkWord.listed)
        for (code, tab, heading, filter, error, one) in expected {
            let word = WorkWord(word: code)
            XCTAssertEqual(word.tabTitle, tab)
            XCTAssertEqual(word.heading, heading)
            XCTAssertEqual(word.showOnlyTitle(name: "Acme Co"), filter)
            XCTAssertEqual(word.loadError, error)
            XCTAssertEqual(word.oneTitle, one)
        }
    }

    /// Many languages use one word for a client and a customer. The two choices must still read differently.
    func testClientsAndCustomersReadDifferentlyInEveryLanguage() throws {
        let pairs = [
            ("Clients", "Customers"), ("Clients and topics", "Customers and topics"), ("Show only this client", "Show only this customer"),
            ("Clients could not be loaded.", "Customers could not be loaded."), ("Client", "workWord.customerOne"),
        ]
        for language in ["de", "es", "fr", "fr-CA", "pt"] {
            let path = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj"), language)
            let bundle = try XCTUnwrap(Bundle(path: path), language)
            for (client, customer) in pairs {
                let shown = [client, customer].map { bundle.localizedString(forKey: $0, value: "missing", table: nil) }
                XCTAssertFalse(shown.contains("missing"), "\(language): \(customer)")
                XCTAssertNotEqual(shown[0], shown[1], "\(language): \(customer)")
            }
        }
    }

    func testAWordOfThePersonsOwnIsShownAsTyped() {
        let word = WorkWord(word: "custom", one: " Patient ", many: " Patients ")
        XCTAssertEqual(word.tabTitle, "Patients")
        XCTAssertEqual(word.heading, "Patients and topics")
        XCTAssertEqual(word.showOnlyTitle(name: "Acme Co"), "Show only Acme Co")
        XCTAssertEqual(word.loadError, "Patients could not be loaded.")
        XCTAssertEqual(word.oneTitle, "Patient")
        XCTAssertEqual(word.searchWords, ["Patients", "Patient"])
        // With no word for one, the page heading keeps "Client".
        XCTAssertEqual(WorkWord(word: "custom", one: "", many: "Patients").oneTitle, "Client")
    }

    func testAnUnsetOrUnknownWordOrAnOwnWordWithNoPluralReadsAsClients() {
        for word in [WorkWord(word: ""), WorkWord(word: "patient"), WorkWord(word: "custom", one: "Patient", many: "  ")] {
            XCTAssertEqual(word, WorkWord())
            XCTAssertEqual(word.tabTitle, "Clients")
        }
    }

    func testATopicOfTheCustomerKindIsCalledByTheWordOnlyWhenItNamesACustomer() {
        XCTAssertEqual(WorkWord(word: "client").customerKindLabel, "Client")
        XCTAssertEqual(WorkWord(word: "customer").customerKindLabel, "Customer")
        XCTAssertEqual(WorkWord(word: "account").customerKindLabel, "Account")
        for code in ["project", "engagement", "product", "matter", "case"] {
            XCTAssertEqual(WorkWord(word: code).customerKindLabel, "Customer")
        }
        XCTAssertEqual(WorkWord(word: "custom", one: "Patient", many: "Patients").customerKindLabel, "Customer")
        XCTAssertEqual(ClientThreadsAdapter.kindLabel("customer", word: WorkWord(word: "account")), "Account")
        XCTAssertEqual(ClientThreadsAdapter.kindLabel("project", word: WorkWord(word: "account")), "Project")
    }

    func testHomeUsesTheChosenWord() {
        let word = WorkWord(word: "matter")
        XCTAssertEqual(ClientThreadsAdapter.topBar(selection: .clients, word: word).clientsTitle, "Matters")
        let failed = ClientThreadsAdapter.model(read: nil, failed: true, pinned: [], next: nil, word: word)
        XCTAssertEqual(failed.heading, "Matters and topics")
        XCTAssertEqual(failed.load, .failed(title: "Matters could not be loaded.", help: ""))
    }

    func testTheThreeSettingsAreStoredSyncedAndApplied() {
        let d = defaults()
        let profile = ProfileSettings(defaults: d)
        XCTAssertEqual(profile.word, WorkWord())
        profile.workWord = "custom"
        profile.workWordOne = "Patient"
        profile.workWordMany = "Patients"
        XCTAssertEqual(WorkWord(defaults: d).tabTitle, "Patients")
        let sent = Dictionary(uniqueKeysWithValues: profile.syncValues().map { ($0.key, $0.value) })
        XCTAssertEqual(sent["profile.workWord"], "custom")
        XCTAssertEqual(sent["profile.workWordOne"], "Patient")
        XCTAssertEqual(sent["profile.workWordMany"], "Patients")

        // Another device's choice arrives.
        let other = ProfileSettings(defaults: defaults())
        for (key, value) in sent where key.hasPrefix("profile.workWord") { XCTAssertTrue(other.apply(fieldKey: key, value: value)) }
        XCTAssertEqual(other.word, profile.word)
        XCTAssertTrue(other.apply(fieldKey: "profile.workWord", value: "case"))
        XCTAssertEqual(other.word.tabTitle, "Cases")
        // A word a newer build added is not applied: the word here stays.
        XCTAssertFalse(other.apply(fieldKey: "profile.workWord", value: "patient"))
        XCTAssertEqual(other.workWord, "case")
    }

    func testSettingsOffersTheListedWordsThenAWordOfYourOwn() {
        let model = TopicsAdapter.wordModel(word: "", one: "", many: "")
        XCTAssertEqual(model.label, "What do you call the work you track?")
        XCTAssertEqual(model.options.map(\.title), ["Clients", "Customers", "Projects", "Engagements", "Products", "Matters", "Cases", "Accounts", "A word of your own"])
        XCTAssertEqual(model.selection, "client")
        XCTAssertEqual(model.ownOptionId, "custom")
        XCTAssertEqual([model.oneLabel, model.manyLabel], ["One", "Many"])
        let own = TopicsAdapter.wordModel(word: "custom", one: "Patient", many: "Patients")
        XCTAssertEqual([own.selection, own.one, own.many], ["custom", "Patient", "Patients"])
    }

    func testSettingsSearchFindsTopicsByTheChosenWord() {
        let own = WorkWord(word: "custom", one: "Patient", many: "Patients")
        XCTAssertTrue(SettingsSearch.results(for: "patients", word: own).contains { $0.id == "topics.list" })
        XCTAssertTrue(SettingsSearch.results(for: "matters", word: WorkWord(word: "matter")).contains { $0.id == "topics.list" })
        XCTAssertFalse(SettingsSearch.results(for: "patients", word: WorkWord()).contains { $0.id == "topics.list" })
    }
}
