import XCTest
@testable import Whimbrel

/// The phones get the next 14 days of calendar events, while the Mac's own surfaces
/// (Today, the menu bar, the meeting trigger) keep their today-only window, and other
/// devices' events are still read only 48 hours ahead.
final class CalendarSyncHorizonTests: XCTestCase {
    private func meeting(id: String, title: String, start: Date, source: MeetingSource, response: SelfResponse? = nil, allDay: Bool = false) -> QualifyingMeeting {
        QualifyingMeeting(
            id: id, title: title, startDate: start, endDate: start.addingTimeInterval(1800),
            attendees: ["alice@x.com"], conferenceLink: nil, source: source, appBundleID: nil, organizerEmail: nil, organizerName: nil, selfIsOrganizer: false, selfResponse: response, isAllDay: allDay
        )
    }

    private var now: Date {
        Calendar.current.date(bySettingHour: 8, minute: 0, second: 0, of: Date(timeIntervalSince1970: 1_761_000_000))!
    }

    private let day: TimeInterval = 24 * 3600

    func testSyncHorizonIsFourteenDays() {
        XCTAssertEqual(AppState.calendarSyncHorizon, 1_209_600)
    }

    func testSendsDayThirteenAndNotDayFifteen() {
        let near = meeting(id: "wk-13", title: "Board", start: now.addingTimeInterval(13 * day), source: .calendar)
        let far = meeting(id: "wk-15", title: "Offsite", start: now.addingTimeInterval(15 * day), source: .calendar)
        let nearOAuth = meeting(id: "o-13", title: "Partner Connect", start: now.addingTimeInterval(13 * day + 3600), source: .googleCalendar)
        let farOAuth = meeting(id: "o-15", title: "Summit", start: now.addingTimeInterval(15 * day + 3600), source: .googleCalendar)
        let result = AppState.syncMeetings(eventKit: [], week: [near, far], oauth: [nearOAuth, farOAuth], now: now)
        XCTAssertEqual(Set(result.map(\.id)), ["wk-13", "o-13"])
    }

    /// A removal or a move is noticed from this list, so it reaches as far as what is sent.
    func testPresenceCoversTheWholeSyncHorizon() {
        let near = meeting(id: "ek-d10", title: "Review", start: now.addingTimeInterval(10 * day), source: .calendar)
        let far = meeting(id: "ek-d15", title: "Offsite", start: now.addingTimeInterval(15 * day), source: .calendar)
        let present = AppState.eventKitPresence(eventKit: [], week: [near, far], now: now, fetchSucceeded: true)
        XCTAssertEqual(present?.map(\.startUnixMs), [Int64(near.startDate.timeIntervalSince1970 * 1000)])
    }

    /// What is sent reaches 14 days; what is read from other devices stays at 48 hours.
    func testSyncedReadStopsAtFortyEightHours() {
        XCTAssertEqual(AppState.syncedReadHorizon, 172_800)
        let until = AppState.syncedReadUntil(now: now)
        XCTAssertEqual(until, min(CalendarService.weekWindow(now: now).upperBound, now.addingTimeInterval(48 * 3600)))
        XCTAssertEqual(until, now.addingTimeInterval(48 * 3600))
    }

    func testIncludesTomorrow() {
        let today = meeting(id: "ek-1", title: "Standup", start: now.addingTimeInterval(2 * 3600), source: .calendar)
        let tomorrow = meeting(id: "wk-1", title: "Planning", start: now.addingTimeInterval(25 * 3600), source: .calendar)
        let result = AppState.syncMeetings(eventKit: [today], week: [tomorrow], oauth: [], now: now)
        XCTAssertEqual(Set(result.map(\.id)), ["ek-1", "wk-1"])
    }

    func testExcludesBeyondTheSyncHorizon() {
        let past = meeting(id: "wk-2", title: "Offsite", start: now.addingTimeInterval(14 * day + 3600), source: .calendar)
        let pastOAuth = meeting(id: "o-2", title: "Partner Connect", start: now.addingTimeInterval(14 * day + 3600), source: .googleCalendar)
        let inside = meeting(id: "wk-3", title: "Review", start: now.addingTimeInterval(14 * day - 3600), source: .calendar)
        let result = AppState.syncMeetings(eventKit: [], week: [past, inside], oauth: [pastOAuth], now: now)
        XCTAssertEqual(result.map(\.id), ["wk-3"])
    }

    func testKeepsTodaysAlreadyStartedMeetings() {
        let started = meeting(id: "ek-4", title: "Early call", start: now.addingTimeInterval(-1800), source: .calendar)
        XCTAssertEqual(AppState.syncMeetings(eventKit: [started], week: [], oauth: [], now: now).map(\.id), ["ek-4"])
    }

    func testMergesDuplicatesAcrossSources() {
        let start = now.addingTimeInterval(3600)
        let ek = meeting(id: "ek-5", title: "Standup", start: start, source: .calendar)
        let oauth = meeting(id: "o-5", title: "STANDUP", start: start, source: .googleCalendar)
        XCTAssertEqual(AppState.syncMeetings(eventKit: [ek], week: [], oauth: [oauth], now: now).count, 1)
    }

    func testExcludesDeclinedMeetings() {
        let declined = meeting(id: "wk-6", title: "Skipped", start: now.addingTimeInterval(3 * 3600), source: .calendar, response: .declined)
        let accepted = meeting(id: "wk-7", title: "Going", start: now.addingTimeInterval(5 * 3600), source: .calendar, response: .accepted)
        let declinedOAuth = meeting(id: "o-6", title: "Skipped too", start: now.addingTimeInterval(26 * 3600), source: .googleCalendar, response: .declined)
        let result = AppState.syncMeetings(eventKit: [], week: [declined, accepted], oauth: [declinedOAuth], now: now)
        XCTAssertEqual(result.map(\.id), ["wk-7"])
    }

    func testKeepsTentativeAndUnknownResponses() {
        let tentative = meeting(id: "ek-8", title: "Maybe", start: now.addingTimeInterval(3600), source: .calendar, response: .tentative)
        let unknown = meeting(id: "ek-9", title: "No reply", start: now.addingTimeInterval(7200), source: .calendar, response: nil)
        let result = AppState.syncMeetings(eventKit: [tentative, unknown], week: [], oauth: [], now: now)
        XCTAssertEqual(Set(result.map(\.id)), ["ek-8", "ek-9"])
    }

    func testDedupesSameEventInEventKitAndWeek() {
        let start = now.addingTimeInterval(3600)
        let inEventKit = meeting(id: "ek-10", title: "Standup", start: start, source: .calendar)
        let inWeek = meeting(id: "ek-10", title: "Standup", start: start, source: .calendar)
        XCTAssertEqual(AppState.syncMeetings(eventKit: [inEventKit], week: [inWeek], oauth: [], now: now).map(\.id), ["ek-10"])
    }

    func testKeepsRecurringOccurrencesOnDifferentDays() {
        let todayStart = now.addingTimeInterval(2 * 3600)
        let tomorrowStart = todayStart.addingTimeInterval(24 * 3600)
        let todayOccurrence = meeting(id: "ek-11", title: "Standup", start: todayStart, source: .calendar)
        let tomorrowOccurrence = meeting(id: "ek-11", title: "Standup", start: tomorrowStart, source: .calendar)
        let result = AppState.syncMeetings(eventKit: [todayOccurrence], week: [tomorrowOccurrence], oauth: [], now: now)
        XCTAssertEqual(result.map(\.startDate), [todayStart, tomorrowStart])
    }

    // MARK: - Apple Calendar presence

    func testNoReconcileWithoutASuccessfulFetch() {
        let m = meeting(id: "ek-20", title: "Standup", start: now.addingTimeInterval(3600), source: .calendar)
        XCTAssertNil(AppState.eventKitPresence(eventKit: [m], week: [], now: now, fetchSucceeded: false))
        XCTAssertNil(AppState.eventKitPresence(eventKit: [], week: [], now: now, fetchSucceeded: false))
    }

    func testPresenceIsTakenBeforeMergingWithGoogle() {
        let start = now.addingTimeInterval(3600)
        let ek = meeting(id: "ek-21", title: "Standup", start: start, source: .calendar)
        let twin = meeting(id: "o-21", title: "STANDUP", start: start, source: .googleCalendar)
        // The merge keeps only the Google copy, but the meeting is still in Apple Calendar.
        XCTAssertEqual(AppState.syncMeetings(eventKit: [ek], week: [], oauth: [twin], now: now).map(\.id), ["o-21"])
        let present = AppState.eventKitPresence(eventKit: [ek], week: [], now: now, fetchSucceeded: true)
        XCTAssertEqual(present?.count, 1)
        XCTAssertEqual(present?.first?.startUnixMs, Int64(start.timeIntervalSince1970 * 1000))
    }

    func testPresenceDropsDeclinedMeetings() {
        let declined = meeting(id: "ek-22", title: "Skipped", start: now.addingTimeInterval(3600), source: .calendar, response: .declined)
        let kept = meeting(id: "ek-23", title: "Going", start: now.addingTimeInterval(7200), source: .calendar, response: .accepted)
        let beyond = meeting(id: "ek-24", title: "Later", start: now.addingTimeInterval(15 * day), source: .calendar)
        let dup = meeting(id: "ek-23", title: "Going", start: now.addingTimeInterval(7200), source: .calendar, response: .accepted)
        let present = AppState.eventKitPresence(eventKit: [declined, kept], week: [dup, beyond], now: now, fetchSucceeded: true)
        XCTAssertEqual(present?.count, 1)
    }

    func testEmptySuccessfulFetchIsAnEmptyPresenceList() {
        let present = AppState.eventKitPresence(eventKit: [], week: [], now: now, fetchSucceeded: true)
        XCTAssertNotNil(present)
        XCTAssertEqual(present?.count, 0)
    }

    private func present(_ n: Int) -> [PresentEvent] {
        (0..<n).map { PresentEvent(externalId: "e\($0)", startUnixMs: Int64($0)) }
    }

    func testEmptyAfterNonEmptyNeedsASecondRefresh() {
        let first = AppState.confirmedPresence(current: [], previousCount: 3, emptyStreak: 0, generation: 5, lastGeneration: 4)
        XCTAssertNil(first.present)
        XCTAssertEqual(first.emptyStreak, 1)
        let second = AppState.confirmedPresence(current: [], previousCount: 3, emptyStreak: first.emptyStreak, generation: 6, lastGeneration: first.lastGeneration)
        XCTAssertEqual(second.present?.count, 0)
        // A non-empty list in between resets the streak.
        let back = AppState.confirmedPresence(current: present(2), previousCount: 3, emptyStreak: 1, generation: 6, lastGeneration: 5)
        XCTAssertEqual(back.present?.count, 2)
        XCTAssertEqual(back.emptyStreak, 0)
        // A failed fetch passes nil and resets the streak.
        let failed = AppState.confirmedPresence(current: nil, previousCount: 3, emptyStreak: 1, generation: 6, lastGeneration: 5)
        XCTAssertNil(failed.present)
        XCTAssertEqual(failed.emptyStreak, 0)
    }

    func testRepeatPersistOfTheSameRefreshDoesNotConfirmAnEmptyList() {
        let first = AppState.confirmedPresence(current: [], previousCount: 3, emptyStreak: 0, generation: 5, lastGeneration: 4)
        XCTAssertNil(first.present)
        let again = AppState.confirmedPresence(current: [], previousCount: 3, emptyStreak: first.emptyStreak, generation: 5, lastGeneration: first.lastGeneration)
        XCTAssertNil(again.present)
        XCTAssertEqual(again.emptyStreak, 1)
    }

    func testEmptyFirstReconcileNeedsASecondRefresh() {
        // Nothing known yet (a launch): the first empty read is withheld, even so.
        let first = AppState.confirmedPresence(current: [], previousCount: nil, emptyStreak: 0, generation: 1, lastGeneration: 0)
        XCTAssertNil(first.present)
        XCTAssertEqual(first.emptyStreak, 1)
        let second = AppState.confirmedPresence(current: [], previousCount: nil, emptyStreak: first.emptyStreak, generation: 2, lastGeneration: first.lastGeneration)
        XCTAssertEqual(second.present?.count, 0)
        // Same for a known-empty previous list.
        let zero = AppState.confirmedPresence(current: [], previousCount: 0, emptyStreak: 0, generation: 1, lastGeneration: 0)
        XCTAssertNil(zero.present)
    }

    func testFetchWithNoCalendarsIsNotASuccess() {
        XCTAssertFalse(CalendarService.fetchSucceeded(accessible: true, calendarCount: 0))
        XCTAssertFalse(CalendarService.fetchSucceeded(accessible: false, calendarCount: 4))
        XCTAssertTrue(CalendarService.fetchSucceeded(accessible: true, calendarCount: 1))
    }

    // MARK: Today panel filter (#657)

    func testPanelHidesDeclinedAndAllDayButTheTriggerListKeepsThem() {
        let t = now.addingTimeInterval(3600)
        let declined = meeting(id: "d", title: "Declined", start: t, source: .calendar, response: .declined)
        let allDay = meeting(id: "a", title: "Offsite", start: now, source: .calendar, allDay: true)
        let kept = meeting(id: "k", title: "Standup", start: t.addingTimeInterval(3600), source: .calendar, response: .tentative)
        let declinedOAuth = meeting(id: "od", title: "Skipped", start: t.addingTimeInterval(7200), source: .googleCalendar, response: .declined)
        let all = AppState.todaysMeetings(eventKit: [declined, allDay, kept], oauth: [declinedOAuth], now: now)
        XCTAssertEqual(Set(all.map(\.id)), ["d", "a", "k", "od"])
        let panel = AppState.todaysMeetings(eventKit: [declined, allDay, kept], oauth: [declinedOAuth], now: now, forPanel: true)
        XCTAssertEqual(panel.map(\.id), ["k"])
    }

    // MARK: DST-safe window (#657)

    private func newYork() -> Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "America/New_York")!
        return c
    }

    private func ny(_ cal: Calendar, _ y: Int, _ m: Int, _ d: Int, _ h: Int, _ min: Int = 0) -> Date {
        cal.date(from: DateComponents(year: y, month: m, day: d, hour: h, minute: min))!
    }

    func testWindowEndOnTheEveningBeforeSpringForwardIsTheStartOfTomorrow() {
        let cal = newYork()
        let end = CalendarService.todayWindowEnd(now: ny(cal, 2026, 3, 7, 23, 30), calendar: cal)
        XCTAssertEqual(end, ny(cal, 2026, 3, 8, 0))
    }

    func testWindowEndJustAfterMidnightOnFallBackDayIsTheStartOfTomorrow() {
        let cal = newYork()
        let now = ny(cal, 2026, 11, 1, 0, 30)
        let end = CalendarService.todayWindowEnd(now: now, calendar: cal)
        XCTAssertEqual(end, ny(cal, 2026, 11, 2, 0))
        XCTAssertGreaterThan(end, now)
    }

    func testTriggerListKeepsTheLaterTodayMeetingJustAfterMidnightOnFallBack() {
        let cal = newYork()
        let now = ny(cal, 2026, 11, 1, 0, 30)
        let evening = meeting(id: "e", title: "Evening", start: ny(cal, 2026, 11, 1, 23, 45), source: .googleCalendar)
        let tomorrow = meeting(id: "t", title: "Tomorrow", start: ny(cal, 2026, 11, 2, 0, 15), source: .googleCalendar)
        let result = AppState.todaysMeetings(eventKit: [], oauth: [evening, tomorrow], now: now, calendar: cal)
        XCTAssertEqual(result.map(\.id), ["e"])
    }

    func testTriggerListDoesNotReachIntoTheDayAfterTomorrowOnSpringForwardEve() {
        let cal = newYork()
        let now = ny(cal, 2026, 3, 7, 23, 30)
        let today = meeting(id: "a", title: "Late", start: ny(cal, 2026, 3, 7, 23, 45), source: .googleCalendar)
        let tomorrow = meeting(id: "b", title: "Tomorrow", start: ny(cal, 2026, 3, 8, 0, 30), source: .googleCalendar)
        let result = AppState.todaysMeetings(eventKit: [], oauth: [today, tomorrow], now: now, calendar: cal)
        XCTAssertEqual(result.map(\.id), ["a"])
    }
}

/// Ask answers schedule questions from the calendar Today holds: every Ask carries the events (EventKit and
/// the Google connector, deduped the way Today does) in its routing JSON, and core answers from them.
final class AskCalendarTests: XCTestCase {
    private func meeting(id: String, title: String, start: Date, source: MeetingSource = .calendar, attendees: [String] = ["Ann Lee"]) -> QualifyingMeeting {
        QualifyingMeeting(
            id: id, title: title, startDate: start, endDate: start.addingTimeInterval(1800),
            attendees: attendees, conferenceLink: nil, source: source, appBundleID: nil, organizerEmail: nil, organizerName: nil, selfIsOrganizer: false, selfResponse: nil
        )
    }

    private func routing(_ calendar: CoreAskCalendar?) -> CoreRoutingConfig {
        CoreRoutingConfig(
            anthropicKey: nil, openaiKey: nil, googleKey: nil, typesafeKey: nil, userDailyCapCents: nil, globalDailyCapCents: nil,
            sensitive: false, preferredProvider: "ollama", preferredModel: "", customInstructions: "",
            dailyDigestInstructions: "", weeklyDigestInstructions: "", calendar: calendar
        )
    }

    /// Tomorrow at `hour` o'clock, local time.
    private func tomorrow(at hour: Int) -> Date {
        let cal = Calendar.current
        let day = cal.date(byAdding: .day, value: 1, to: cal.startOfDay(for: Date()))!
        return cal.date(bySettingHour: hour, minute: 0, second: 0, of: day)!
    }

    func testTheSnapshotHoldsTodayAndTheWeekOnceEachAndMarksTheGoogleConnector() throws {
        let now = Date()
        let standup = meeting(id: "ek-1", title: "Standup", start: tomorrow(at: 9))
        let twin = google(id: "g-0", title: "Standup", start: tomorrow(at: 9))
        let review = google(id: "g-1", title: "Design review", start: tomorrow(at: 14))
        let solo = google(id: "g-2", title: "Dentist", start: tomorrow(at: 16), attendees: [])
        let snapshot = AppState.askCalendar(eventKit: [standup], google: [twin, review, solo], connected: true, now: now, connectHint: "Connect one.")
        // Every Google event is sent, solo appointments too, so nothing here is meetings-only.
        XCTAssertFalse(snapshot.meetingsOnly)
        XCTAssertEqual(snapshot.events.map(\.title), ["Standup", "Design review", "Dentist"])
        XCTAssertEqual(snapshot.events.map(\.source), ["eventkit", "google", "google"])
        XCTAssertTrue(snapshot.connected)
        XCTAssertEqual(snapshot.fromUnixMs, Int64((now.addingTimeInterval(-15 * 60).timeIntervalSince1970 * 1000).rounded()))
        let until = CalendarService.weekWindow(now: now).upperBound
        XCTAssertEqual(snapshot.untilUnixMs, Int64((until.timeIntervalSince1970 * 1000).rounded()))
    }

    private func google(id: String, title: String, start: Date, attendees: [String] = ["Ann Lee"], allDay: Bool = false, response: SelfResponse? = nil) -> CoreScheduleEvent {
        CoreScheduleEvent(
            id: id, title: title, startUnixMs: Int64(start.timeIntervalSince1970 * 1000), endUnixMs: Int64(start.addingTimeInterval(allDay ? 86_400 : 1800).timeIntervalSince1970 * 1000),
            allDay: allDay, attendees: attendees, link: "", location: "", selfResponse: response
        )
    }

    func testSyncedMeetingsAreTheOnlyMeetingsOnlySource() {
        let synced = meeting(id: "s-1", title: "From the phone", start: tomorrow(at: 10))
        XCTAssertTrue(AppState.askCalendar(eventKit: [], synced: [synced], connected: true, now: Date(), connectHint: "x").meetingsOnly)
        XCTAssertFalse(AppState.askCalendar(eventKit: [], google: [google(id: "g", title: "G", start: tomorrow(at: 10))], connected: true, now: Date(), connectHint: "x").meetingsOnly)
    }

    func testSoloAndAllDayEventsAreSentAndDeclinedOnesAreNot() {
        let solo = meeting(id: "solo", title: "Dentist", start: tomorrow(at: 15), attendees: [])
        var allDay = meeting(id: "all", title: "Offsite", start: Calendar.current.startOfDay(for: tomorrow(at: 9)))
        allDay.isAllDay = true
        let declined = google(id: "d", title: "Skipped", start: tomorrow(at: 11), response: .declined)
        let holiday = google(id: "h", title: "Holiday", start: Calendar.current.startOfDay(for: tomorrow(at: 9)).addingTimeInterval(86_400 + 3600), attendees: [], allDay: true)
        let snapshot = AppState.askCalendar(eventKit: [solo, allDay], google: [declined, holiday], connected: true, now: Date(), connectHint: "x")
        // The declined Google event is left out; the Google all-day one is kept, with no attendees.
        XCTAssertEqual(snapshot.events.map(\.title), ["Offsite", "Dentist", "Holiday"])
        XCTAssertEqual(snapshot.events.map(\.allDay), [true, false, true])
        XCTAssertEqual(snapshot.events.last?.attendees, [])
    }

    func testTheRoutingJSONCarriesTheCalendarOnlyWhenOneIsSet() throws {
        let snapshot = CoreAskCalendar.make(
            events: [CoreAskCalendar.Event(meeting(id: "a", title: "Standup", start: tomorrow(at: 9), source: .googleCalendar))],
            connected: true, meetingsOnly: false, from: Date(), until: Date().addingTimeInterval(86_400 * 7), connectHint: "Connect one."
        )
        let json = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(routing(snapshot))) as? [String: Any])
        let calendar = try XCTUnwrap(json["calendar"] as? [String: Any])
        XCTAssertEqual(calendar["connected"] as? Bool, true)
        XCTAssertEqual(calendar["connect_hint"] as? String, "Connect one.")
        let events = try XCTUnwrap(calendar["events"] as? [[String: Any]])
        XCTAssertEqual(events.first?["title"] as? String, "Standup")
        XCTAssertEqual(events.first?["source"] as? String, "google")
        XCTAssertNotNil(events.first?["start_unix_ms"])
        // Every copy of a routing config keeps it.
        XCTAssertEqual(routing(snapshot).localOnly().calendar, snapshot)
        XCTAssertEqual(routing(snapshot).withTypesafeKey("k").calendar, snapshot)
        let bare = try XCTUnwrap(JSONSerialization.jsonObject(with: JSONEncoder().encode(routing(nil))) as? [String: Any])
        XCTAssertNil(bare["calendar"])
    }

    /// The whole path through the real core: the events passed in are what the prompt lists, and an empty
    /// day and a missing calendar get their short instructions.
    func testCoreAnswersFromTheEventsPassedIn() throws {
        let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        let store = try XCTUnwrap(CoreMemoryStore(path: dir.appendingPathComponent("test.sqlite"), modelsDir: nil))
        let now = Date()
        let query = "what meetings do I have tomorrow?"
        func prompt(_ calendar: CoreAskCalendar?) throws -> String {
            let prepared = try XCTUnwrap(store.prepareAsk(query, routing: routing(calendar)))
            let data = try prepared.get()
            _ = store.discardAsk(prepareId: data.prepareId)
            return data.prompt
        }

        let busy = AppState.askCalendar(
            eventKit: [meeting(id: "ek-1", title: "Zebra planning sync", start: tomorrow(at: 9), attendees: ["Ann Lee"])], connected: true, now: now, connectHint: "x"
        )
        let listed = try prompt(busy)
        XCTAssertTrue(listed.contains("YOUR CALENDAR") && listed.contains("Zebra planning sync") && listed.contains("Ann Lee"), listed)

        let empty = AppState.askCalendar(eventKit: [], connected: true, now: now, connectHint: "x")
        XCTAssertTrue(try prompt(empty).contains("Nothing on your calendar tomorrow."))

        // With only meetings on the list (events synced from another device), an empty day is "no meetings", never a free day.
        let meetingsOnly = AppState.askCalendar(eventKit: [], synced: [meeting(id: "far", title: "Far off", start: tomorrow(at: 9).addingTimeInterval(86_400 * 30))], connected: true, now: now, connectHint: "x")
        XCTAssertTrue(try prompt(meetingsOnly).contains("No meetings on your calendar tomorrow."))

        let none = AppState.askCalendar(eventKit: [], connected: false, now: now, connectHint: "Open Settings, then Connectors.")
        let missing = try prompt(none)
        XCTAssertTrue(missing.contains("no calendar is connected") && missing.contains("Open Settings, then Connectors."), missing)

        // No calendar sent: the Ask is the plain memory Ask.
        XCTAssertFalse(try prompt(nil).contains("YOUR CALENDAR"))
    }
}
