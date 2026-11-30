import Foundation
import Testing
@testable import WhimbrelUI

@Suite struct AskRulesTests {
    // MARK: The title of a conversation kept on this computer

    @Test func theTitleIsAskedAsRoutedUnlessTheAnswerWasKeptLocal() {
        #expect(WAskTitleRoute.decide(keepLocal: false, localModelAvailable: false) == .normal)
        #expect(WAskTitleRoute.decide(keepLocal: false, localModelAvailable: true) == .normal)
    }

    /// A title kept on this computer, or skipped, is made with no hosted key and no Whimbrel sign-in: none is even read.
    @Test func onlyTheAccountsOwnTitleRouteReadsCredentials() {
        #expect(WAskTitleRoute.normal.readsCredentials)
        #expect(!WAskTitleRoute.localOnly.readsCredentials)
        #expect(!WAskTitleRoute.skip.readsCredentials)
        #expect(!WAskTitleRoute.decide(keepLocal: true, localModelAvailable: true).readsCredentials)
        #expect(!WAskTitleRoute.decide(keepLocal: true, localModelAvailable: false).readsCredentials)
    }

    @Test func aLocalAnswersTitleStaysLocalOrIsSkipped() {
        #expect(WAskTitleRoute.decide(keepLocal: true, localModelAvailable: true) == .localOnly)
        #expect(WAskTitleRoute.decide(keepLocal: true, localModelAvailable: false) == .skip)
    }

    // MARK: Stop

    @Test func stopWorksWhileTheAnswerIsPreparedOrStreams() {
        #expect(WAskStop.mayStop(.preparing))
        #expect(WAskStop.mayStop(.streaming))
    }

    @Test func aFinishedAnswerBeingSavedCannotBeStopped() {
        // The stream is over and core has the answer: Stop then would drop a finished answer.
        #expect(!WAskStop.mayStop(.finalizing))
        // The blocking call has no Stop, as before.
        #expect(!WAskStop.mayStop(.blocking))
    }

    // MARK: Starting a question

    @Test func aQuestionStartsOnlyWithWordsAndWhenFree() {
        #expect(WAskStart.question("  What did Sam say?\n", busy: false) == "What did Sam say?")
        #expect(WAskStart.question("   \n ", busy: false) == nil)
        #expect(WAskStart.question("", busy: false) == nil)
        #expect(WAskStart.question("Hello", busy: true) == nil)
    }

    // MARK: The filters a Find conversation keeps

    private var utc: Calendar {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "UTC")!
        return c
    }

    @Test func datesAndAppsAreKeptAsAskedAndAPersonNever() {
        let now = Date(timeIntervalSince1970: 1_763_726_400) // 2025-11-21 12:00 UTC
        let saved = WSavedFindFilter(WHomeFilter(appId: "com.tinyspeck.slackmacgap", dates: .today, person: "Sam Okafor"), now: now, calendar: utc)
        let day = WHomeDateRange.today.bounds(now: now, calendar: utc)
        #expect(saved.startUnixMs == Int64(day.start.timeIntervalSince1970 * 1000))
        #expect(saved.endUnixMs == Int64(day.end.timeIntervalSince1970 * 1000))
        #expect(saved.appBundleId == "com.tinyspeck.slackmacgap")
        #expect(saved.peopleLeftOut)
        // Reopened: the same app and the same days (as asked, not "today" again), and no person.
        let back = saved.homeFilter(title: "Nov 21")
        #expect(back == WHomeFilter(appId: "com.tinyspeck.slackmacgap", dates: .exact(start: day.start, end: day.end, title: "Nov 21")))
    }

    @Test func noFiltersKeepNothing() {
        let saved = WSavedFindFilter(WHomeFilter(), now: Date(), calendar: utc)
        #expect(saved.isEmpty)
        #expect(saved.homeFilter(title: "x") == WHomeFilter())
        // A People filter alone keeps only that it was left out.
        let person = WSavedFindFilter(WHomeFilter(person: "Sam"), now: Date(), calendar: utc)
        #expect(!person.isEmpty)
        #expect(person.peopleLeftOut)
        #expect(person.homeFilter(title: "x") == WHomeFilter())
    }

    @Test func aRangeWithOneSideMissingIsNotADateFilter() {
        let saved = WSavedFindFilter(startUnixMs: 1000, endUnixMs: nil, appBundleId: nil, peopleLeftOut: false)
        #expect(saved.homeFilter(title: "x").dates == nil)
    }
}
