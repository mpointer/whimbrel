import XCTest
import WhimbrelUI
@testable import Whimbrel

/// "How is this summary?" answers are kept on this Mac: in local settings, under a key settings sync never sends.
final class NoteFeedbackStoreTests: XCTestCase {
    private var defaults: UserDefaults!
    private var suite: String!

    override func setUp() {
        super.setUp()
        suite = "NoteFeedbackStoreTests.\(UUID().uuidString)"
        defaults = UserDefaults(suiteName: suite)
    }

    override func tearDown() {
        defaults.removePersistentDomain(forName: suite)
        super.tearDown()
    }

    func testAnAnswerIsKeptWithTheMeetingAndTheSummarysModel() throws {
        NoteFeedbackStore.record(
            meetingId: 12, rating: .notGood, summaryModel: "gemma", summaryProvider: "ollama",
            now: Date(timeIntervalSince1970: 100), defaults: defaults)
        let entry = try XCTUnwrap(NoteFeedbackStore.load(defaults).entries.first)
        XCTAssertEqual(entry.meetingId, 12)
        XCTAssertEqual(entry.rating, .notGood)
        XCTAssertEqual(entry.summaryModel, "gemma")
        XCTAssertEqual(entry.summaryProvider, "ollama")
        XCTAssertEqual(entry.atUnixMs, 100_000)
        XCTAssertTrue(NoteFeedbackStore.load(defaults).isSettled(meetingId: 12))
    }

    func testHidingSettlesTheQuestionWithoutAnAnswer() {
        NoteFeedbackStore.hide(meetingId: 5, defaults: defaults)
        let log = NoteFeedbackStore.load(defaults)
        XCTAssertTrue(log.isSettled(meetingId: 5))
        XCTAssertTrue(log.entries.isEmpty)
    }

    func testSettingsSyncNeverSendsTheLog() throws {
        let support = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/Support")
        for file in ["SettingsSyncCoordinator.swift", "SettingsFieldTimestamps.swift"] {
            let text = try String(contentsOf: support.appendingPathComponent(file), encoding: .utf8)
            XCTAssertFalse(text.contains("noteFeedback"), "\(file) must not sync the note feedback log")
            XCTAssertFalse(text.contains("NoteFeedbackStore"), "\(file) must not sync the note feedback log")
        }
    }
}
