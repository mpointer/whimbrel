import Foundation

// Which cloud app request the Allow prompt shows. The server recomputes others_pending on every poll, so the open
// prompt is updated whenever any shown field changes, not only when the request changes. After too many wrong codes the
// server denies the request and stops listing it; the prompt is held open with that message until the user dismisses it.

/// The fields of a pending request that the prompt shows. There is no code: the user types it from the browser.
public struct CloudAppPromptRequest: Equatable, Sendable {
    public var id: String
    public var clientName: String
    public var redirectHost: String
    public var knownHost: Bool
    public var othersPending: Bool
    public init(id: String, clientName: String, redirectHost: String, knownHost: Bool, othersPending: Bool) {
        self.id = id; self.clientName = clientName; self.redirectHost = redirectHost
        self.knownHost = knownHost; self.othersPending = othersPending
    }
}

/// What the presenter does after a poll: nothing, close the window, show a new request, or redraw the one on screen.
public enum CloudAppPromptAction: Equatable, Sendable { case none, close, present(CloudAppPromptRequest), update(CloudAppPromptRequest) }

public struct CloudAppPromptQueue: Sendable {
    public private(set) var shown: CloudAppPromptRequest?
    /// The request whose prompt stays open after the server denied it (too many wrong codes), until the user dismisses it.
    public private(set) var held: String?
    /// The request whose Allow is on its way to the server: polls change nothing until its answer is read, so a poll
    /// that no longer lists it (the server just denied it) cannot close the prompt before the message is shown.
    public private(set) var checking: String?
    private var answered: Set<String> = []
    public init() {}

    /// The first request not yet answered decides the action. Nothing changes while a prompt is held.
    public mutating func next(_ pending: [CloudAppPromptRequest]) -> CloudAppPromptAction {
        answered.formIntersection(pending.map(\.id))
        if held != nil || checking != nil { return .none }
        guard let request = pending.first(where: { !answered.contains($0.id) }) else {
            defer { shown = nil }
            return shown == nil ? .none : .close
        }
        defer { shown = request }
        if request == shown { return .none }
        return request.id == shown?.id ? .update(request) : .present(request)
    }

    /// The user allowed, denied or closed the prompt: a poll already on its way may still list the request once.
    public mutating func answer(_ id: String) {
        answered.insert(id)
        if held == id { held = nil }
        if checking == id { checking = nil }
        if shown?.id == id { shown = nil }
    }

    /// An Allow for `id` was sent.
    public mutating func startChecking(_ id: String) { checking = id }

    /// The server's answer to the Allow for `id` was read. An answer for another request (a stale one) changes nothing.
    public mutating func doneChecking(_ id: String) { if checking == id { checking = nil } }

    /// Cloud apps were turned off or the server went away: forget everything, held and in-flight prompts included.
    public mutating func reset() {
        shown = nil
        held = nil
        checking = nil
        answered = []
    }

    /// The server denied the shown request after too many wrong codes: keep its prompt (and the message) on screen.
    public mutating func hold(_ id: String) {
        answered.insert(id)
        if shown?.id == id { held = id }
    }
}
