import Foundation
import SwiftUI

// The Allow prompt for a cloud app signing in during an open pairing window (MCP relay, task 11). The app shows it in its
// own window when `GET /admin/pairing` lists a pending request, and sends the answer to `POST /admin/pairing/decide`.
//
// To allow, the user types the 6-digit code that the browser which started the sign-in shows (task 13d, security review
// B-1). The app is never given the code and never shows one: the server checks what was typed, and 3 wrong codes deny
// the request. A stranger who starts a sign-in sees their code on their own screen only, so the user cannot type it.
//
// Phase 1 is read only: the prompt names what is read and offers nothing more (no write checkbox). The client's name is
// chosen by whoever registered it, so every line that carries it is drawn with `Text(verbatim:)`: markdown and links in it
// show as typed, never as formatting or a link.

public enum CloudAppDecision: Equatable, Sendable {
    /// Allow, with the six digits the user typed (spaces removed).
    case allow(code: String)
    case deny
}

/// What the server answered to `POST /admin/pairing/decide`.
public enum CloudAppDecideResult: Equatable, Sendable {
    case allowed
    case denied
    /// Nothing was allowed; the user can try again.
    case wrongCode(attemptsLeft: Int)
    /// The last wrong code: the server denied the request.
    case tooManyTries
    /// Expired, already answered, unknown, or the app was removed: the request is over.
    case gone
    /// No answer the app can read (the server failed or could not be reached): nothing changed.
    case failed

    /// The server's `result` field, whatever the HTTP status (core/mcp-server/src/admin.rs).
    public static func from(body: Data) -> CloudAppDecideResult {
        guard let object = try? JSONSerialization.jsonObject(with: body) as? [String: Any],
              let result = object["result"] as? String else { return .failed }
        switch result {
        case "allowed": return .allowed
        case "denied": return .denied
        case "wrong_code": return .wrongCode(attemptsLeft: (object["attempts_left"] as? Int) ?? 0)
        case "too_many_tries": return .tooManyTries
        case "expired", "answered", "unknown", "client_gone": return .gone
        default: return .failed
        }
    }
}

/// The message under the code field after an answer.
public enum CloudAppApprovalFeedback: Equatable, Sendable { case none, wrongCode, tooManyTries, sendFailed }

public struct CloudAppApprovalModel {
    /// The pending request's id (a string: the server's u64 does not fit a JavaScript number).
    public var id: String
    public var clientName: String
    public var redirectHost: String
    /// False when the redirect host is not one Whimbrel knows (claude.ai, the Office add-in hosts).
    public var knownHost: Bool
    /// Another request is waiting in the same window.
    public var othersPending: Bool
    public var labels: CloudAppApprovalLabels

    public init(
        id: String, clientName: String, redirectHost: String, knownHost: Bool, othersPending: Bool,
        labels: CloudAppApprovalLabels = CloudAppApprovalLabels()
    ) {
        self.id = id
        self.clientName = clientName
        self.redirectHost = redirectHost
        self.knownHost = knownHost
        self.othersPending = othersPending
        self.labels = labels
    }

    public var title: String { labels.title(clientName) }
    public var body: String { labels.body }
    public var hostLine: String { labels.requestFrom(redirectHost) }
    public var unknownHostWarning: String? { knownHost ? nil : labels.unknownHost(redirectHost) }
    public var othersPendingWarning: String? { othersPending ? labels.othersPending : nil }
    /// Escape, closing the window and the Deny button deny. Return sends Allow only with six digits typed (see
    /// `CloudAppApprovalState.returnPressed`); with fewer it does nothing, and it never denies. Deny is not the default.
    public var cancelDecision: CloudAppDecision { .deny }

    public func feedbackLine(_ feedback: CloudAppApprovalFeedback) -> String? {
        switch feedback {
        case .none: return nil
        case .wrongCode: return labels.wrongCode
        case .tooManyTries: return labels.tooManyTries
        case .sendFailed: return labels.sendFailed
        }
    }

    /// The six digits in what the user typed, spaces ignored ("123 456" and "123456" alike); nil for anything else.
    public static func typedCode(_ text: String) -> String? {
        let digits = text.filter { $0 != " " && $0 != "\u{00A0}" }
        guard digits.count == 6, digits.allSatisfy({ $0.isASCII && $0.isNumber }) else { return nil }
        return digits
    }
}

/// The open prompt's state, owned by whoever shows it, so the typed code and the message outlive a redraw (the server
/// flips others_pending while the prompt is open).
@MainActor
public final class CloudAppApprovalState: ObservableObject {
    @Published public var model: CloudAppApprovalModel
    @Published public var code = ""
    @Published public private(set) var feedback: CloudAppApprovalFeedback = .none
    /// An Allow is on its way to the server.
    @Published public private(set) var checking = false

    public init(model: CloudAppApprovalModel) {
        self.model = model
    }

    /// The server denied the request after too many wrong codes: only Deny, Escape or closing remain, to dismiss it.
    public var isFinished: Bool { feedback == .tooManyTries }
    /// Allow is on only with six digits typed, and not while an answer is on its way or after the request was denied.
    public var canAllow: Bool { !checking && !isFinished && CloudAppApprovalModel.typedCode(code) != nil }

    /// The Allow click: the decision to send (and the prompt waits for the server), or nil when Allow is off.
    public func allowClicked() -> CloudAppDecision? {
        guard canAllow, let digits = CloudAppApprovalModel.typedCode(code) else { return nil }
        checking = true
        return .allow(code: digits)
    }

    /// Return in the code field or on the prompt: Allow when six digits are typed, otherwise nothing (never Deny).
    public func returnPressed() -> CloudAppDecision? { allowClicked() }

    /// The server's answer to an Allow. Returns true when the prompt should close.
    @discardableResult
    public func apply(_ result: CloudAppDecideResult) -> Bool {
        checking = false
        switch result {
        case .allowed, .denied, .gone:
            return true
        case .wrongCode:
            feedback = .wrongCode
            code = ""
            return false
        case .tooManyTries:
            feedback = .tooManyTries
            code = ""
            return false
        case .failed:
            // Nothing changed on the server: the typed code stays for another try.
            feedback = .sendFailed
            return false
        }
    }
}

public struct CloudAppApprovalView: View {
    @Environment(\.wTheme) private var theme
    @ObservedObject var state: CloudAppApprovalState
    let onDecide: (CloudAppDecision) -> Void
    @FocusState private var codeFocused: Bool

    public init(state: CloudAppApprovalState, onDecide: @escaping (CloudAppDecision) -> Void) {
        self.state = state
        self.onDecide = onDecide
    }

    @MainActor
    public init(model: CloudAppApprovalModel, onDecide: @escaping (CloudAppDecision) -> Void) {
        self.init(state: CloudAppApprovalState(model: model), onDecide: onDecide)
    }

    var model: CloudAppApprovalModel { state.model }

    public var body: some View {
        VStack(alignment: .leading, spacing: theme.space(12)) {
            Text(verbatim: model.title).wFont(.subtitle).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            Text(verbatim: model.body).wFont(.body).foregroundStyle(theme.textPrimary).fixedSize(horizontal: false, vertical: true)
            Text(verbatim: model.hostLine).wFont(.body).foregroundStyle(theme.textSecondary).fixedSize(horizontal: false, vertical: true)
            if let warning = model.unknownHostWarning { warningLine(warning) }
            codeField
            if let message = model.feedbackLine(state.feedback) { warningLine(message) }
            if let others = model.othersPendingWarning { warningLine(others) }
            HStack(spacing: theme.space(8)) {
                Spacer(minLength: 0)
                // Escape: Deny's cancel shortcut works with the code field focused (a key equivalent, handled before the
                // field), and onExitCommand below is the fallback.
                WButton(model.labels.deny, kind: .secondary) { onDecide(model.cancelDecision) }
                    .keyboardShortcut(.cancelAction)
                // Return: the default button only while it is enabled (six digits typed); a disabled default does nothing.
                WButton(model.labels.allow, kind: .primary, reason: state.canAllow ? nil : model.labels.codeLabel) {
                    if let decision = state.allowClicked() { onDecide(decision) }
                }
                .disabled(!state.canAllow)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(theme.space(20))
        .frame(minWidth: 380, idealWidth: 440, maxWidth: 520, alignment: .leading)
        .background(theme.backgroundCard)
        .onExitCommand { onDecide(model.cancelDecision) }
        .onAppear { DispatchQueue.main.async { codeFocused = true } }
        .onChange(of: state.feedback) { _, _ in codeFocused = !state.isFinished }
    }

    private var codeField: some View {
        VStack(alignment: .leading, spacing: theme.space(6)) {
            Text(verbatim: model.labels.codeLabel).wFont(.bodyStrong).foregroundStyle(theme.textPrimary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityHidden(true)
            // Return in the field: Allow with six digits, otherwise nothing. allowClicked() is gated, so the field's submit
            // and the default button firing for the same key send at most one Allow.
            WThreadTextField("", text: $state.code, focus: $codeFocused, onSubmit: submit)
                .frame(maxWidth: 160)
                .disabled(state.isFinished)
                .accessibilityLabel(Text(verbatim: model.labels.codeLabel))
            Text(verbatim: model.labels.codeHelp).wFont(.secondary).foregroundStyle(theme.textSecondary)
                .fixedSize(horizontal: false, vertical: true)
        }
    }

    private func submit() {
        if let decision = state.returnPressed() { onDecide(decision) }
    }

    private func warningLine(_ text: String) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: theme.space(6)) {
            WGlyph(name: "exclamationmark.triangle.fill", size: 12, weight: .semibold)
            Text(verbatim: text).wFont(.body).fixedSize(horizontal: false, vertical: true)
        }
        .foregroundStyle(theme.isDark ? theme.warning : theme.textPrimary)
        .accessibilityElement(children: .combine)
    }
}
