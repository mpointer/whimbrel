import AppKit
import SwiftUI
import WhimbrelUI

/// FR-RTN-6: real, reviewable drafts for routine write actions. Follows
/// `RoutinesInboxView`'s exact structural pattern -- fetches real persisted
/// `PendingApproval` rows via `CoreMemoryStore.pendingApprovals()` on `.onAppear`,
/// re-fetches on `.onChange(of: appState.routineScheduler.recentRuns)` the same way
/// (a new pending row is itself a "recent run" from the tick's perspective).
///
/// Each row now also resolves which connector (Calendar or Gmail) its drafted action
/// targets, and offers an account picker defaulting to that connector's current default
/// account -- multi-account support means auto-approved routines always use the
/// default, but a manual approval lets the user redirect a specific draft to a
/// different connected account before it executes.
struct PendingApprovalsView: View {
    @EnvironmentObject var appState: AppState
    @State private var pending: [CoreRoutineRun] = []
    @State private var payloadKinds: [Int64: WriteActionPayloadKind] = [:]
    /// A custom routine's proposed email, by run: shown in full on its own card.
    @State private var emailDrafts: [Int64: EmailDraft] = [:]
    @State private var selectedCalendarEmail: [Int64: String] = [:]
    @State private var selectedGmailEmail: [Int64: String] = [:]
    /// Set when `approve(_:)` leaves the run pending for a reason the user needs to
    /// act on (a disconnected account, a transient connector failure) -- without this,
    /// clicking Approve on a silently-failing draft looked identical to never having
    /// clicked it, which is what made the same request seem to keep reappearing.
    @State private var approvalErrors: [Int64: String] = [:]

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            Text("Pending Approvals")
                .restyledFont(.display)
                .foregroundStyle(Color.whimbrelTextPrimary)
            Text("Write actions your routines want to take, waiting for your review.")
                .restyledFont(.caption)
                .foregroundStyle(Color.whimbrelTextSecondary)

            Divider().overlay(Color.whimbrelBorder)

            if pending.isEmpty {
                Text("Nothing waiting on you.")
                    .restyledFont(.caption)
                    .foregroundStyle(Color.whimbrelTextSecondary)
            } else {
                ForEach(pending) { run in
                    if let draft = emailDrafts[run.id] {
                        emailDraftCard(run, draft)
                        Divider().overlay(Color.whimbrelBorder)
                    } else {
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        Text(run.displaySummary)
                            .restyledFont(.body)
                            .foregroundStyle(Color.whimbrelTextPrimary)
                        accountPicker(for: run)
                        if let error = approvalErrors[run.id] {
                            Text(error)
                                .restyledFont(.caption)
                                .foregroundStyle(Color.whimbrelError)
                        }
                        HStack {
                            Button("Approve") { approve(run) }
                                .restyledButton(.primary)
                            Button("Reject") { reject(run) }
                                .restyledButton(.secondary)
                                .tint(Color.whimbrelError)
                        }
                    }
                    Divider().overlay(Color.whimbrelBorder)
                    }
                }
            }
        }
        .onAppear { refresh() }
        .onChange(of: appState.routineScheduler.recentRuns) { _, _ in refresh() }
    }

    @ViewBuilder
    private func accountPicker(for run: CoreRoutineRun) -> some View {
        switch payloadKinds[run.id] {
        case .createCalendarEvent:
            let accounts = appState.calendarConnectorState.accounts
            if accounts.count > 1 {
                RestyledAccountPicker(label: "Calendar account", emails: accounts.map(\.email), selection: Binding(
                    get: { selectedCalendarEmail[run.id] ?? appState.calendarConnectorState.defaultEmail ?? "" },
                    set: { selectedCalendarEmail[run.id] = $0 }
                ))
            }
        case .sendEmail:
            let accounts = appState.gmailConnectorState.accounts
            if accounts.count > 1 {
                RestyledAccountPicker(label: "Gmail account", emails: accounts.map(\.email), selection: Binding(
                    get: { selectedGmailEmail[run.id] ?? appState.gmailConnectorState.defaultEmail ?? "" },
                    set: { selectedGmailEmail[run.id] = $0 }
                ))
            }
        case .createGmailDraft, .none:
            EmptyView()
        }
    }

    /// A custom routine's proposed email: To, Subject and the whole body, then Open in Gmail, Copy and Dismiss. No account
    /// picker and no Gmail connection needed: nothing is sent or saved to Gmail by Whimbrel.
    private func emailDraftCard(_ run: CoreRoutineRun, _ draft: EmailDraft) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(String(localized: "Email draft", comment: "Pending Approvals: title of a custom routine's proposed email."))
                .restyledFont(.calloutStrong)
                .foregroundStyle(Color.whimbrelTextPrimary)
            Text(run.displaySummary)
                .restyledFont(.caption)
                .foregroundStyle(Color.whimbrelTextSecondary)
            LabeledContent(String(localized: "emailDraft.to", defaultValue: "To", comment: "Pending Approvals: the address an email draft is to.")) { Text(draft.to).textSelection(.enabled) }
                .restyledFont(.body)
            LabeledContent(String(localized: "emailDraft.subject", defaultValue: "Subject", comment: "Pending Approvals: an email draft's subject.")) { Text(draft.subject).textSelection(.enabled) }
                .restyledFont(.body)
            Text(draft.body)
                .restyledFont(.body)
                .foregroundStyle(Color.whimbrelTextPrimary)
                .textSelection(.enabled)
                .fixedSize(horizontal: false, vertical: true)
                .padding(Spacing.sm)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Color.whimbrelBackgroundPage)
            Text(String(localized: "Open in Gmail fills in a new email in your browser. You send it yourself. Whimbrel never sends it.", comment: "Pending Approvals: under a custom routine's email draft."))
                .restyledFont(.caption)
                .foregroundStyle(Color.whimbrelTextSecondary)
            if let error = approvalErrors[run.id] {
                Text(error)
                    .restyledFont(.caption)
                    .foregroundStyle(Color.whimbrelError)
            }
            HStack {
                Button(String(localized: "Open in Gmail", comment: "Pending Approvals: opens an email draft in Gmail's compose page in the browser.")) { openInGmail(run, draft) }
                    .restyledButton(.primary)
                Button(String(localized: "Copy", comment: "Pending Approvals: copies an email draft's address, subject and body.")) { copy(draft) }
                    .restyledButton(.secondary)
                Button(String(localized: "Dismiss", comment: "Pending Approvals: drops a custom routine's email draft without opening it.")) { reject(run) }
                    .restyledButton(.secondary)
            }
        }
    }

    /// Opens Gmail's compose page in the browser, then marks the run done (core hands it off: no connector call).
    private func openInGmail(_ run: CoreRoutineRun, _ draft: EmailDraft) {
        guard let store = appState.coreStore,
              let url = WEmailDraft.gmailComposeURL(to: draft.to, subject: draft.subject, body: draft.body) else { return }
        guard NSWorkspace.shared.open(url) else {
            approvalErrors[run.id] = String(localized: "Couldn't open the browser. Use Copy instead.", comment: "Pending Approvals: when opening an email draft in Gmail failed.")
            return
        }
        approvalErrors[run.id] = nil
        Task {
            let error = await appState.routineScheduler.executeWriteAction(runId: run.id, store: store, calendarToken: nil, gmailToken: nil)
            await MainActor.run {
                approvalErrors[run.id] = error
                refresh()
            }
        }
    }

    private func copy(_ draft: EmailDraft) {
        let text = WEmailDraft.clipboardText(
            to: draft.to, subject: draft.subject, body: draft.body,
            toLabel: String(localized: "emailDraft.to", defaultValue: "To", comment: "Pending Approvals: the address an email draft is to."),
            subjectLabel: String(localized: "emailDraft.subject", defaultValue: "Subject", comment: "Pending Approvals: an email draft's subject."))
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    private func refresh() {
        guard let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let result = store.pendingApprovals()
            var kinds: [Int64: WriteActionPayloadKind] = [:]
            var drafts: [Int64: EmailDraft] = [:]
            for run in result ?? [] {
                guard let json = store.pendingActionJson(forRunId: run.id),
                      let payload = try? JSONDecoder().decode(CoreWriteActionPayload.self, from: Data(json.utf8)) else {
                    continue
                }
                kinds[run.id] = payload.kind
                if case let .createGmailDraft(to, subject, body) = payload {
                    drafts[run.id] = EmailDraft(to: to, subject: subject, body: body)
                }
            }
            DispatchQueue.main.async {
                if let result {
                    pending = result
                    payloadKinds = kinds
                    emailDrafts = drafts
                }
            }
        }
    }

    /// Delegates to the same real execution round trip `RoutineScheduler`'s
    /// auto-approve path uses (`executeWriteAction`, via `resolveAccessTokens`), so
    /// "approve" and "standing-authorized" always execute identically -- the only
    /// difference is which account's tokens get resolved: the user's picked account
    /// here (falling back to each connector's default if nothing was explicitly
    /// picked), versus always-the-default for auto-approve.
    private func approve(_ run: CoreRoutineRun) {
        guard let store = appState.coreStore else { return }
        let calendarEmail = selectedCalendarEmail[run.id] ?? appState.calendarConnectorState.defaultEmail
        let gmailEmail = selectedGmailEmail[run.id] ?? appState.gmailConnectorState.defaultEmail
        approvalErrors[run.id] = nil
        Task {
            let tokens = await appState.routineScheduler.resolveAccessTokens(calendarEmail: calendarEmail, gmailEmail: gmailEmail)
            let error = await appState.routineScheduler.executeWriteAction(
                runId: run.id, store: store, calendarToken: tokens.calendarToken, gmailToken: tokens.gmailToken
            )
            await MainActor.run {
                approvalErrors[run.id] = error
                refresh()
            }
        }
    }

    private func reject(_ run: CoreRoutineRun) {
        guard let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            _ = store.rejectRoutineRun(id: run.id)
            DispatchQueue.main.async { refresh() }
        }
    }
}

/// Just enough of `CoreWriteActionPayload`'s shape to tell which connector a drafted
/// action targets, for picker selection -- the full payload (title/start/end, or
/// to/subject/body) is decoded server-side by `RoutineScheduler.executeWriteAction`
/// already; this view only needs the discriminant.
private enum WriteActionPayloadKind {
    case createCalendarEvent
    case sendEmail
    case createGmailDraft
}

private struct EmailDraft: Equatable {
    let to: String
    let subject: String
    let body: String
}

extension CoreWriteActionPayload {
    fileprivate var kind: WriteActionPayloadKind {
        switch self {
        case .createCalendarEvent: return .createCalendarEvent
        case .sendEmail: return .sendEmail
        case .createGmailDraft: return .createGmailDraft
        }
    }
}
