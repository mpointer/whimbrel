import SwiftUI
import XCTest
@testable import Whimbrel

/// The twin of Android's `LookAheadTest.kt`: the same dates and expectations.
@MainActor
final class LookAheadTests: XCTestCase {
    private static func calendar(_ zone: String = "UTC") -> Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: zone)!
        return c
    }
    private let utc = LookAheadTests.calendar()
    private let prepBrief = #"{"summary":{"text":"s"},"attendees":[],"open_items":[],"open_questions":[]}"#

    private func date(_ year: Int, _ month: Int, _ day: Int, _ hour: Int = 0, _ minute: Int = 0, in calendar: Calendar? = nil) -> Date {
        (calendar ?? utc).date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute))!
    }
    private func dec(_ day: Int) -> Date { date(2026, 12, day) }
    private var friday: Date { dec(4) }
    private func ms(_ d: Date) -> Int64 { Int64(d.timeIntervalSince1970 * 1000) }
    private func at(_ day: Date, _ hour: Int, _ minute: Int = 0, in calendar: Calendar? = nil) -> Int64 {
        ms((calendar ?? utc).date(bySettingHour: hour, minute: minute, second: 0, of: day)!)
    }

    private func event(_ id: String, _ startMs: Int64, _ title: String? = nil, _ attendees: [String] = [], rowId: Int64? = nil) -> PhoneCalendarEvent {
        PhoneCalendarEvent(externalId: id, source: "google_calendar", title: title ?? id, startUnixMs: startMs, attendees: attendees, rowId: rowId)
    }

    private func prep(_ id: String, _ startMs: Int64, brief: String? = nil) throws -> PhoneMeetingPrep {
        let json = try JSONSerialization.data(withJSONObject: ["event_id": id, "title": "Acme sync", "start_unix_ms": startMs, "brief_json": brief ?? prepBrief])
        return try JSONDecoder().decode(PhoneMeetingPrep.self, from: json)
    }

    private func read(_ store: FakeStore?, _ look: Look, today: Date, calendar: Calendar? = nil) async -> TodayModel {
        let model = TodayModel()
        let sync = SyncModel(store: store, credentials: FakeCredentials())
        await model.reloadAhead(sync: sync, look: look, today: today, calendar: calendar ?? utc)
        return model
    }

    func testTheViewsCoverTheirDaysFromAFriday() {
        XCTAssertEqual(LookAhead.days(.today, today: friday, calendar: utc), [friday])
        XCTAssertEqual(LookAhead.days(.tomorrow, today: friday, calendar: utc), [dec(5)])
        XCTAssertEqual(LookAhead.days(.thisWeek, today: friday, calendar: utc), [dec(6)])
        XCTAssertEqual(LookAhead.days(.nextWeek, today: friday, calendar: utc), (7...13).map(dec))
        XCTAssertEqual(LookAhead.days(.today, today: date(2026, 12, 4, 23, 59), calendar: utc), [friday], "any time of the day")
    }

    func testWeeksRunMondayToSunday() {
        XCTAssertEqual(LookAhead.days(.thisWeek, today: dec(7), calendar: utc), (9...13).map(dec))
        XCTAssertEqual(LookAhead.days(.nextWeek, today: dec(7), calendar: utc), (14...20).map(dec))
        XCTAssertEqual(LookAhead.days(.nextWeek, today: dec(6), calendar: utc), (7...13).map(dec))
    }

    func testTheWeekStartsMondayWhateverTheCalendarSays() {
        for firstWeekday in 1...7 {
            var calendar = utc
            calendar.firstWeekday = firstWeekday
            XCTAssertEqual(LookAhead.days(.thisWeek, today: dec(7), calendar: calendar), (9...13).map(dec), "firstWeekday \(firstWeekday)")
            XCTAssertEqual(LookAhead.days(.nextWeek, today: dec(6), calendar: calendar), (7...13).map(dec), "firstWeekday \(firstWeekday)")
        }
    }

    func testThisWeekIsHiddenWhenNoDaysAreLeftAfterTomorrow() {
        XCTAssertEqual(LookAhead.visible(today: friday, calendar: utc), [.today, .tomorrow, .thisWeek, .nextWeek])
        let without: [Look] = [.today, .tomorrow, .nextWeek]
        XCTAssertEqual(LookAhead.visible(today: dec(5), calendar: utc), without)
        XCTAssertEqual(LookAhead.visible(today: dec(6), calendar: utc), without)
    }

    func testASelectionNoLongerOfferedShowsToday() {
        XCTAssertEqual(LookAhead.effective(.thisWeek, today: friday, calendar: utc), .thisWeek)
        XCTAssertEqual(LookAhead.effective(.thisWeek, today: dec(5), calendar: utc), .today)
    }

    func testShownKeepsEmptyWeekdaysAndDropsEmptyWeekendDays() {
        let week = (7...13).map(dec)
        XCTAssertEqual(LookAhead.shown(week, byDay: [:], calendar: utc), (7...11).map(dec))
        let byDay = [dec(13): [event("sun", at(dec(13), 10))], dec(12): []]
        XCTAssertEqual(LookAhead.shown(week, byDay: byDay, calendar: utc), (7...11).map(dec) + [dec(13)])
    }

    func testOnlyTomorrowSaysNoMeetings() {
        XCTAssertEqual(LookAhead.emptyLine(.tomorrow), "No meetings", "a weekend tomorrow with nothing too")
        XCTAssertEqual(LookAhead.emptyLine(.thisWeek), "No meetings synced for this day.")
        XCTAssertEqual(LookAhead.emptyLine(.nextWeek), "No meetings synced for this day.")
    }

    func testAWeekendTomorrowWithNothingHasNoHeadingAndSaysNoMeetings() async throws {
        let model = await read(FakeStore(), .tomorrow, today: friday)
        let ahead = try XCTUnwrap(model.ahead)
        XCTAssertTrue(ahead.days.isEmpty)
        XCTAssertEqual(LookAhead.emptyLine(ahead.look), "No meetings")
    }

    func testLastTimeShowsTheYearOnlyWhenItIsNotTheCurrentOne() {
        XCTAssertFalse(LookAhead.lastTimeDay(ms(date(2026, 1, 5, 12)), now: friday, calendar: utc).contains("2026"))
        XCTAssertTrue(LookAhead.lastTimeDay(ms(date(2025, 12, 30, 12)), now: friday, calendar: utc).contains("2025"))
    }

    func testAWeekAcrossTheSpringClockChangeKeepsSevenCalendarDays() {
        let newYork = Self.calendar("America/New_York")
        let days = LookAhead.days(.nextWeek, today: date(2027, 3, 5, in: newYork), calendar: newYork)
        XCTAssertEqual(Set(days).count, 7)
        XCTAssertEqual(days.last, date(2027, 3, 14, in: newYork))
        let bounds = days.map { LookAhead.bounds($0, calendar: newYork) }
        for (a, b) in zip(bounds, bounds.dropFirst()) { XCTAssertEqual(a.until, b.from, "each day ends where the next starts") }
        XCTAssertEqual(bounds.last!.until - bounds.last!.from, 23 * 3_600_000, "the clocks go forward on the Sunday")
    }

    func testEventsAreGroupedByLocalCalendarDayAcrossTheClockChange() async throws {
        let newYork = Self.calendar("America/New_York")
        let sunday = date(2027, 3, 14, in: newYork)
        let store = FakeStore()
        store.events = [
            event("late", at(sunday, 23, 30, in: newYork)),
            // 24 hours after Sunday's midnight is 1 a.m. Monday on this night.
            event("after-midnight", at(date(2027, 3, 15, in: newYork), 0, 30, in: newYork)),
        ]
        let model = await read(store, .nextWeek, today: date(2027, 3, 5, in: newYork), calendar: newYork)
        let days = try XCTUnwrap(model.ahead).days
        XCTAssertEqual(days.first { $0.date == sunday }?.meetings.map(\.event.externalId), ["late"])
        XCTAssertFalse(days.contains { $0.meetings.contains { $0.event.externalId == "after-midnight" } })
    }

    func testABusyFortnightCutsNoDayShort() async throws {
        let store = FakeStore()
        // 112 events over 14 days: far past 50 in all, 8 on each day.
        store.events = (0..<14).flatMap { d in (0..<8).map { i in event("e\(d)-\(i)", at(dec(4 + d), 9 + i)) } }
        let model = await read(store, .nextWeek, today: friday)
        let days = try XCTUnwrap(model.ahead).days
        XCTAssertEqual(days.map(\.date), (7...13).map(dec))
        XCTAssertEqual(days.map(\.meetings.count), Array(repeating: 8, count: 7))
    }

    func testEachMeetingCarriesItsPrepAndLastRecording() async throws {
        let start = at(dec(5), 10)
        let store = FakeStore()
        store.events = [event("b", at(dec(5), 14), "New thing"), event("a", start, "Acme sync", ["Priya Nair"])]
        store.preps["a"] = try prep("a", start)
        store.lasts["Acme sync"] = PhoneLastRecording(meetingId: 7, startUnixMs: at(dec(3), 10))
        let model = await read(store, .tomorrow, today: friday)
        let ahead = try XCTUnwrap(model.ahead)
        XCTAssertEqual(ahead.look, .tomorrow)
        XCTAssertEqual(ahead.today, friday)
        XCTAssertEqual(ahead.days.count, 1)
        let meetings = ahead.days[0].meetings
        XCTAssertEqual(meetings.map(\.event.externalId), ["a", "b"], "soonest first")
        XCTAssertEqual(meetings[0].prep?.eventId, "a")
        XCTAssertEqual(meetings[0].last?.meetingId, 7)
        XCTAssertNil(meetings[1].prep)
        XCTAssertNil(meetings[1].last)
        XCTAssertEqual(store.lastAsked.first, FakeStore.LastAsked(title: "Acme sync", beforeMs: start, attendees: ["Priya Nair"]))
    }

    func testOneMeetingSentByTwoComputersIsOneCardThatKeepsItsPrep() async throws {
        let start = at(dec(5), 10)
        let store = FakeStore()
        store.events = [
            event("mac", start, "Acme sync", rowId: 1),
            event("pc", start + 400, " acme SYNC ", rowId: 2),
            event("again", at(dec(5), 15), "Acme sync", rowId: 3),
        ]
        // Only the older row's computer wrote a readable brief.
        store.preps["pc"] = try prep("pc", start, brief: "{}")
        store.preps["mac"] = try prep("mac", start)
        let model = await read(store, .tomorrow, today: friday)
        let meetings = try XCTUnwrap(model.ahead).days[0].meetings
        XCTAssertEqual(meetings.map(\.event.externalId), ["pc", "again"], "the newest row wins; another hour is another meeting")
        XCTAssertEqual(meetings.first?.prep?.eventId, "mac")
        XCTAssertEqual(Set(meetings.map(\.id)).count, 2)
    }

    func testADayThatTwoComputersSendIsNotCutShortBeforeItsRowsCollapse() async throws {
        let store = FakeStore()
        // 60 meetings on one day, each sent twice: 120 rows.
        store.events = (0..<60).flatMap { i -> [PhoneCalendarEvent] in
            let start = at(dec(5), 8) + Int64(i) * 10 * 60_000
            return [event("mac\(i)", start, "M\(i)", rowId: Int64(i) * 2), event("pc\(i)", start, "M\(i)", rowId: Int64(i) * 2 + 1)]
        }
        let model = await read(store, .tomorrow, today: friday)
        XCTAssertEqual(try XCTUnwrap(model.ahead).days[0].meetings.map(\.event.title), (0..<60).map { "M\($0)" })
    }

    func testNothingIsPublishedUntilTheStoreCanBeRead() async {
        let model = await read(nil, .tomorrow, today: friday)
        XCTAssertNil(model.ahead, "an unread day must not read as an empty one")
    }

    func testAFailedDayPublishesNothingRatherThanAFreeDay() async {
        let store = FakeStore()
        store.events = [event("mon", at(dec(7), 10))]
        store.failingFromMs = ms(dec(5))
        let tomorrow = await read(store, .tomorrow, today: friday)
        XCTAssertNil(tomorrow.ahead, "a failed read must not read as no meetings")
        // One day of seven, after a good read: back to loading, not a week with a hole in it.
        store.failingFromMs = nil
        let model = TodayModel()
        let sync = SyncModel(store: store, credentials: FakeCredentials())
        await model.reloadAhead(sync: sync, look: .nextWeek, today: friday, calendar: utc)
        XCTAssertNotNil(model.ahead)
        store.failingFromMs = ms(dec(9))
        await model.reloadAhead(sync: sync, look: .nextWeek, today: friday, calendar: utc)
        XCTAssertNil(model.ahead)
    }

    func testLeavingTheAppReturnsTheSelectionToToday() throws {
        let model = TodayModel()
        model.look = .nextWeek
        model.aheadPrep = try prep("a", at(dec(7), 10))
        // A system sheet or the notification shade only makes the scene inactive; the app has not been left.
        model.onScenePhase(.inactive)
        model.onScenePhase(.active)
        XCTAssertEqual(model.look, .nextWeek)
        XCTAssertNotNil(model.aheadPrep)
        model.onScenePhase(.background)
        XCTAssertEqual(model.look, .today)
        XCTAssertNil(model.aheadPrep)
    }

    func testTheSelectionStartsOnToday() {
        XCTAssertEqual(TodayModel().look, .today)
    }
}
