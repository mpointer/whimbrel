import Foundation
import SwiftUI
import Testing
@testable import WhimbrelUI

private func card(_ id: String, ms: Int64?, key: String? = nil) -> WFindCard {
    var c = WFindCard(id: id, kind: .seenOnScreen, title: id, timeMs: ms)
    if let key { c.entityKey = key }
    return c
}

private var cal: Calendar {
    var c = Calendar(identifier: .gregorian)
    c.timeZone = TimeZone(identifier: "UTC")!
    c.locale = Locale(identifier: "en_US")
    return c
}

private func ms(_ day: Int, _ hour: Int = 12) -> Int64 {
    Int64(cal.date(from: DateComponents(year: 2026, month: 11, day: day, hour: hour))!.timeIntervalSince1970 * 1000)
}

@Suite struct FindDayTests {
    @Test func daysKeepTheOrderTheyComeAndSplitAtMidnight() {
        let days = WFindDays.group(
            [card("a", ms: ms(13, 17)), card("b", ms: ms(13, 9)), card("c", ms: ms(10, 14))],
            today: "Today", yesterday: "Yesterday", undated: "Gone", now: Date(timeIntervalSince1970: Double(ms(20)) / 1000), calendar: cal)
        #expect(days.map(\.heading) == ["Fri, Nov 13", "Tue, Nov 10"])
        #expect(days[0].cards.map(\.id) == ["a", "b"])
    }

    @Test func todayAndYesterdayUseTheGivenWords() {
        let now = Date(timeIntervalSince1970: Double(ms(20)) / 1000)
        let days = WFindDays.group([card("a", ms: ms(20, 8)), card("b", ms: ms(19, 8))], today: "Today", yesterday: "Yesterday", undated: "Gone", now: now, calendar: cal)
        #expect(days.map(\.heading) == ["Today", "Yesterday"])
    }

    @Test func aCardWithNoTimeGoesLastUnderItsOwnHeading() {
        let days = WFindDays.group([card("gone", ms: nil), card("a", ms: ms(13))], today: "T", yesterday: "Y", undated: "No longer here", now: Date(timeIntervalSince1970: Double(ms(20)) / 1000), calendar: cal)
        #expect(days.map(\.heading) == ["Fri, Nov 13", "No longer here"])
    }

    @Test func theTimeLineShowsTheResultsThenThePersonsMentionsApart() {
        var model = WFindModel()
        model.results = [card("capture-1", ms: ms(12)), card("capture-2", ms: ms(11))]
        model.mentions = [card("capture-3", ms: ms(10))]
        model.mentionsName = "Sam Okafor"
        let now = Date(timeIntervalSince1970: Double(ms(20)) / 1000)
        let rows = WFindTimeline.rows(model: model, strings: .english, today: "Today", yesterday: "Yesterday", now: now, calendar: cal)
        #expect(rows.flatMap(\.cards).map(\.id) == ["capture-1", "capture-2", "capture-3"])
        #expect(rows.contains { if case .section(let id, _, _) = $0 { return id == "mentions" } else { return false } })
        // Best matches first: the results are cards of their own, not grouped under days.
        model.order = .bestFirst
        let flat = WFindTimeline.rows(model: model, strings: .english, today: "Today", yesterday: "Yesterday", now: now, calendar: cal)
        #expect(flat.prefix(2).allSatisfy { if case .card = $0 { return true } else { return false } })
    }
}

@Suite struct StreamEndTests {
    private func end(_ phase: WAskStreamEnd.Phase, output: Bool = false, c402: Bool = false, unreadable: Bool = false, local: Bool = false) -> WAskStreamEnd {
        WAskStreamEnd.decide(phase: phase, hadOutput: output, isWhimbrelAI402: c402, exclusionUnreadable: unreadable, requireLocal: local)
    }

    @Test func aCompletedStreamIsFinalized() { #expect(end(.completed) == .finalize) }
    @Test func stoppingRestoresTheQuestion() { #expect(end(.cancelled) == .discardAndRestoreQuestion) }
    @Test func aWhimbrelAICreditFailureSaysSoWithoutRetrying() { #expect(end(.failed, c402: true) == .failWith(.creditExhausted)) }
    @Test func anUnreadableExclusionSettingIsNotRetried() { #expect(end(.failed, unreadable: true) == .failWith(.exclusionUnreadable)) }
    @Test func failureAfterOutputIsShownNotRetried() { #expect(end(.failed, output: true) == .failWith(.providerFailure)) }
    @Test func failureWithNoOutputFallsBackAndKeepsTheLocalPromise() {
        #expect(end(.failed, local: true) == .fallBackToBlocking(requireLocal: true))
        #expect(end(.failed, local: false) == .fallBackToBlocking(requireLocal: false))
    }

    @Test func aLocalPromiseNeverStreamsToAHostedRoute() {
        #expect(!WAskStreamEnd.mayStream(promisesLocal: true, streamIsOnDevice: false, hasStreamRoute: true))
        #expect(WAskStreamEnd.mayStream(promisesLocal: true, streamIsOnDevice: true, hasStreamRoute: true))
        #expect(WAskStreamEnd.mayStream(promisesLocal: false, streamIsOnDevice: false, hasStreamRoute: true))
        #expect(!WAskStreamEnd.mayStream(promisesLocal: false, streamIsOnDevice: true, hasStreamRoute: false))
    }
}

@Suite struct UnreadableCardTests {
    private func gone(_ id: String) -> WFindCard { WFindCard(id: id, kind: .seenOnScreen, title: "", isGone: true) }
    private func unreadable(_ id: String) -> WFindCard { WFindCard(id: id, kind: .seenOnScreen, title: "", isUnreadable: true) }

    @Test func anUnreadableSourceIsNotListedUnderNoLongerOnThisDevice() {
        let days = WFindDays.group(
            [card("a", ms: ms(13)), gone("g"), unreadable("u")], today: "Today", yesterday: "Yesterday", undated: "No longer on this device",
            unreadable: "Could not read just now", now: Date(timeIntervalSince1970: Double(ms(20)) / 1000), calendar: cal)
        #expect(days.map(\.heading).suffix(2) == ["No longer on this device", "Could not read just now"])
        #expect(days.last?.cards.map(\.id) == ["u"])
        #expect(days[days.count - 2].cards.map(\.id) == ["g"])
    }

    @Test func withoutAnUnreadableHeadingTheOldGroupingHolds() {
        let days = WFindDays.group([gone("g"), unreadable("u")], today: "T", yesterday: "Y", undated: "Gone", now: Date(), calendar: cal)
        #expect(days.count == 1 && days[0].cards.count == 2)
    }
}

@Suite struct FlowLayoutProposalTests {
    @Test func aChildThatFitsKeepsItsIdealSize() {
        #expect(WFlowLayout.proposal(idealWidth: 100, container: 300).width == nil)
        #expect(WFlowLayout.proposal(idealWidth: 300, container: 300).width == nil)
        #expect(WFlowLayout.proposal(idealWidth: 100, container: nil).width == nil)
        #expect(WFlowLayout.proposal(idealWidth: 100, container: .infinity).width == nil)
        #expect(WFlowLayout.proposal(idealWidth: 100, container: 0).width == nil)
    }

    @Test func aChildWiderThanTheContainerIsProposedTheContainersWidth() {
        #expect(WFlowLayout.proposal(idealWidth: 900, container: 300).width == 300)
    }
}

struct FindDefaultOrderTests {
    @Test func aQuestionOpensOnBestMatchesFirst() {
        #expect(WFindOrder.default(for: "Where is the kite festival?") == .bestFirst)
        #expect(WFindOrder.default(for: "who owns the budget") == .bestFirst)
        #expect(WFindOrder.default(for: "budget approved?") == .bestFirst)
        #expect(WFindOrder.default(for: "¿Dónde es el festival") == .bestFirst)
        #expect(WFindOrder.default(for: "Wann ist das Treffen") == .bestFirst)
    }

    @Test func plainWordsOpenByDay() {
        #expect(WFindOrder.default(for: "kite festival") == .byDay)
        #expect(WFindOrder.default(for: "whoever") == .byDay)
        #expect(WFindOrder.default(for: "  ") == .byDay)
    }
}
