import XCTest
@testable import WhimbrelUI

final class RoutineRunDetailTests: XCTestCase {
    func testTheDailyBriefReadsItsSummaryLoopsAndEvents() {
        let json = #"{"digest_summary":"A long day.\nTwo calls.","open_loops":["Send the deck"," ",""],"today_events":[{"id":"e1","title":"Standup","start_unix_ms":1764590400000},{"title":"No start"}]}"#
        let detail = WRoutineRunDetail.from(outputJson: json)
        XCTAssertEqual(detail, WRoutineRunDetail(text: "A long day.\nTwo calls.", openLoops: ["Send the deck"],
                                                 events: [.init(title: "Standup", startUnixMs: 1_764_590_400_000)]))
    }

    func testARecapAndACustomRoutineRead() {
        XCTAssertEqual(WRoutineRunDetail.from(outputJson: #"{"summary":"Done.","open_loops":["Reply to Ana"],"token_usage":{}}"#),
                       WRoutineRunDetail(text: "Done.", openLoops: ["Reply to Ana"]))
        XCTAssertEqual(WRoutineRunDetail.from(outputJson: #"{"result":"Promises: none.","sources":["meetings"]}"#),
                       WRoutineRunDetail(text: "Promises: none."))
    }

    func testOtherShapesHaveNoDetail() {
        XCTAssertNil(WRoutineRunDetail.from(outputJson: #"{"threads":[]}"#))
        XCTAssertNil(WRoutineRunDetail.from(outputJson: "{}"))
        XCTAssertNil(WRoutineRunDetail.from(outputJson: "not json"))
    }

    func testADetailAddsOnlyWhenItSaysMoreThanTheSummaryLine() {
        XCTAssertFalse(WRoutineRunDetail(text: "Done.").addsTo(summaryLine: "Done."))
        XCTAssertTrue(WRoutineRunDetail(text: "Done. And more.").addsTo(summaryLine: "Done."))
        XCTAssertTrue(WRoutineRunDetail(text: "Done.", openLoops: ["x"]).addsTo(summaryLine: "Done."))
    }
}
