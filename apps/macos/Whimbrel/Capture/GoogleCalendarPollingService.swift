import Combine
import Foundation
import OSLog

/// Polls Whimbrel's own Google Calendar OAuth connector for every connected account
/// (multi-account, shipped 2026-08-05) every 5 minutes, so meeting detection works for
/// a connected Google account with no macOS-level Calendar sync required. Mirrors
/// `CalendarConnectorState.performMcpRoundTrip`'s exact spawn/connect/callTool/
/// disconnect `McpHost` pattern -- this class owns no OAuth/account state of its own,
/// it only reads `CalendarConnectorState`'s (read-only, never mutated).
///
/// A failure for one account (expired token, network error, Google API error) logs and
/// keeps that account's last successfully-fetched meetings (`lastKnownGoodMeetings`)
/// rather than blanking its contribution to `oauthMeetings` for the cycle -- a transient
/// failure for one account must never clear or block the rest of the merged meeting
/// list. An account's retained meetings are only dropped once it's no longer in
/// `calendarConnectorState.accounts` (removed by the user), not merely because a poll
/// failed. Also re-polls immediately whenever `calendarConnectorState.accounts` changes,
/// so connecting an account doesn't leave the Schedule panel empty for up to 5 minutes.
@MainActor
final class GoogleCalendarPollingService: ObservableObject {
    @Published private(set) var oauthMeetings: [QualifyingMeeting] = []
    /// Every event on the connected Google calendars, meetings or not and all-day ones too, as of each account's
    /// last good sync. Only Ask reads it (schedule questions); the meeting trigger and Today keep `oauthMeetings`.
    @Published private(set) var oauthSchedule: [CoreScheduleEvent] = []

    private let log = Logger(subsystem: "com.mpointer.kestrel", category: "google-calendar-polling")
    private var pollTimer: Timer?
    private var accountsCancellable: AnyCancellable?
    private static let pollInterval: TimeInterval = 5 * 60
    private weak var coreStore: CoreMemoryStore?
    private weak var connectorState: CalendarConnectorState?

    /// Retained per account so a transient failure for one account doesn't blank its
    /// contribution to `oauthMeetings` -- only replaced when that account's fetch
    /// actually succeeds. Pruned of any account that's no longer connected, so a
    /// removed account's meetings don't linger forever.
    private var lastKnownGoodMeetings: [String: [QualifyingMeeting]] = [:]
    /// The same per account for `oauthSchedule`.
    private var lastKnownGoodSchedule: [String: [CoreScheduleEvent]] = [:]

    /// Whether `email`'s calendar has been read at least once this run: until then its empty lists are not a free day.
    func hasSynced(email: String) -> Bool { lastKnownGoodSchedule[email] != nil }

    func start(calendarConnectorState: CalendarConnectorState, coreStore: CoreMemoryStore?) {
        self.coreStore = coreStore
        self.connectorState = calendarConnectorState
        pollTimer?.invalidate()
        Task { await poll(calendarConnectorState: calendarConnectorState) }
        pollTimer = Timer.scheduledCoalescedTimer(withTimeInterval: Self.pollInterval, repeats: true) { [weak self, weak calendarConnectorState] _ in
            guard let self, let calendarConnectorState else { return }
            Task { await self.poll(calendarConnectorState: calendarConnectorState) }
        }
        // Re-poll immediately when the connected-account list changes (e.g. right after
        // Add Account or Remove Account), rather than waiting up to 5 minutes for the
        // next scheduled tick -- `dropFirst()` skips the initial value Combine fires
        // immediately on subscribe, since the explicit poll() call above already covers
        // app launch.
        accountsCancellable = calendarConnectorState.$accounts
            .dropFirst()
            .sink { [weak self, weak calendarConnectorState] _ in
                guard let self, let calendarConnectorState else { return }
                Task { await self.poll(calendarConnectorState: calendarConnectorState) }
            }
    }

    func stop() {
        pollTimer?.invalidate()
        pollTimer = nil
        accountsCancellable?.cancel()
        accountsCancellable = nil
    }

    private func poll(calendarConnectorState: CalendarConnectorState) async {
        // Pruned first, so a removed account's meetings never show in a per-account publish below.
        let connectedEmails = Set(calendarConnectorState.accounts.map(\.email))
        lastKnownGoodMeetings = lastKnownGoodMeetings.filter { connectedEmails.contains($0.key) }
        lastKnownGoodSchedule = lastKnownGoodSchedule.filter { connectedEmails.contains($0.key) }
        for account in calendarConnectorState.accounts {
            guard let helper = calendarConnectorState.oauthHelper(forEmail: account.email) else {
                log.error("poll: no OAuth helper for \(account.email, privacy: .private) -- account listed but not connected")
                continue
            }
            do {
                let accessToken = try await helper.validAccessToken()
                try await syncAccount(email: account.email, accessToken: accessToken)
                calendarConnectorState.clearNeedsReconnect(account.email)
                calendarConnectorState.setAccessIssue(nil, for: account.email)
                // Publish each account as it lands: a launch-time sync waits on the busy store
                // queue twice per account, so waiting for every account kept Today empty for minutes.
                oauthMeetings = lastKnownGoodMeetings.values.flatMap { $0 }
                oauthSchedule = lastKnownGoodSchedule.values.flatMap { $0 }
            } catch {
                switch error {
                case GoogleOAuthError.notAuthorized, GoogleOAuthError.refreshTokenRevoked:
                    calendarConnectorState.markNeedsReconnect(account.email)
                // Only a recognized access problem replaces the shown one: a 500 or a
                // rate limit says nothing about whether access came back.
                case GoogleCalendarPollingError.callToolFailed(let issue?):
                    calendarConnectorState.setAccessIssue(issue, for: account.email)
                    continue // logged by setAccessIssue when it changes
                default: break
                }
                log.error("poll: failed for \(account.email, privacy: .private): \(String(describing: error), privacy: .public) -- keeping last-known-good meetings for this account")
            }
        }
        oauthMeetings = lastKnownGoodMeetings.values.flatMap { $0 }
        oauthSchedule = lastKnownGoodSchedule.values.flatMap { $0 }
    }

    /// One account's sync iteration, in the three ADR 0001 phases core/api::connectors
    /// exposes (M3.0 Task 8): `calendarSyncRequest` reads the stored token under
    /// `accessQueue`; the `McpHost` round trip runs with no store access; `applyCalendarSync`
    /// deletes cancelled events, advances the token only after that succeeds, and folds
    /// the incremental result into this account's known meetings. A `needsFullResync`
    /// response clears the stored token and retries once with none, which naturally
    /// produces a full baseline sync and a fresh token.
    private func syncAccount(email: String, accessToken: String, isRetryAfterResync: Bool = false) async throws {
        guard let coreStore else {
            log.error("syncAccount: no CoreMemoryStore available for \(email, privacy: .private) -- skipping this account's Google Calendar sync entirely (its meetings will not appear)")
            return
        }
        // The stored token outlives the app, but `lastKnownGoodMeetings` doesn't: with a
        // token, Google returns only what changed since it, which folded into an empty
        // list after a relaunch reads as an empty day. So each account's first sync in a
        // run starts from no token, a full baseline.
        let needsBaseline = lastKnownGoodMeetings[email] == nil
        guard let request = await Self.withStoreAccess({ () -> CoreConnectorToolCall? in
            if needsBaseline { coreStore.clearCalendarSyncToken(accountEmail: email) }
            return coreStore.calendarSyncRequest(accountEmail: email)
        }) else {
            log.error("syncAccount: couldn't read the sync token for \(email, privacy: .private)")
            return
        }
        let resultJSON = try await Self.callConnector(tool: request.tool, argsJSON: request.argsJson, accessToken: accessToken)
        let existing = lastKnownGoodMeetings[email] ?? []
        let existingSchedule = lastKnownGoodSchedule[email] ?? []
        let nowUnixMs = Int64(Date().timeIntervalSince1970 * 1000)
        // Removed while the connector call ran: its events were deleted with it, so nothing
        // may be written back.
        guard connectorState?.accounts.contains(where: { $0.email == email }) == true else {
            log.log("syncAccount: the account was removed during the sync, so its result was dropped")
            return
        }
        guard let outcome = await Self.withStoreAccess({
            coreStore.applyCalendarSync(accountEmail: email, resultJSON: resultJSON, existing: existing, existingSchedule: existingSchedule, nowUnixMs: nowUnixMs)
        }) else {
            log.error("syncAccount: applying the sync result failed for \(email, privacy: .private)")
            return
        }

        if outcome.needsFullResync {
            guard !isRetryAfterResync else {
                log.error("syncAccount: needsFullResync again immediately after a resync retry for \(email, privacy: .private) -- giving up for this poll cycle")
                return
            }
            try await syncAccount(email: email, accessToken: accessToken, isRetryAfterResync: true)
            return
        }

        lastKnownGoodMeetings[email] = outcome.meetings
        lastKnownGoodSchedule[email] = outcome.schedule
        if outcome.deletionFailed {
            log.error("syncAccount: deleting \(outcome.cancelledCount) cancelled calendar event(s) failed for \(email, privacy: .private) -- not saving the new sync token, so the next poll re-delivers them")
        }
    }

    private static func withStoreAccess<T>(_ work: @escaping () -> T) async -> T {
        await withCheckedContinuation { continuation in
            CoreMemoryStore.accessQueue.async { continuation.resume(returning: work()) }
        }
    }

    /// The `McpHost` round trip (spawn/connect/callTool/disconnect), mirroring
    /// `CalendarConnectorState.performMcpRoundTrip`. Returns the tool's raw result text.
    private static func callConnector(tool: String, argsJSON: String, accessToken: String) async throws -> String {
        try await Task.detached(priority: .utility) {
            guard let nodePath = McpNodeLocator.nodeExecutablePath() else {
                throw GoogleCalendarPollingError.nodeNotFound
            }
            guard let scriptPath = McpNodeLocator.calendarConnectorScriptPath() else {
                throw GoogleCalendarPollingError.connectorScriptNotFound
            }
            guard let host = McpHost() else {
                throw GoogleCalendarPollingError.hostUnavailable
            }
            let args = McpNodeLocator.nodeNeedsEnvWrapper(resolvedPath: nodePath) ? ["node", scriptPath] : [scriptPath]
            guard let connectorId = host.connect(
                command: nodePath, args: args,
                env: [("GOOGLE_CALENDAR_ACCESS_TOKEN", accessToken)]
            ) else {
                throw GoogleCalendarPollingError.connectFailed
            }
            defer { host.disconnect(connectorId: connectorId) }

            guard host.listTools(connectorId: connectorId)?.contains(where: { $0.name == tool }) == true else {
                throw GoogleCalendarPollingError.listToolsFailed
            }
            guard let resultText = host.callTool(connectorId: connectorId, toolName: tool, argumentsJSON: argsJSON) else {
                let issue = CoreMemoryStore.classifyCalendarError(host.lastError ?? "")
                // A classified access problem is logged once per change by
                // `CalendarConnectorState.setAccessIssue`, not on every 5-minute poll.
                if issue == nil {
                    let message = host.lastError?.replacingOccurrences(of: #"[^\s@]+@[^\s@]+"#, with: "<email>", options: .regularExpression)
                    Logger(subsystem: "com.mpointer.kestrel", category: "google-calendar-polling")
                        .error("callConnector: \(tool, privacy: .public) failed: \(message ?? "no error text", privacy: .public)")
                }
                throw GoogleCalendarPollingError.callToolFailed(issue)
            }
            return resultText
        }.value
    }
}

private enum GoogleCalendarPollingError: Error {
    case nodeNotFound
    case connectorScriptNotFound
    case hostUnavailable
    case connectFailed
    case listToolsFailed
    /// Carries core's reading of the connector's error (nil when it isn't an access
    /// problem), never the raw text, since this error is logged publicly.
    case callToolFailed(CoreCalendarAccessIssue?)
}
