import Foundation
import Testing
@testable import WhimbrelUI

/// Today is never a blank card (P1 item 5): Coming up, then Recent by day, with Ask pinned at the foot.
@Suite struct HomeComingUpRecentTests {
    @Test func theThreadListNamesTodayThenTheFirstDaysOfRecent() {
        var m = WHomeModel()
        let days = (0..<8).map { i in
            WHomeRow(id: "held-\(i)", title: "Meeting \(i)", heading: "Day \(i)", anchor: "day-\(i)")
        }
        m.sections = [WHomeSection(kind: .recent, title: "Recent", rows: days + [WHomeRow(id: "held-x", title: "Same day, no heading")])]
        let ids = m.thread(todayTitle: "Today", nowTime: "9:52 AM").map(\.id)
        #expect(ids.first == "today")
        #expect(Array(ids.dropFirst()) == (0..<WHomeModel.threadDays).map { "day-\($0)" })
    }

    @Test func aRowWithoutAHeadingIsNotAThreadEntry() {
        var m = WHomeModel()
        m.sections = [WHomeSection(kind: .recent, title: "Recent", rows: [WHomeRow(id: "held-1", title: "A", anchor: "day-1")])]
        #expect(m.thread(todayTitle: "Today", nowTime: "").map(\.id) == ["today"])
    }

    @MainActor @Test func comingUpLeadsAndRecentIsLastInTheGallerySample() {
        let kinds = WHomeGallery.sections().map(\.kind)
        #expect(kinds.first == .week)
        #expect(kinds.last == .recent)
    }

    @MainActor @Test func homeHasTheAskBarPinnedInTheSample() {
        #expect(WHomeGallery.model().pinnedAsk == .available(placeholder: "Ask anything about your meetings"))
        #expect(WHomeModel().pinnedAsk == nil, "no bar unless the app asks for one")
    }
}
