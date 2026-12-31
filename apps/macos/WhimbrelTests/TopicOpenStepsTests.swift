import XCTest
@testable import Whimbrel

/// "To review" on the topic page (issue 1403): which open steps sit in which list. Made-up steps only.
final class TopicOpenStepsTests: XCTestCase {
    private static func step(_ key: String, direction: String, counted: Bool, dueState: String = "none", confirmed: Bool = false,
                             dueDate: String? = nil) -> String {
        let due = dueDate.map { "\"\($0)\"" } ?? "null"
        return """
        {"key": "\(key)", "text": "\(key)", "direction": "\(direction)", "source_kind": "episode", "source_title": "Acme notes",
         "from_screen": true, "open": null, "asked_at_unix_ms": 1800000000000, "due_date": \(due), "status": "open",
         "confirmed": \(confirmed), "note": null, "closed_by": null, "updated_at_unix_ms": 1800000000000,
         "counted": \(counted), "due_state": "\(dueState)"}
        """
    }

    private static func page(youOwe: [String], owedToYou: [String]) throws -> TopicPage {
        let json = """
        {"topic": {"topic_id": 7, "key": "acme co", "name": "Acme Co"}, "kind": "customer", "role": {"text": "", "edited": false},
         "lead": null, "next_meeting": null, "you_owe": [\(youOwe.joined(separator: ","))],
         "owed_to_you": [\(owedToYou.joined(separator: ","))], "done": [], "older": [], "recent": [], "recent_total": 0}
        """
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(TopicPage.self, from: Data(json.utf8))
    }

    private func madeUpPage() throws -> TopicPage {
        try Self.page(
            youOwe: [
                Self.step("send plan", direction: "mine", counted: true, dueState: "overdue", confirmed: true, dueDate: "2027-01-08"),
                Self.step("book room", direction: "mine", counted: true, dueState: "check", dueDate: "2027-01-10"),
                Self.step("maybe call dana", direction: "mine", counted: false),
            ],
            owedToYou: [
                Self.step("review draft", direction: "theirs", counted: true, dueState: "due_soon", dueDate: "2027-01-14"),
                Self.step("review the draft", direction: "theirs", counted: false),
            ])
    }

    func testTheCoreFieldsDecode() throws {
        let page = try madeUpPage()
        XCTAssertEqual(page.youOwe.map(\.counted), [true, true, false])
        XCTAssertEqual(page.youOwe.map(\.dueState), ["overdue", "check", "none"])
        XCTAssertEqual(page.youOwe.map(\.isCheckDate), [false, true, false])
    }

    func testWithTheSwitchOffThePageIsAsBefore() throws {
        let page = try madeUpPage()
        let open = TopicOpenSteps(page: page, enabled: false)
        XCTAssertEqual(open.youOwe.map(\.key), ["send plan", "book room", "maybe call dana"])
        XCTAssertEqual(open.owedToYou.map(\.key), ["review draft", "review the draft"])
        XCTAssertTrue(open.toReview.isEmpty)
    }

    func testWithTheSwitchOnOnlyCountedStepsStayInTheirLists() throws {
        let page = try madeUpPage()
        let open = TopicOpenSteps(page: page, enabled: true)
        XCTAssertEqual(open.youOwe.map(\.key), ["send plan", "book room"])
        XCTAssertEqual(open.owedToYou.map(\.key), ["review draft"])
        // Yours first, then theirs, each in the core's order.
        XCTAssertEqual(open.toReview.map(\.key), ["maybe call dana", "review the draft"])
    }

    func testEveryOpenStepIsInExactlyOneList() throws {
        let page = try madeUpPage()
        let open = TopicOpenSteps(page: page, enabled: true)
        let shown = (open.youOwe + open.owedToYou + open.toReview).map(\.key).sorted()
        XCTAssertEqual(shown, (page.youOwe + page.owedToYou).map(\.key).sorted())
    }

    /// Confirm, a new date, done and dismiss all change what the core sends: the page only follows `counted`.
    func testAConfirmedStepMovesUp() throws {
        let before = try Self.page(youOwe: [Self.step("maybe call dana", direction: "mine", counted: false)], owedToYou: [])
        XCTAssertEqual(TopicOpenSteps(page: before, enabled: true).toReview.map(\.key), ["maybe call dana"])
        let after = try Self.page(youOwe: [Self.step("maybe call dana", direction: "mine", counted: true, confirmed: true)], owedToYou: [])
        let open = TopicOpenSteps(page: after, enabled: true)
        XCTAssertEqual(open.youOwe.map(\.key), ["maybe call dana"])
        XCTAssertTrue(open.toReview.isEmpty)
    }
}
