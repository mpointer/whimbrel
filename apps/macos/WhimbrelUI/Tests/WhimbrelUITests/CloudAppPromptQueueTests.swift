import Testing
@testable import WhimbrelUI

/// The open Allow prompt follows the server's others_pending.
@MainActor
@Suite struct CloudAppPromptQueueTests {
    private func request(_ id: String, others: Bool = false) -> CloudAppPromptRequest {
        CloudAppPromptRequest(id: id, clientName: "Claude", redirectHost: "claude.ai", knownHost: true, othersPending: others)
    }

    @Test func testOpenPromptGainsTheOthersPendingWarning() {
        var queue = CloudAppPromptQueue()
        #expect(queue.next([request("1")]) == .present(request("1")))
        #expect(queue.next([request("1")]) == .none)
        // A second request arrives while the first prompt is open: the server flips others_pending on the first.
        let action = queue.next([request("1", others: true), request("2", others: true)])
        #expect(action == .update(request("1", others: true)))
        guard case .update(let shown) = action else { return }
        let model = CloudAppApprovalModel(
            id: shown.id, clientName: shown.clientName, redirectHost: shown.redirectHost, knownHost: shown.knownHost,
            othersPending: shown.othersPending)
        #expect(model.othersPendingWarning == CloudAppApprovalLabels().othersPending)
    }

    @Test func testAnsweredPromptMovesToTheNextAndClosesWhenEmpty() {
        var queue = CloudAppPromptQueue()
        _ = queue.next([request("1", others: true), request("2", others: true)])
        queue.answer("1")
        // A poll already on its way may still list the answered one.
        #expect(queue.next([request("1", others: true), request("2", others: true)]) == .present(request("2", others: true)))
        #expect(queue.shown?.id == "2")
        #expect(queue.next([]) == .close)
        #expect(queue.next([]) == .none)
    }

    @Test func testTooManyTriesHoldsThePromptUntilDismissed() {
        var queue = CloudAppPromptQueue()
        #expect(queue.next([request("1", others: true), request("2", others: true)]) == .present(request("1", others: true)))
        // The third wrong code: the server denies 1 and stops listing it. The prompt keeps its message on screen.
        queue.hold("1")
        #expect(queue.held == "1")
        #expect(queue.next([request("2")]) == .none)
        #expect(queue.next([]) == .none)
        #expect(queue.shown?.id == "1")
        // The user dismisses it (Deny, Escape or closing): the next request comes up.
        queue.answer("1")
        #expect(queue.held == nil)
        #expect(queue.next([request("2")]) == .present(request("2")))
    }

    @Test func testAPollDuringAnAllowCannotCloseThePrompt() {
        var queue = CloudAppPromptQueue()
        #expect(queue.next([request("1"), request("2")]) == .present(request("1")))
        queue.startChecking("1")
        // The server denied 1 on the third wrong code, and a poll lands before the decide answer is read.
        #expect(queue.next([request("2")]) == .none)
        #expect(queue.shown?.id == "1")
        queue.doneChecking("1")
        queue.hold("1")
        #expect(queue.next([request("2")]) == .none, "held until dismissed")
        // A wrong code: the request is still listed and the prompt stays as it is.
        var other = CloudAppPromptQueue()
        _ = other.next([request("1")])
        other.startChecking("1")
        other.doneChecking("1")
        #expect(other.next([request("1")]) == .none)
        #expect(other.next([]) == .close, "after the answer, polls count again")
    }

    @Test func testAStaleAnswerDoesNotEndAnotherCheck() {
        var queue = CloudAppPromptQueue()
        _ = queue.next([request("1"), request("2")])
        queue.startChecking("2")
        queue.doneChecking("1")
        #expect(queue.checking == "2", "an answer for 1 leaves 2's check in flight")
        #expect(queue.next([request("1")]) == .none)
        queue.doneChecking("2")
        #expect(queue.checking == nil)
    }

    @Test func testResetForgetsHeldAndInFlightPrompts() {
        var queue = CloudAppPromptQueue()
        _ = queue.next([request("1"), request("2")])
        queue.hold("1")
        queue.reset()
        #expect(queue.shown == nil && queue.held == nil && queue.checking == nil)
        // Turned back on: the same requests come up again from scratch.
        #expect(queue.next([request("1")]) == .present(request("1")))
        queue.startChecking("1")
        queue.reset()
        #expect(queue.checking == nil)
        #expect(queue.next([]) == .none)
    }
}
