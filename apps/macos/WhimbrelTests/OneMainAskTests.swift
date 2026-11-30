import XCTest
import WhimbrelUI
@testable import Whimbrel

/// P1 item 4, one main Ask: every question opens in Conversations, with the chips that were showing; the section's top greets
/// without a name and offers core's starter prompts.
final class OneMainAskTests: XCTestCase {
    func testADraftAboutEverythingKeepsTheChipsAndATopicDoesNot() {
        let chips = WHomeFilter(appId: "com.microsoft.Excel", dates: .lastSevenDays, person: "Sam Okafor")
        let everything = AppState.ConversationDraft.make(scope: .everything, question: "  What changed?  ", filter: chips)
        XCTAssertEqual(everything.question, "What changed?")
        XCTAssertEqual(everything.filter, chips)
        XCTAssertNil(AppState.ConversationDraft.make(scope: .topic(7), question: "x", filter: chips).filter)
        XCTAssertNil(AppState.ConversationDraft.make(scope: .everything, question: "x", filter: WHomeFilter()).filter, "no chip, no filter")
        XCTAssertNil(AppState.ConversationDraft.make(scope: .everything, question: "   ", filter: nil).question)
    }

    func testTheFirstQuestionObeysAllChipsAndTheConversationKeepsDatesAndApps() {
        let sent = FindAdapter.coreFilter(WHomeFilter(appId: "com.microsoft.Excel", dates: .lastSevenDays, person: "Sam Okafor"))
        XCTAssertEqual(sent.person?.name, "Sam Okafor")
        let kept = FindAdapter.savedFindFilter(sent)
        XCTAssertEqual(kept.appBundleId, "com.microsoft.Excel")
        XCTAssertNotNil(kept.startUnixMs)
        XCTAssertTrue(kept.peopleLeftOut, "a person is never kept, and the page says so")
    }

    func testTheGreetingFollowsTheClockAndNamesNoOne() {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = TimeZone(identifier: "UTC")!
        func at(_ hour: Int) -> Date { calendar.date(from: DateComponents(year: 2026, month: 11, day: 18, hour: hour))! }
        XCTAssertEqual(ConversationsListRedesign.greeting(at(9), calendar: calendar), "Good morning")
        XCTAssertEqual(ConversationsListRedesign.greeting(at(14), calendar: calendar), "Good afternoon")
        XCTAssertEqual(ConversationsListRedesign.greeting(at(21), calendar: calendar), "Good evening")
        XCTAssertEqual(ConversationsListRedesign.greeting(at(2), calendar: calendar), "Good evening")
    }

    func testEveryTabAsksInConversations() {
        // The shell turns .library into a new conversation about everything too; no tab sends a question to Find any more.
        for tab in WhimbrelTab.visibleTabs {
            switch tab.askTarget(topicId: nil) {
            case .today, .library, .conversation: break
            }
        }
        let shell = try! String(contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/UI/WhimbrelShellView.swift"), encoding: .utf8)
        XCTAssertFalse(shell.contains("findBridge.askRequest += 1"), "Command Return on Library no longer asks on the Find page")
        XCTAssertFalse(shell.contains("askOnToday"), "Today no longer answers in place")
        let find = try! String(contentsOf: URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/UI/Redesign/FindRedesign.swift"), encoding: .utf8)
        XCTAssertFalse(find.contains("askRequest"), "the Find page has no Ask of its own")
    }
}
