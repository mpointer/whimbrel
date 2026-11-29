import Foundation
import OSLog

/// What one pull round needs. Lives only in memory; `description` hides the secrets so a
/// stray `\(credentials)` can never log them.
struct SyncCredentials: CustomStringConvertible {
    let tursoToken: String
    let tursoDatabaseUrl: String
    let groupKeyBase64: String
    /// This device's public key, the Mac's device-id convention.
    let deviceId: String

    var description: String { "SyncCredentials(redacted)" }
}

/// Where the Turso token comes from: `EnrollmentModel` (faked in tests).
@MainActor
protocol SyncCredentialSource: AnyObject {
    func syncCredentials() -> SyncCredentials?
    func renewIfDue(afterFailure: Bool, force: Bool) async
}

/// The local store seam (faked in tests). Calls block; `SyncModel` runs them off main.
protocol MeetingSyncStore: AnyObject {
    func pullOnly(_ credentials: SyncCredentials, captureWindowDays: Int32) -> Bool
    /// The last pull stopped with rows still on the relay (`whimbrel_sync_content_more_to_pull`).
    func moreToPull() -> Bool
    /// A new phone pulls newest first (#572): older history is still on its way
    /// (`whimbrel_sync_content_older_history_loading`). Kept in the store, so it holds across relaunches.
    func olderHistoryLoading() -> Bool
    func groupedMeetingCount() -> Int?
    func lastSyncError() -> String?
    /// Other devices that have not announced client deletes yet (`whimbrel_client_pending_devices_json`,
    /// stored by the pull-only round); nil when not measured yet.
    func devicesStillToUpdate() -> Int?
    /// The core's per-peer stats for the last pull, as JSON (`whimbrel_sync_content_last_pull_stats`); nil when unknown.
    func lastPullStats() -> String?
}

extension MeetingSyncStore {
    func devicesStillToUpdate() -> Int? { nil }
    /// The core's per-peer stats for the last pull, as JSON (`whimbrel_sync_content_last_pull_stats`); nil when unknown.
    func lastPullStats() -> String? { nil }
}

/// Reads the last pull's stats to tell a pull that changed rows from a no-op.
enum PullChange {
    /// False only when every peer fetched nothing, applied nothing, touched no gap and left its pending count
    /// alone. Anything unreadable counts as changed: a format change costs a reload, never a stale screen.
    static func mayHaveChanged(stats: String?) -> Bool {
        guard let stats, !stats.isEmpty, let data = stats.data(using: .utf8),
              let peers = (try? JSONSerialization.jsonObject(with: data)) as? [Any] else { return true }
        for entry in peers {
            guard let peer = entry as? [String: Any], let fetched = peer["fetched"] as? Int else { return true }
            if fetched > 0 { return true }
            if (peer["applied"] as? Int ?? 0) > 0 || (peer["gap_fetched"] as? Int ?? 0) > 0 { return true }
            if peer["gap_opened"] as? Bool == true || peer["gap_closed_peer_gone"] as? Bool == true { return true }
            if peer["pending_before"] as? Int != peer["pending_after"] as? Int { return true }
        }
        return false
    }
}

extension CoreMemoryStore: MeetingSyncStore {
    func pullOnly(_ credentials: SyncCredentials, captureWindowDays: Int32) -> Bool {
        setDeviceId(credentials.deviceId)
        return syncContentPullOnly(tursoURL: credentials.tursoDatabaseUrl, tursoToken: credentials.tursoToken,
                                   groupKeyBase64: credentials.groupKeyBase64, deviceId: credentials.deviceId,
                                   captureWindowDays: captureWindowDays)
    }

    func groupedMeetingCount() -> Int? { groupedMeetingCount(limit: 200) }
    func moreToPull() -> Bool { whimbrel_sync_content_more_to_pull() }
    func olderHistoryLoading() -> Bool { whimbrel_sync_content_older_history_loading(handle) }
    func lastSyncError() -> String? { Self.lastSyncContentError() }
    func devicesStillToUpdate() -> Int? { clientPendingDevices() }
    func lastPullStats() -> String? {
        guard let stats = whimbrel_sync_content_last_pull_stats() else { return nil }
        defer { whimbrel_core_free_string(stats) }
        return String(cString: stats)
    }
}

/// The core's settings calls. They use no store handle, so a round trip never holds the
/// store queue.
struct CoreSettingsPuller: SettingsPulling {
    func iterate(credentials: SyncCredentials, localJSON: String) -> [String: PulledSettingsField]? {
        CoreMemoryStore.syncSettingsIteration(tursoURL: credentials.tursoDatabaseUrl, tursoToken: credentials.tursoToken,
                                              groupKeyBase64: credentials.groupKeyBase64, localJSON: localJSON)
    }

    func applyPlan(pulled: [String: PulledSettingsField], localTimestamps: [String: Int64], apiKeySyncEnabled: [String: Bool]) -> [PulledSettingsField]? {
        CoreMemoryStore.syncSettingsApplyPlan(pulled: pulled, localTimestamps: localTimestamps, apiKeySyncEnabled: apiKeySyncEnabled)
    }
}

/// The phone's pull-only content sync (docs/15-mobile-app-design.md §5.1): once approved
/// and in the foreground, pulls now and then every minute, backing off on failures like
/// the Mac's `ContentSyncCoordinator`, and shows the synced meeting count. No background
/// work in M4.0: the shell calls `stop()` when the app leaves the foreground.
@MainActor
final class SyncModel: ObservableObject {
    @Published private(set) var meetingCount: Int?
    @Published private(set) var isSyncing = false
    @Published private(set) var lastSyncedAt: Date?
    @Published private(set) var lastError: String?
    /// Bumped after every pull that succeeded and when the store is reset, so screens know to
    /// reload what they read from the replica.
    @Published private(set) var readRevision = 0
    /// Older history is still being pulled (#572); the sync line says so under it.
    @Published private(set) var olderHistoryLoading = false
    /// Other devices that still need an update before they apply client deletes (nil: not known yet).
    /// The phone never starts a delete; it only says so under the sync line.
    @Published private(set) var devicesStillToUpdate: Int?
    var updateNeeded: Bool { (devicesStillToUpdate ?? 0) > 0 }

    /// Screen captures older than this aren't pulled (the user's M4.0 decision).
    static let captureWindowDays: Int32 = 30

    /// Set once opened (nil too if opening failed); `openStore` runs once, on the store queue.
    private var store: MeetingSyncStore?
    private var openStore: (() -> MeetingSyncStore?)?
    /// Kept so `reset()` can arm a lazy re-open for the next enrollment.
    private var reopenStore: (() -> MeetingSyncStore?)?
    /// A reset asked for while a round was in flight: runs when that round ends.
    private var pendingReset: (() -> Void)?
    private weak var credentials: SyncCredentialSource?
    /// Set by the app; nil (tests) skips the settings pull.
    var settingsPuller: SettingsPulling?
    private let sleep: (UInt64) async throws -> Void
    private let queue = DispatchQueue(label: "com.mpointer.whimbrel.mobile.store", qos: .userInitiated)
    private let log = Logger(subsystem: "com.mpointer.whimbrel.mobile", category: "content-sync")
    private var consecutiveFailures = 0
    /// The last good round left rows behind: the next comes after the catch-up gap, not a minute.
    /// The background refresh reads it to pull again (#572).
    private(set) var moreToPull = false
    /// The local day of the last revision bump after a pull; a new day bumps once even if the pull applied nothing.
    private var revisionDay: Date?
    /// The clock, settable so tests can cross midnight.
    var now: () -> Date = Date.init
    /// Run once the round in flight ends (`holdForRoundInFlight`).
    private var roundEndHandlers: [() -> Void] = []
    /// The running cadence loop, if any. Exposed so tests can await it.
    private(set) var loopTask: Task<Void, Never>?

    init(
        store: MeetingSyncStore?,
        credentials: SyncCredentialSource,
        sleep: @escaping (UInt64) async throws -> Void = { try await Task.sleep(nanoseconds: $0 * 1_000_000_000) }
    ) {
        self.store = store
        self.credentials = credentials
        self.sleep = sleep
    }

    /// Opens the store (runs migrations) on the store queue at the first sync instead of
    /// on the main thread at launch; the UI shows "Syncing…" meanwhile.
    init(
        openStore: @escaping () -> MeetingSyncStore?,
        credentials: SyncCredentialSource,
        sleep: @escaping (UInt64) async throws -> Void = { try await Task.sleep(nanoseconds: $0 * 1_000_000_000) }
    ) {
        self.openStore = openStore
        self.reopenStore = openStore
        self.credentials = credentials
        self.sleep = sleep
    }

    func start() {
        guard loopTask == nil else { return }
        loopTask = Task { [weak self] in
            while let self, !Task.isCancelled {
                await self.syncNow()
                let delay = SyncTiming.nextDelaySeconds(consecutiveFailures: self.consecutiveFailures, moreToPull: self.moreToPull)
                do { try await self.sleep(delay) } catch { break }
            }
            if !Task.isCancelled { self?.loopTask = nil }
        }
    }

    func stop() {
        loopTask?.cancel()
        loopTask = nil
    }

    /// The phone was removed from the account: stop, wait out a round in flight, release the
    /// store (its deinit closes the handle, so the caller can delete the directory) and forget
    /// what was shown. The next sync re-opens a fresh store.
    /// `cleanup` runs once the store is released (delete the directory there). Never waits:
    /// the revoke is usually found by a round's own `renewIfDue`, so waiting would deadlock;
    /// during a round the reset is deferred to that round's end.
    func reset(then cleanup: @escaping () -> Void) {
        stop()
        if isSyncing {
            pendingReset = cleanup
            return
        }
        store = nil
        openStore = reopenStore
        meetingCount = nil
        lastSyncedAt = nil
        lastError = nil
        consecutiveFailures = 0
        moreToPull = false
        olderHistoryLoading = false
        devicesStillToUpdate = nil
        readRevision += 1
        cleanup()
    }

    /// One pull round. `manual` (the Sync now button) may re-authenticate inside the
    /// automatic retry floor when there's no token yet.
    func syncNow(manual: Bool = false) async {
        guard !isSyncing else { return }
        isSyncing = true
        defer {
            isSyncing = false
            if let cleanup = pendingReset {
                pendingReset = nil
                reset(then: cleanup)
            }
            let handlers = roundEndHandlers
            roundEndHandlers = []
            handlers.forEach { $0() }
        }
        if let open = openStore {
            openStore = nil
            store = await withCheckedContinuation { continuation in
                queue.async { continuation.resume(returning: open()) }
            }
            // Screens that asked before the store existed got nothing: have them read again.
            readRevision += 1
        }
        guard let store else {
            lastError = String(localized: "This iPhone's local storage is unavailable.")
            return
        }
        if meetingCount == nil {
            // First round on this store: a relaunch shows a gap left open before the pull ends.
            meetingCount = await run(store) { $0.groupedMeetingCount() }
            olderHistoryLoading = await run(store) { $0.olderHistoryLoading() }
        }

        await credentials?.renewIfDue(afterFailure: false, force: manual)
        let wipeEpoch = PhoneSettingsSync.currentWipeEpoch
        guard let current = credentials?.syncCredentials() else {
            consecutiveFailures += 1
            lastError = String(localized: "Couldn't reach the server. Will retry automatically.")
            return
        }
        let ok = await run(store) { $0.pullOnly(current, captureWindowDays: Self.captureWindowDays) }
        moreToPull = ok ? await run(store) { $0.moreToPull() } : false
        // Read after a failed round too: the open gap is kept in the store, so it is still loading.
        let olderNow = await run(store) { $0.olderHistoryLoading() }
        let olderChanged = olderNow != olderHistoryLoading
        olderHistoryLoading = olderNow
        if ok {
            consecutiveFailures = 0
            lastError = nil
            let stamp = now()
            lastSyncedAt = stamp
            // Screens reload only when the pull may have changed what they read (or the day rolled over, which
            // moves "today"); a pull that fetched nothing leaves them, and the reminder plan, alone.
            let stats = await run(store) { $0.lastPullStats() }
            let day = Calendar.current.startOfDay(for: stamp)
            if PullChange.mayHaveChanged(stats: stats) || olderChanged || day != revisionDay {
                revisionDay = day
                readRevision += 1
            }
            meetingCount = await run(store) { $0.groupedMeetingCount() } ?? meetingCount
            devicesStillToUpdate = await run(store) { $0.devicesStillToUpdate() }
            // Keys and routing for Ask: off the store queue and the main actor (a network round
            // trip). Never fails the round.
            if let puller = settingsPuller {
                await Task.detached(priority: .utility) {
                    PhoneSettingsSync(puller: puller, defaults: .standard, keys: PhoneKeyStore()).pullOnce(credentials: current, epoch: wipeEpoch)
                }.value
            }
        } else {
            consecutiveFailures += 1
            // The core's cause can name the database host: private in the log, never shown.
            let cause = await run(store) { $0.lastSyncError() } ?? "unknown"
            log.error("pull failed (\(self.consecutiveFailures, privacy: .public) in a row): \(cause, privacy: .private)")
            lastError = String(localized: "Couldn't sync. Will retry automatically.")
            await credentials?.renewIfDue(afterFailure: true, force: false)
        }
    }

    /// Keeps the app running while the round in flight finishes after it leaves the foreground
    /// (#572), so a long catch-up round isn't cut short. `begin` starts the system's background
    /// task, calling its argument on expiry, and returns nil when refused; `end` ends it. The
    /// task ends exactly once: when the round ends or when it expires, whichever comes first.
    /// Does nothing when no round is running.
    func holdForRoundInFlight<ID>(begin: (@escaping () -> Void) -> ID?, end: @escaping (ID) -> Void) {
        guard isSyncing else { return }
        var id: ID?
        var ended = false
        let finish = {
            guard !ended, let held = id else { return }
            ended = true
            end(held)
        }
        id = begin { finish() }
        guard id != nil else { return }
        roundEndHandlers.append(finish)
    }

    /// Reads the replica for a screen: runs `body` on the store queue, off the main thread.
    /// Nil when the store is not open (not yet synced, or wiped) or cannot be read.
    func read<T>(_ body: @escaping (PhoneReadStore) -> T) async -> T? {
        guard let store = store as? PhoneReadStore else { return nil }
        return await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: body(store)) }
        }
    }

    /// Runs a blocking store call on the serial store queue.
    private func run<T>(_ store: MeetingSyncStore, _ body: @escaping (MeetingSyncStore) -> T) async -> T {
        await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: body(store)) }
        }
    }
}
