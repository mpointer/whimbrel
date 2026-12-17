import Foundation
import OSLog
import UserNotifications

/// FR-RTN-1: wakes every 60 seconds and calls `whimbrel_routines_tick` (Task 4) via
/// `CoreMemoryStore.routinesTick`, which does all the real due-checking and execution
/// work in Rust. Structurally mirrors `RetentionScheduler` (a `Timer`-driven
/// `ObservableObject`), but ticks every 60s rather than once-then-24h -- daily-brief-
/// style wall-clock scheduling needs real per-minute granularity (RetentionScheduler's
/// "just re-run every 24h from launch" approach has no wall-clock awareness and
/// deliberately doesn't need it; a routine's `schedule_hhmm` does). 60s is also fine
/// grained enough to serve Phase B's pre-meeting-prep trigger later without changing
/// this interval.
///
/// Started unconditionally at launch (`AppState.init`, matching `retentionScheduler`,
/// not `mcpServerProcess`) -- there's no scheduler-level enable/disable toggle; the
/// toggle lives per-routine (Task 8's Settings section), on `enabled` in the `routine`
/// table itself. An empty/all-disabled routine list just means every tick's
/// `whimbrel_routines_tick` call quickly returns `[]`.
///
/// Task 9 adds the real write-action execution round trip for standing-authorized
/// (auto-approved) routines: after a tick's `whimbrel_routines_tick` call returns a run
/// left `PendingApproval` (Focus Time's calendar-block draft, or EOD Recap's email
/// draft), this scheduler checks whether that run's owning routine has
/// `autoApproveWriteActions` set and, if so, actually executes it against the real
/// Calendar/Gmail MCP connector -- see `executeWriteAction(runId:store:calendarToken:
/// gmailToken:)` below for the auth-failure-vs-terminal-failure distinction this
/// requires.
@MainActor
final class RoutineScheduler: ObservableObject {
    @Published private(set) var recentRuns: [CoreRoutineRun] = []
    /// FR-RTN-5..7 (Phase B approval gate): every routine run currently sitting in
    /// `PendingApproval`, refreshed after every tick and after every real write-action
    /// execution attempt -- the Pending Approvals UI's (Task 10) real data source.
    @Published private(set) var pendingApprovals: [CoreRoutineRun] = []
    /// Why scheduled routines could not run, from the first check in a row that could not; nil once a check runs.
    /// Shown on Automations and in the Routines inbox (`shownTickProblem`), so a skipped check is not silent.
    @Published private(set) var tickProblem: RoutineTickProblem?
    /// `tickProblem` when the app shows it (`RoutineTickProblem.isShown`).
    var shownTickProblem: RoutineTickProblem? { tickProblem.flatMap { $0.isShown ? $0 : nil } }
    /// The due routines scheduled checks skipped, by routine id, and why (#1273). A routine leaves it when a check no
    /// longer skips it (it ran, or is no longer due); shown on its Automations row.
    @Published private(set) var skips: [Int64: RoutineSkipNote] = [:]

    private static let tickInterval: TimeInterval = 60
    private let log = Logger(subsystem: "com.mpointer.kestrel", category: "routine-scheduler")
    private var timer: Timer?
    /// What Run now needs, built like a tick's inputs; set by `start`.
    private var runNowInputs: (@MainActor () -> RunNowInputs?)?

    /// One Run now's inputs, read on the main actor.
    struct RunNowInputs {
        let slowStore: CoreMemoryStore
        let modelQueue: DispatchQueue
        let ollamaModel: String
        let routing: CoreRoutingConfig
        let todayEvents: [CoreCalendarEventSummary]
        let gmailConnected: Bool
        let recipientEmail: String?
    }

    /// Read for the default-account lookups below (`resolveAccessTokens`'s
    /// auto-approve path, `resolvedRecipientEmail`) -- this scheduler never drives
    /// either connector's own connect/add-account/remove-account flow.
    private weak var calendarConnectorState: CalendarConnectorState?
    private weak var gmailConnectorState: GmailConnectorState?

    init() {}

    /// The specific WRITE scope each connector's write action actually needs, checked
    /// against what Google really granted before the action runs (see
    /// `fetchAccessToken`). Deliberately just the write scope, not the connector's full
    /// requested scope string -- a read scope like `calendar.readonly` being absent
    /// wouldn't stop `create_event` from working, so requiring it would block a
    /// perfectly capable grant.
    private static let calendarWriteScope = "https://www.googleapis.com/auth/calendar.events"
    static let gmailWriteScope = "https://www.googleapis.com/auth/gmail.send"

    func start(
        store: CoreMemoryStore?, slowStore: CoreMemoryStore?, modelQueue: DispatchQueue = CoreMemoryStore.slowLaneQueue, meetingsProvider: @escaping () -> [QualifyingMeeting], prepMeetingsProvider: (() -> [QualifyingMeeting])? = nil, routing: RoutingSettings,
        promptLibrary: PromptLibrarySettings, meetingPrepLeadMinutes: @escaping () -> Double,
        calendarConnectorState: CalendarConnectorState, gmailConnectorState: GmailConnectorState,
        profile: ProfileSettings, profileSuggestions: ProfileSuggestionsModel,
        gate: @escaping () -> RoutineGate,
        cloudPolicy: @escaping () -> RoutineCloudPolicy = { .none }
    ) {
        self.calendarConnectorState = calendarConnectorState
        self.gmailConnectorState = gmailConnectorState
        stop()
        runNowInputs = { [weak self] in
            guard let self, let slowStore else { return nil }
            let defaults = routing.defaultSelection()
            let preferredModel = defaults.provider == .ollama ? defaults.ollamaModel : defaults.hostedModel
            let routingConfig = routing.routingConfig(
                preferredProvider: defaults.provider, preferredModel: preferredModel,
                dailyDigestInstructions: promptLibrary.instructions[.dailyDigest] ?? "",
                weeklyDigestInstructions: promptLibrary.instructions[.weeklyDigest] ?? ""
            )
            let events = meetingsProvider().map {
                CoreCalendarEventSummary(title: $0.title, startUnixMs: Int64($0.startDate.timeIntervalSince1970 * 1000), id: $0.id)
            }
            return RunNowInputs(
                slowStore: slowStore, modelQueue: modelQueue, ollamaModel: defaults.ollamaModel, routing: routingConfig, todayEvents: events,
                gmailConnected: self.gmailConnectorState?.defaultEmail != nil, recipientEmail: self.resolvedRecipientEmail())
        }
        timer = Timer.scheduledCoalescedTimer(withTimeInterval: Self.tickInterval, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick(store: store, slowStore: slowStore, modelQueue: modelQueue, meetingsProvider: meetingsProvider, prepMeetingsProvider: prepMeetingsProvider, routing: routing, promptLibrary: promptLibrary, leadMinutes: meetingPrepLeadMinutes(), profile: profile, profileSuggestions: profileSuggestions, gate: gate(), cloud: cloudPolicy()) }
        }
    }

    func stop() {
        timer?.invalidate()
        timer = nil
    }

    private func tick(store: CoreMemoryStore?, slowStore: CoreMemoryStore?, modelQueue: DispatchQueue, meetingsProvider: () -> [QualifyingMeeting], prepMeetingsProvider: (() -> [QualifyingMeeting])?, routing: RoutingSettings, promptLibrary: PromptLibrarySettings, leadMinutes: Double, profile: ProfileSettings, profileSuggestions: ProfileSuggestionsModel, gate: RoutineGate, cloud: RoutineCloudPolicy) {
        guard let store, let slowStore else {
            noteTick(.noStore, detail: nil)
            return
        }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let upcomingMeetings = meetingsProvider()
        // Meeting Prep also covers meetings that exist only on another device (this Mac's own list is the fallback).
        let prepMeetings = prepMeetingsProvider?() ?? upcomingMeetings
        let todayEvents = upcomingMeetings.map {
            CoreCalendarEventSummary(title: $0.title, startUnixMs: Int64($0.startDate.timeIntervalSince1970 * 1000), id: $0.id)
        }
        // Same pattern TimelineView's askQuestion/dailyDigest call sites use
        // (TimelineView.swift:682/700): `defaultSelection()` gives the user's current
        // provider/model pick; the Ollama link in `build_chain` always uses the Ollama
        // model specifically, regardless of which provider is preferred.
        let defaults = routing.defaultSelection()
        let preferredModel = defaults.provider == .ollama ? defaults.ollamaModel : defaults.hostedModel
        let routingConfig = routing.routingConfig(
            preferredProvider: defaults.provider, preferredModel: preferredModel,
            dailyDigestInstructions: promptLibrary.instructions[.dailyDigest] ?? "",
            weeklyDigestInstructions: promptLibrary.instructions[.weeklyDigest] ?? ""
        )
        // Read on the main actor before hopping to the slow lane.
        // The local model serves one request at a time, so routines and profile suggestions that would use it
        // wait (the timer repeats) while the user has a request queued. Hosted routes, Meeting Prep (the user
        // is about to need it), the approvals refresh and every non-model step run as before.
        let localModelMayRun = defaults.provider == .ollama || routing.localOnlyMode
        let profileFacts = profile.factTexts
        let suggestEnabled = profile.suggestionsActive
        let gmailConnected = gmailConnectorState?.defaultEmail != nil
        let recipientEmail = resolvedRecipientEmail()

        // The tick can call an LLM, so it runs on the background model lane (not the lane the user's
        // questions use); `store` stays for `handleTickResult`, which works on `accessQueue`.
        modelQueue.async { [weak self] in
            // With routines set to run in the cloud, core leaves them to the runner until its grace has passed
            // (`tick_cloud`, device role); with none, the tick is the same call as before.
            let localBlocked = { localModelMayRun && BackgroundModelLane.start(userBusy: UserModelGate.shared.isBusy()) != .run }
            // Waiting for the person's own model request is not a problem: the next tick runs what is due.
            let outcome: CoreTickOutcome? = localBlocked() ? nil : cloud.templates.isEmpty
                ? slowStore.routinesTick(
                    nowUnixMs: nowMs, ollamaModel: defaults.ollamaModel, routing: routingConfig, todayEvents: todayEvents,
                    gmailConnected: gmailConnected, recipientEmail: recipientEmail,
                    gate: gate
                )
                : slowStore.routinesTickCloud(
                    nowUnixMs: nowMs, ollamaModel: defaults.ollamaModel, routing: routingConfig, todayEvents: todayEvents,
                    gmailConnected: gmailConnected, recipientEmail: recipientEmail,
                    gate: gate, cloudTemplates: cloud.templates, runnerFresh: cloud.runnerFresh, readyBy: cloud.readyBy
                )
            // Meeting Prep is event-driven (a brief shortly before each upcoming meeting), so it
            // has its own core entry point; the runs it created are announced like any others. Flagged for the
            // cloud, core leaves each meeting the runner can prepare (not from Google Calendar) to it until shortly
            // before it starts.
            let prepResult = slowStore.meetingPrepRun(
                nowUnixMs: nowMs, leadMinutes: leadMinutes, ollamaModel: defaults.ollamaModel,
                routing: routingConfig, meetings: prepMeetings, gate: gate, cloudTemplates: cloud.templates
            )
            let prepRuns = prepResult ?? []
            // Profile suggestions: core owns the once-a-day gate and the failure backoff, so asking every tick is cheap.
            let suggested = localBlocked() ? 0 : slowStore.profileSuggestRun(
                nowUnixMs: nowMs, ollamaModel: defaults.ollamaModel, routing: routingConfig, facts: profileFacts, gate: suggestEnabled ? gate : .off
            ) ?? 0
            let routines = slowStore.listRoutines() ?? []
            let pending = slowStore.pendingApprovals() ?? []
            let completed: [CoreRoutineRun]
            if case let .ran(runs, _) = outcome { completed = runs } else { completed = [] }
            let problem = RoutineTickProblem.kind(tick: outcome, prepFailed: prepResult == nil)
            let detail = RoutineTickProblem.databaseDetail(tick: outcome)
            DispatchQueue.main.async {
                if outcome != nil || problem != nil { self?.noteTick(problem, detail: detail) }
                self?.noteSkips(tick: outcome)
                self?.handleTickResult(completed: completed + prepRuns, routines: routines, pending: pending, store: store)
                if suggested > 0 { Task { await profileSuggestions.reload() } }
            }
        }
    }

    /// Records one check's problem, or clears it after a check that ran. Logs only when the problem starts or changes,
    /// so a long pause does not write a line a minute.
    private func noteTick(_ kind: RoutineTickProblem.Kind?, detail: String?, now: Date = Date()) {
        let next = RoutineTickProblem.next(current: tickProblem, kind: kind, detail: detail, now: now)
        if next?.kind != tickProblem?.kind {
            switch kind {
            case .paused: log.error("Scheduled routines did not run: routines are paused (a client delete or expiry holds the pause)")
            case .failed: log.error("Scheduled routines did not run: the routine check failed: \(detail ?? "no answer", privacy: .private)")
            case .noStore: log.error("Scheduled routines did not run: the database is not open")
            case nil: log.log("Scheduled routines are running again")
            }
        }
        if next != tickProblem { tickProblem = next }
    }

    /// Records which due routines one check skipped. Logs a routine only when its reason starts or changes.
    private func noteSkips(tick: CoreTickOutcome?, now: Date = Date()) {
        let next = RoutineSkipNote.next(current: skips, tick: tick, now: now)
        for (id, note) in next where skips[id]?.reason != note.reason {
            log.error("Scheduled routine \(id) skipped: \(String(describing: note.reason), privacy: .private)")
        }
        if next != skips { skips = next }
    }

    /// Who EOD Recap's drafted email gets addressed to: the DEFAULT connected Calendar
    /// account's email (the direct successor to the old single-account
    /// `CalendarConnectorState.status`'s `.connected(email:)` this used to read).
    private func resolvedRecipientEmail() -> String? {
        guard let email = calendarConnectorState?.defaultEmail, email.contains("@") else {
            return nil
        }
        return email
    }

    private func handleTickResult(completed: [CoreRoutineRun]?, routines: [CoreRoutine], pending: [CoreRoutineRun], store: CoreMemoryStore) {
        pendingApprovals = pending
        if let completed, !completed.isEmpty {
            handleCompletedRuns(completed, routines: routines)
        }

        // Drawn from the full CURRENT pending set, not just the runs this tick happened
        // to create. A standing-authorized draft that hit a retryable failure (no token
        // yet, Node.js not installed, connector spawn failure) stays `PendingApproval`
        // and would otherwise never be retried -- the user would have to approve it by
        // hand, defeating the point of standing authorization. Retrying every tick is
        // safe now that claiming is atomic: `planWriteAction`'s claim guarantees only one
        // execution of a given run ever proceeds, so a retry can't double-send.
        let dueForAutoApprove = pending.filter { run in
            run.status == "pending_approval" && routines.first(where: { $0.id == run.routineId })?.autoApproveWriteActions == true
        }
        guard !dueForAutoApprove.isEmpty else { return }
        Task { [weak self] in
            guard let self else { return }
            let (calendarToken, gmailToken) = await self.resolveAccessTokens(
                calendarEmail: self.calendarConnectorState?.defaultEmail,
                gmailEmail: self.gmailConnectorState?.defaultEmail
            )
            await self.executeIfAutoApproved(dueForAutoApprove, routines: routines, store: store, calendarToken: calendarToken, gmailToken: gmailToken)
        }
    }

    /// Runs one routine once, now, on this Mac (built-in or custom). Its runs are announced and listed like a tick's.
    /// `.notStarted` before `start`; the outcome says why when the run could not start.
    func runNow(routineId: Int64) async -> CoreRunNowOutcome {
        guard let inputs = runNowInputs?() else {
            log.error("Run now: the scheduler has not started")
            return .notStarted
        }
        // Everything on `slowStore` stays on `modelQueue`, the one queue that owns that connection. Reading it from
        // another queue (it used to read the list on `accessQueue`) races the background jobs that share the
        // connection, and core aborts the app ("already mutably borrowed"), as a 0.9.88 crash showed.
        let (outcome, routines, pending): (CoreRunNowOutcome, [CoreRoutine], [CoreRoutineRun]) = await withCheckedContinuation { continuation in
            inputs.modelQueue.async {
                let outcome = inputs.slowStore.routineRunNow(
                    id: routineId, nowUnixMs: Int64(Date().timeIntervalSince1970 * 1000), ollamaModel: inputs.ollamaModel,
                    routing: inputs.routing, todayEvents: inputs.todayEvents, gmailConnected: inputs.gmailConnected,
                    recipientEmail: inputs.recipientEmail)
                guard case let .ran(runs, _) = outcome, !runs.isEmpty else {
                    continuation.resume(returning: (outcome, [], []))
                    return
                }
                continuation.resume(returning: (outcome, inputs.slowStore.listRoutines() ?? [], inputs.slowStore.pendingApprovals() ?? []))
            }
        }
        switch outcome {
        case .paused: log.error("Run now: routines are paused (a client delete or expiry holds the pause)")
        case let .failed(kind, detail): log.error("Run now failed: \(kind, privacy: .public): \(detail, privacy: .private)")
        case .unreadable: log.error("Run now: core's reply did not read")
        default: break
        }
        if case let .ran(runs, _) = outcome, !runs.isEmpty {
            skips[routineId] = nil
            pendingApprovals = pending
            handleCompletedRuns(runs, routines: routines)
        }
        return outcome
    }

    private func handleCompletedRuns(_ runs: [CoreRoutineRun], routines: [CoreRoutine]) {
        recentRuns = (runs + recentRuns).prefix(50).map { $0 }
        for run in runs {
            let routine = routines.first(where: { $0.id == run.routineId })
            // A custom routine set not to notify posts nothing; its result is in the Routines inbox and a draft in Pending Approvals.
            if routine?.custom?.notify == false { continue }
            // A run that landed in `pending_approval` and whose routine does NOT have
            // `autoApproveWriteActions` set will sit untouched in Pending Approvals
            // (`executeIfAutoApproved` below skips it) -- the user hasn't approved
            // anything yet, so the notification must not preview the drafted content
            // (`run.outputSummary`, e.g. the drafted email/event text); it should just
            // point them at Pending Approvals. A run whose routine DOES auto-approve is
            // about to be executed for real by `executeIfAutoApproved`/
            // `executeWriteAction` moments after this tick, so it keeps the normal
            // output-summary notification.
            let needsApproval = run.status == "pending_approval" && routine?.autoApproveWriteActions != true
            let prepKey = routine?.template == "meeting_prep" ? TodayLogic.prepKey(runOutputJson: run.outputJson) : nil
            if let prepKey {
                // Once per brief on this Mac: a copy of it that syncs in later must not post again.
                guard !Self.prepWasNotified(prepKey) else { continue }
                Self.markPrepNotified(prepKey)
            }
            postNotification(for: run, routineName: routine?.name, needsApproval: needsApproval, prepKey: prepKey)
        }
    }

    // MARK: - Prep ready for briefs from another device

    /// Brief keys this Mac has posted "Prep ready" for, with when (unix ms). Local to this Mac.
    private static let notifiedPrepKeysKey = "com.mpointer.kestrel.notifiedPrepKeys"
    /// Keys older than this are dropped: their meetings are long over.
    private static let notifiedPrepKeepMs: Int64 = 7 * 24 * 60 * 60 * 1000
    /// Only a brief prepared this recently is announced after a sync, so the first sync on a new
    /// Mac (or after an update) doesn't post a backlog of briefs the user already saw elsewhere.
    private static let syncedPrepFreshMs: Int64 = 30 * 60 * 1000

    private static func prepWasNotified(_ key: String, defaults: UserDefaults = .standard) -> Bool {
        (defaults.dictionary(forKey: notifiedPrepKeysKey) as? [String: Int64])?[key] != nil
    }

    private static func markPrepNotified(_ key: String, defaults: UserDefaults = .standard, now: Date = Date()) {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        var keys = (defaults.dictionary(forKey: notifiedPrepKeysKey) as? [String: Int64]) ?? [:]
        keys = keys.filter { $0.value >= nowMs - notifiedPrepKeepMs }
        keys[key] = nowMs
        defaults.set(keys, forKey: notifiedPrepKeysKey)
    }

    /// The meeting start a Meeting Prep run's output JSON names, in unix ms.
    nonisolated static func prepStartUnixMs(runOutputJson: String) -> Int64? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(runOutputJson.utf8)) as? [String: Any],
              let start = object["start_unix_ms"] as? NSNumber else { return nil }
        return start.int64Value
    }

    /// After a content sync: posts "Prep ready" for each brief another device prepared, when its
    /// meeting has not started, this Mac has not posted it before, and Meeting Prep is on here.
    /// A brief this Mac made itself is announced by the tick (`handleCompletedRuns`).
    func announceSyncedPrep(store: CoreMemoryStore) {
        CoreMemoryStore.accessQueue.async { [weak self] in
            let prepRoutines = (store.listRoutines() ?? []).filter { $0.template == "meeting_prep" }
            guard let routine = prepRoutines.first(where: \.enabled) else { return }
            let ids = Set(prepRoutines.map(\.id))
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            let due: [(run: CoreRoutineRun, key: String)] = (store.recentRoutineRuns(limit: 50) ?? []).compactMap { run in
                guard ids.contains(run.routineId), run.status == "success", run.originDeviceId != nil,
                      run.ranAtUnixMs >= nowMs - RoutineScheduler.syncedPrepFreshMs,
                      let key = TodayLogic.prepKey(runOutputJson: run.outputJson),
                      let start = RoutineScheduler.prepStartUnixMs(runOutputJson: run.outputJson), start > nowMs,
                      store.meetingPrep(key: key)?.brief != nil
                else { return nil }
                let plain = CoreRoutineRun(
                    id: run.id, routineId: run.routineId, ranAtUnixMs: run.ranAtUnixMs, status: run.status,
                    outputSummary: run.outputSummary, outputJson: run.outputJson
                )
                return (plain, key)
            }
            guard !due.isEmpty else { return }
            DispatchQueue.main.async {
                guard let self else { return }
                for item in due where !Self.prepWasNotified(item.key) {
                    Self.markPrepNotified(item.key)
                    self.postNotification(for: item.run, routineName: routine.name, needsApproval: false, prepKey: item.key)
                }
            }
        }
    }

    /// A Meeting Prep run's notification (`prepKey` set) shows even with Whimbrel in front and opens its brief.
    private func postNotification(for run: CoreRoutineRun, routineName: String?, needsApproval: Bool, prepKey: String?) {
        let content = UNMutableNotificationContent()
        // The routine's own name, not a hardcoded one -- there are three templates now
        // (Daily Brief, Focus Time, EOD Recap), so a fixed "Daily Brief" title mislabels
        // two of them, including the approval prompts this feature exists to surface.
        content.title = routineName ?? "Routines"
        content.body = needsApproval ? String(localized: "Needs your approval") : run.displaySummary
        content.sound = .default
        var identifier = "routine-run-\(run.id)"
        if let prepKey {
            content.userInfo = [NotificationClickHandler.prepKeyInfo: prepKey]
            identifier = NotificationClickHandler.prepIdentifierPrefix + String(run.id)
        }
        let request = UNNotificationRequest(identifier: identifier, content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { [weak self] error in
            if let error {
                self?.log.error("Failed to post routine notification: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    /// Resolves the access token for one specific connected account's helper — `email:
    /// nil` (no default set yet, or `PendingApprovalsView` was given no selection) or an
    /// email with no matching helper both resolve to `nil`, same "no usable token"
    /// signal `executeWriteAction` already treats as an auth failure to retry later.
    /// Exposed (not `private`) so the Pending Approvals UI's manual "Approve" button can
    /// resolve tokens for whichever account the user picked, via the same real path this
    /// scheduler's own auto-approve dispatch uses.
    func resolveAccessTokens(calendarEmail: String?, gmailEmail: String?) async -> (calendarToken: String?, gmailToken: String?) {
        let calendarHelper = calendarEmail.flatMap { calendarConnectorState?.oauthHelper(forEmail: $0) }
        let gmailHelper = gmailEmail.flatMap { gmailConnectorState?.oauthHelper(forEmail: $0) }
        let calendarToken = await Self.fetchAccessToken(from: calendarHelper, requiredScope: Self.calendarWriteScope, log: log)
        let gmailToken = await Self.fetchAccessToken(from: gmailHelper, requiredScope: Self.gmailWriteScope, log: log)
        return (calendarToken, gmailToken)
    }

    static func fetchAccessToken(from helper: GoogleOAuthHelper?, requiredScope: String, log: Logger) async -> String? {
        guard let helper else { return nil }
        do {
            return try await helper.validAccessToken(requiringGrantedScope: requiredScope)
        } catch let GoogleOAuthError.insufficientScope(required, granted) {
            log.error(
                "OAuth grant is missing a required scope (need \(required, privacy: .public), have \(granted, privacy: .public)) -- reconnect this account in Settings to re-consent; drafts stay pending until then"
            )
            return nil
        } catch {
            return nil
        }
    }

    private func executeIfAutoApproved(
        _ pendingRuns: [CoreRoutineRun], routines: [CoreRoutine], store: CoreMemoryStore, calendarToken: String?, gmailToken: String?
    ) async {
        for run in pendingRuns where run.status == "pending_approval" {
            guard let routine = routines.first(where: { $0.id == run.routineId }), routine.autoApproveWriteActions else { continue }
            await executeWriteAction(runId: run.id, store: store, calendarToken: calendarToken, gmailToken: gmailToken)
        }
    }

    /// Atomically CLAIMS the pending run's drafted write-action payload, executes it
    /// against the real connector (Calendar's `create_event` for a calendar draft,
    /// Gmail's `send_email` for an email draft), and reports the real outcome back to
    /// the core. Three phases, per ADR 0001 (core/api::write_action, M3.0 Task 7):
    /// `planWriteAction` claims and builds the connector call under the store queue;
    /// the MCP round trip below runs with no store access; `settleWriteAction` records
    /// the outcome under the store queue.
    ///
    /// The claim (a single atomic conditional `UPDATE ... RETURNING` in Rust) is what
    /// makes this safe to invoke concurrently for the same run: `accessQueue` serializes
    /// the FFI calls but NOT the slow MCP round trip between them, so only the caller
    /// that wins the claim gets a plan; any other gets `.notClaimable` and returns.
    /// Shared by this scheduler's auto-approve path AND the Pending Approvals UI's
    /// "Approve" button.
    ///
    /// `calendarToken`/`gmailToken` are pre-resolved by the caller
    /// (`resolveAccessTokens`); a `nil` token is the signal that the connector call would
    /// fail because the OAuth token is expired/invalid/unavailable, and leaves the run
    /// `PendingApproval` so the draft survives to retry once the user reconnects.
    /// Likewise a failure before `callTool` (Node.js missing, the connector script
    /// missing, spawn/handshake failure) never reached Google and is retryable. Only a
    /// `callTool` failure -- Google's API itself rejected the request -- is terminal.
    /// Returns a user-facing message when the run is left pending for a reason the
    /// caller should surface; `nil` on success, on a terminal failure (already
    /// recorded), or when the run simply wasn't claimable.
    @discardableResult
    func executeWriteAction(runId: Int64, store: CoreMemoryStore, calendarToken: String?, gmailToken: String?) async -> String? {
        let plan: CoreWriteActionPlan
        switch await Self.withStoreAccess({ store.planWriteAction(runId: runId) }) {
        case .notClaimable, .none:
            log.log("executeWriteAction: run \(runId) wasn't claimable -- already claimed by another approval, finalized, or rejected")
            return nil
        case .undecodable:
            log.error("executeWriteAction: couldn't decode pending action JSON for run \(runId); finalized as failed")
            await refreshPendingApprovals(store: store)
            return nil
        case .refused, .handedOff:
            // Core finalized the run itself and nothing goes to a connector: a custom routine's action that is not an
            // email draft (refused), or an email draft the person opened in Gmail (handed off).
            await refreshPendingApprovals(store: store)
            return nil
        case let .planned(p):
            plan = p
        }

        let token = plan.connector == "google-calendar" ? calendarToken : gmailToken
        let outcome: CoreWriteActionOutcome
        if let token {
            outcome = await Self.performToolCall(plan: plan, accessToken: token)
        } else {
            log.log("executeWriteAction: no usable \(plan.connector, privacy: .public) access token for run \(runId) (missing, unrefreshable, or granted without the required scope -- reconnect in Settings) -- leaving pending for retry")
            outcome = .noToken
        }
        if case let .retryableFailure(reason) = outcome {
            log.log("executeWriteAction: run \(runId) hit a retryable failure (\(reason, privacy: .public)) -- leaving pending for retry")
        }

        let settled = await Self.withStoreAccess { store.settleWriteAction(runId: runId, plan: plan, outcome: outcome) }
        if settled?.finalized ?? false {
            await refreshPendingApprovals(store: store)
        }
        return settled?.userMessage
    }

    private func refreshPendingApprovals(store: CoreMemoryStore) async {
        pendingApprovals = await Self.withStoreAccess { store.pendingApprovals() } ?? []
    }

    /// Every `CoreMemoryStore` FFI call must be serialized through
    /// `CoreMemoryStore.accessQueue` (its own doc comment) -- never `.sync` from this
    /// `@MainActor` scheduler, which would block the main thread on the same queue
    /// background work also uses. Bridges that queue-based access into `async`/`await`
    /// via a one-shot continuation, matching this method's callers' needs exactly.
    private static func withStoreAccess<T>(_ work: @escaping () -> T) async -> T {
        await withCheckedContinuation { continuation in
            CoreMemoryStore.accessQueue.async {
                continuation.resume(returning: work())
            }
        }
    }

    /// The MCP round trip for one planned action, mirroring
    /// `CalendarConnectorState.performMcpRoundTrip`'s spawn/connect/callTool/disconnect
    /// pattern. Everything before `callTool` is local (spawn, handshake, tool discovery)
    /// and a failure there is retryable; `callTool` is the one step that reaches
    /// Google, so its failure is the terminal case. No store access anywhere here.
    /// Internal (with `fetchAccessToken`) so `GmailSelfSend` sends through the same path.
    static func performToolCall(plan: CoreWriteActionPlan, accessToken: String) async -> CoreWriteActionOutcome {
        await Task.detached(priority: .userInitiated) {
            let connectorLabel = plan.connector == "google-calendar" ? "Calendar" : "Gmail"
            guard let nodePath = McpNodeLocator.nodeExecutablePath() else {
                return .retryableFailure(reason: "Node.js isn't installed on this Mac.")
            }
            let scriptPath = plan.connector == "google-calendar" ? McpNodeLocator.calendarConnectorScriptPath() : McpNodeLocator.gmailConnectorScriptPath()
            guard let scriptPath else {
                return .retryableFailure(reason: String(localized: "The \(connectorLabel) connector's files weren't found in this build."))
            }
            guard let host = McpHost() else {
                return .retryableFailure(reason: "Couldn't start the connector host.")
            }
            let args = McpNodeLocator.nodeNeedsEnvWrapper(resolvedPath: nodePath) ? ["node", scriptPath] : [scriptPath]
            guard let connectorId = host.connect(command: nodePath, args: args, env: [(plan.tokenEnv, accessToken)]) else {
                return .retryableFailure(reason: "Couldn't start the \(connectorLabel) connector process.")
            }
            defer { host.disconnect(connectorId: connectorId) }

            guard host.listTools(connectorId: connectorId)?.contains(where: { $0.name == plan.tool }) == true else {
                return .retryableFailure(reason: "Connected, but the connector didn't report its expected capability.")
            }
            guard let resultText = host.callTool(connectorId: connectorId, toolName: plan.tool, argumentsJSON: plan.argsJson) else {
                // The connector's own words (Google's status and error code), so the failure says why.
                return .terminalFailure(reason: host.lastError)
            }
            return .success(resultJson: resultText)
        }.value
    }
}

/// Why a scheduled check could not run routines, and when the run of such checks began.
struct RoutineTickProblem: Equatable {
    enum Kind: Equatable {
        /// A client delete or expiry holds the pause (`whimbrel_client_job_begin` said no).
        case paused
        /// Core gave no answer to the check (a database error or a malformed call).
        case failed
        /// The scheduler has no database to check.
        case noStore
    }

    let kind: Kind
    /// The first check in a row with this problem.
    let since: Date
    /// The database's own error from the latest check, in English, when the check failed on it (#1273).
    var databaseDetail: String?
    /// How many checks in a row had it, counted up to 2 (enough for `isShown`).
    var checks: Int = 1

    /// Whether the app shows it. A pause shows from the second check in a row, so a client delete that ends within a
    /// minute shows nothing; the other problems show at once.
    var isShown: Bool { kind != .paused || checks >= 2 }

    /// The problem one check shows: none after a check that ran (or that waited for the person's own model request,
    /// `tick == nil`) unless Meeting Prep's check failed.
    static func kind(tick: CoreTickOutcome?, prepFailed: Bool) -> Kind? {
        switch tick {
        case .paused: .paused
        case .failed: .failed
        case .ran, nil: prepFailed ? .failed : nil
        }
    }

    /// The problem after one more check: cleared by a check with none, kept (with its start, one more check counted)
    /// while the same one repeats, restarted when it changes.
    static func next(current: RoutineTickProblem?, kind: Kind?, detail: String? = nil, now: Date) -> RoutineTickProblem? {
        guard let kind else { return nil }
        if var current, current.kind == kind {
            current.checks = min(current.checks + 1, 2)
            current.databaseDetail = detail
            return current
        }
        return RoutineTickProblem(kind: kind, since: now, databaseDetail: detail)
    }

    /// The database's error a failed check returned, or nil for any other outcome or failure.
    static func databaseDetail(tick: CoreTickOutcome?) -> String? {
        guard case let .failed(kind, detail)? = tick, kind == "db" else { return nil }
        let line = detail.trimmingCharacters(in: .whitespacesAndNewlines)
        return line.isEmpty ? nil : line
    }
}

/// Why scheduled checks skipped one due routine (#1273), from the first check in a row that skipped it.
struct RoutineSkipNote: Equatable {
    /// The latest check's reason.
    var reason: CoreSkipReason
    /// The first check in a row that skipped it.
    let since: Date

    /// The skips after one more check. A check that ran keeps exactly the routines it skipped (each with its first
    /// time); one that paused, failed or waited (`nil`) says nothing new, so they stay as they were.
    static func next(current: [Int64: RoutineSkipNote], tick: CoreTickOutcome?, now: Date) -> [Int64: RoutineSkipNote] {
        guard case let .ran(_, skipped)? = tick else { return current }
        var next: [Int64: RoutineSkipNote] = [:]
        for skip in skipped {
            next[skip.routineId] = RoutineSkipNote(reason: skip.reason, since: current[skip.routineId]?.since ?? now)
        }
        return next
    }
}

/// The cloud runner's inputs to a routine tick: the templates flagged "Run in the cloud", whether the runner's
/// heartbeat is fresh (`CloudRoutineSettings`, `CoreMemoryStore.cloudRunnerFresh`) and each template's synced
/// ready-by "HH:MM" (core counts this Mac's grace from it).
struct RoutineCloudPolicy: Equatable {
    let templates: [String]
    let runnerFresh: Bool
    var readyBy: [String: String] = [:]

    static let none = RoutineCloudPolicy(templates: [], runnerFresh: false)
}
