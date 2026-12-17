import AppKit
import Foundation
import SwiftUI
import Testing
@testable import WhimbrelUI

/// The Allow prompt takes the code the browser shows (task 13d, security review B-1): the app never shows a code, Allow
/// needs six digits, and the server's answer to a wrong code is shown in the prompt.
@MainActor
@Suite struct CloudAppCodeEntryTests {
    private func model(others: Bool = false) -> CloudAppApprovalModel {
        CloudAppApprovalModel(id: "1", clientName: "Claude", redirectHost: "claude.ai", knownHost: true, othersPending: others)
    }

    private func renders(_ view: some View) -> Bool {
        let host = NSHostingView(rootView: view.frame(width: 640).environment(\.wStrings, .english))
        host.layout()
        return host.fittingSize.height > 0
    }

    @Test func testAllowIsOffUntilSixDigitsAreTyped() {
        let state = CloudAppApprovalState(model: model())
        #expect(!state.canAllow)
        #expect(state.allowClicked() == nil)
        for partial in ["1", "12345", "123 45", "12345a", "1234567", "abcdef", "١٢٣٤٥٦"] {
            state.code = partial
            #expect(!state.canAllow, "\(partial)")
        }
        state.code = "123456"
        #expect(state.canAllow)
        #expect(state.allowClicked() == .allow(code: "123456"))
        // While the answer is on its way, Allow is off.
        #expect(!state.canAllow)
        #expect(state.allowClicked() == nil)
    }

    @Test func testTheSpaceIsOptional() {
        #expect(CloudAppApprovalModel.typedCode("123 456") == "123456")
        #expect(CloudAppApprovalModel.typedCode("123456") == "123456")
        #expect(CloudAppApprovalModel.typedCode(" 123 456 ") == "123456")
        #expect(CloudAppApprovalModel.typedCode("123\u{00A0}456") == "123456")
        #expect(CloudAppApprovalModel.typedCode("123-456") == nil)
        let state = CloudAppApprovalState(model: model())
        state.code = "123 456"
        #expect(state.allowClicked() == .allow(code: "123456"))
    }

    @Test func testWrongCodeShowsTheMessageAndAllowsAnotherTry() {
        let state = CloudAppApprovalState(model: model())
        state.code = "111 111"
        _ = state.allowClicked()
        #expect(state.apply(.wrongCode(attemptsLeft: 2)) == false, "the prompt stays open")
        #expect(state.feedback == .wrongCode)
        #expect(state.code.isEmpty, "the field is cleared for the next try")
        #expect(state.model.feedbackLine(state.feedback) == "That code doesn't match. Check your browser and try again.")
        state.code = "222222"
        #expect(state.canAllow)
        #expect(renders(CloudAppApprovalView(state: state, onDecide: { _ in })))
    }

    @Test func testTooManyTriesShowsTheMessageAndOnlyDenyRemains() {
        let state = CloudAppApprovalState(model: model())
        state.code = "111111"
        _ = state.allowClicked()
        #expect(state.apply(.tooManyTries) == false, "the prompt stays open so the message can be read")
        #expect(state.isFinished)
        #expect(state.model.feedbackLine(state.feedback)
            == "Too many wrong codes, so Whimbrel denied this request. Start again in the cloud app.")
        state.code = "123456"
        #expect(!state.canAllow)
        #expect(state.allowClicked() == nil)
        #expect(renders(CloudAppApprovalView(state: state, onDecide: { _ in })))
    }

    @Test func testAnAnswerThatEndsTheRequestClosesThePrompt() {
        for result: CloudAppDecideResult in [.allowed, .denied, .gone] {
            let state = CloudAppApprovalState(model: model())
            #expect(state.apply(result), "\(result)")
        }
        let state = CloudAppApprovalState(model: model())
        state.code = "123456"
        _ = state.allowClicked()
        #expect(state.apply(.failed) == false)
        #expect(state.canAllow, "a failed send can be tried again")
    }

    @Test func testAFailedSendShowsTheMessageAndKeepsTheCode() {
        let state = CloudAppApprovalState(model: model())
        state.code = "123 456"
        _ = state.allowClicked()
        #expect(state.apply(.failed) == false, "the prompt stays open")
        #expect(state.feedback == .sendFailed)
        #expect(state.model.feedbackLine(state.feedback) == "Whimbrel couldn't send your answer. Try again.")
        #expect(state.code == "123 456", "the typed code is kept for the retry")
        #expect(state.returnPressed() == .allow(code: "123456"), "Return tries again")
        #expect(renders(CloudAppApprovalView(state: state, onDecide: { _ in })))
    }

    @Test func testReturnAllowsWithSixDigitsAndOtherwiseDoesNothing() {
        let state = CloudAppApprovalState(model: model())
        for partial in ["", "1", "12345", "123 45"] {
            state.code = partial
            #expect(state.returnPressed() == nil, "Return with \"\(partial)\" does nothing, never Deny")
        }
        state.code = "123 456"
        #expect(state.returnPressed() == .allow(code: "123456"))
        // A second Return (the field's submit and the default button for one key press) sends nothing more.
        #expect(state.returnPressed() == nil)
        // After too many tries, Return does nothing either.
        let finished = CloudAppApprovalState(model: model())
        finished.code = "111111"
        _ = finished.allowClicked()
        finished.apply(.tooManyTries)
        finished.code = "123456"
        #expect(finished.returnPressed() == nil)
    }

    @Test func testEscapeAndDenyDenyWithoutACode() {
        let state = CloudAppApprovalState(model: model())
        #expect(state.model.cancelDecision == .deny)
        var decided: [CloudAppDecision] = []
        let view = CloudAppApprovalView(state: state, onDecide: { decided.append($0) })
        view.onDecide(state.model.cancelDecision)
        #expect(decided == [.deny])
        #expect(renders(view))
    }

    /// Key handling can't be driven without a window and a keyboard, so the wiring is checked in the source: Allow is the
    /// default button (Return) and disabled until six digits, Deny is the cancel button (Escape), and Deny is not default.
    @Test func testTheKeysAreWiredReturnToAllowEscapeToDeny() throws {
        let tests = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        let source = try String(contentsOf: tests.appendingPathComponent("../../Sources/WhimbrelUI/Settings/CloudAppApprovalView.swift"), encoding: .utf8)
        let deny = try #require(source.range(of: "WButton(model.labels.deny"))
        let allow = try #require(source.range(of: "WButton(model.labels.allow"))
        let denyBlock = String(source[deny.lowerBound..<allow.lowerBound])
        let allowBlock = String(source[allow.lowerBound...].prefix(400))
        #expect(denyBlock.contains(".keyboardShortcut(.cancelAction)"))
        #expect(!denyBlock.contains(".defaultAction"))
        #expect(allowBlock.contains(".disabled(!state.canAllow)"))
        #expect(allowBlock.contains(".keyboardShortcut(.defaultAction)"))
        #expect(source.contains("onSubmit: submit"))
        #expect(source.contains(".onExitCommand { onDecide(model.cancelDecision) }"))
    }

    @Test func testThePromptAsksForTheCodeAndNeverShowsOne() {
        let labels = CloudAppApprovalLabels()
        #expect(labels.codeLabel == "Type the code your browser shows")
        #expect(labels.codeHelp == "If your browser isn't showing a code, you didn't start this. Click Deny.")
        #expect(labels.othersPending == "Another app is also waiting. Type the code from your own browser.")
        let m = model(others: true)
        let lines = [m.title, m.body, m.hostLine, m.othersPendingWarning ?? ""]
        #expect(!lines.contains { $0.contains("Check that your browser shows") })
        #expect(!lines.contains { $0.contains { $0.isNumber } }, "no code is drawn")
    }

    /// The literal bodies core/mcp-server's admin tests assert.
    @Test func testTheServersAnswersAreRead() {
        func result(_ json: String) -> CloudAppDecideResult { CloudAppDecideResult.from(body: Data(json.utf8)) }
        #expect(result(#"{"result":"allowed","open_until_unix":null,"pending":[]}"#) == .allowed)
        #expect(result(#"{"result":"denied","open_until_unix":1765900000,"pending":[]}"#) == .denied)
        #expect(result(#"{"error":"that code doesn't match this sign-in request","result":"wrong_code","attempts_left":2}"#)
            == .wrongCode(attemptsLeft: 2))
        #expect(result(#"{"error":"too many wrong codes, so the sign-in request was denied","result":"too_many_tries"}"#) == .tooManyTries)
        for gone in ["expired", "answered", "unknown", "client_gone"] {
            #expect(result(#"{"error":"x","result":"\#(gone)"}"#) == .gone, "\(gone)")
        }
        #expect(result(#"{"error":"x","result":"failed"}"#) == .failed)
        #expect(result(#"{"error":"the admin secret is required"}"#) == .failed)
        #expect(result("not json") == .failed)
    }
}
