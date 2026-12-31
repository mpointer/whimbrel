import XCTest
@testable import Whimbrel

final class ActiveMeetingViewTests: XCTestCase {

    @MainActor
    func testFlushSavesPendingTextImmediately() {
        var saved: [String] = []
        let controller = ActiveNoteAutosaveController(debounceSeconds: 60) { text, _ in saved.append(text); return true }
        controller.noteText = "a"
        controller.noteText = "ab"
        controller.flush()
        XCTAssertEqual(saved, ["ab"])
        controller.flush()
        XCTAssertEqual(saved, ["ab"], "nothing pending, nothing saved")
    }

    /// #1562: ending or quitting must not lose what was typed inside the debounce.
    @MainActor
    func testAFlushRequestSavesPendingTextBeforeReturning() {
        var saved: [String] = []
        let controller = ActiveNoteAutosaveController(debounceSeconds: 60) { text, _ in saved.append(text); return true }
        controller.noteText = "typed just before quitting"
        NotificationCenter.default.post(name: ActiveNoteAutosaveController.flushRequest, object: nil)
        XCTAssertEqual(saved, ["typed just before quitting"])
    }

    /// #1562: Library's card must not go back to notes held only in memory.
    func testLibraryNotesUseTheAutosavedDraft() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/UI/Redesign/LibraryRedesign.swift")
        let source = try String(contentsOf: url, encoding: .utf8)
        XCTAssertFalse(source.contains("appState.meetingNotes"))
        XCTAssertTrue(source.contains("store.savePersonalNotes(meetingId: meetingId"))
    }

    @MainActor
    func testSeedingDoesNotSave() {
        var saved: [String] = []
        let controller = ActiveNoteAutosaveController(debounceSeconds: 0) { text, _ in saved.append(text); return true }
        controller.seed("draft")
        controller.flush()
        XCTAssertEqual(controller.noteText, "draft")
        XCTAssertEqual(controller.saveState, .idle)
        XCTAssertTrue(saved.isEmpty)
    }
    @MainActor
    func testAutosaveControllerReportsSavingThenSaved() {
        let expectation = expectation(description: "save called")
        var savedText: String?
        let controller = ActiveNoteAutosaveController(debounceSeconds: 0) { text, _ in
            savedText = text
            expectation.fulfill()
            return true
        }

        controller.noteText = "Discussed roadmap"

        wait(for: [expectation], timeout: 2)
        XCTAssertEqual(savedText, "Discussed roadmap")
        XCTAssertEqual(controller.saveState, .saved)
    }

    @MainActor
    func testAutosaveControllerReportsErrorOnFailedWrite() {
        let expectation = expectation(description: "save called")
        let controller = ActiveNoteAutosaveController(debounceSeconds: 0) { _, _ in
            expectation.fulfill()
            return false
        }

        controller.noteText = "Some note"

        wait(for: [expectation], timeout: 2)
        XCTAssertEqual(controller.saveState, .error)
    }
}
