import Foundation
import OSLog

/// Runs hosted backups on this Mac's schedule (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, task c1).
/// The rules are core's (`whimbrel_backup_decide`): a verified backup within 20 hours means nothing is due, on power, awake,
/// room on the disk, at most 6 attempts a day, a backoff after a failure. This class only reads this Mac's facts, asks
/// core, and runs the backup off the main thread and off the store's queue (the library opens its own connection).
///
/// Shaped like `RetentionScheduler`: a timer, a first look shortly after launch, one `tick`. A tick is also what a wake
/// from a long sleep does: it finds a backup due and runs one, not one per missed day.
///
/// What it keeps lives in the library's `kv` under `backup:` keys, so it survives a restart: `enabled`, `key_confirmed`,
/// `last_verified_at`, `last_attempt`, `attempts_today` with `attempts_day`, `failures_in_row`, `last_failure_code`,
/// `last_failure_message`, `paused`, `paused_progress` and `owed_removal` ("Remove from backups too", #1307). Nothing here
/// logs a token, a key or a session.
@MainActor
final class BackupScheduler: ObservableObject {
    /// What this scheduler needs from the app. Tests give fakes; `AppState` gives the live ones.
    struct Environment {
        var engine: BackupEngine
        var now: () -> Date
        var kvGet: (String) async -> String?
        var kvSet: (String, String?) async -> Void
        /// A fresh ID token and the device key, or nil when sync is not signed in.
        var credentials: () async -> BackupCredentials?
        /// The sync group key (32 bytes), or nil when it is not on this Mac.
        var groupKey: () -> Data?
        var libraryKey: () -> Data?
        var onAC: () -> Bool
        /// Real sleep only (a locked screen on power is not asleep).
        var asleep: () -> Bool
        var metered: () -> Bool
        var freeDiskBytes: () -> Int64
        var libraryPath: String
        var scratchDirectory: String
        var deviceId: String
        var deviceName: () -> String
        var appVersion: String
    }

    enum Phase: Equatable {
        case idle
        /// A backup is running. `manual` is "Back up now".
        case running(manual: Bool)
        /// "Remove from backups too": every backup of the account is being deleted on the server.
        case removing
    }

    static let initialDelaySeconds: TimeInterval = 60
    static let pollIntervalSeconds: TimeInterval = 15 * 60
    /// The status is read again after this long without a reason to (a run, the card opening).
    static let statusMaxAgeSeconds: TimeInterval = 60 * 60

    @Published private(set) var phase: Phase = .idle
    @Published private(set) var progress: BackupProgress?
    @Published private(set) var runStartedAt: Date?
    /// The library's size (file and log) while a run goes: the "of 400 MB" in the card.
    @Published private(set) var totalBytes: Int64 = 0
    @Published private(set) var state = BackupSchedulerState()
    /// "Pause" was pressed on the first backup; the scheduler waits for "Resume".
    @Published private(set) var paused = false
    /// How far the first backup got when it was paused, in the same bytes as `totalBytes`.
    @Published private(set) var pausedAtBytes: Int64?
    @Published private(set) var pausedTotalBytes: Int64?
    /// Why the last look decided not to run (nil when it ran or nothing is due).
    @Published private(set) var lastWait: BackupWait?
    @Published private(set) var lastFailure: BackupFailure?
    /// The last run found another computer holding the upload slot.
    @Published private(set) var busyElsewhere = false
    @Published private(set) var status: BackupServerStatus?
    @Published private(set) var statusFailure: BackupFailure?
    @Published private(set) var statusAt: Date?

    private let log = Logger(subsystem: "com.mpointer.kestrel", category: "backup-scheduler")
    private var env: Environment
    private var initialTimer: Timer?
    private var repeatingTimer: Timer?
    private var cancel: BackupCancel?
    private var runTask: Task<Void, Never>?
    /// After a removal that did not finish, the next try waits until then (in memory: a restart tries at once).
    private var removalNotBefore: Date?

    init(environment: Environment) {
        env = environment
    }

    // MARK: Timer

    func start() {
        stop()
        initialTimer = Timer.scheduledCoalescedTimer(withTimeInterval: Self.initialDelaySeconds, repeats: false) { [weak self] _ in
            Task { @MainActor in
                await self?.tick()
                self?.scheduleRepeating()
            }
        }
    }

    private func scheduleRepeating() {
        repeatingTimer?.invalidate()
        repeatingTimer = Timer.scheduledCoalescedTimer(withTimeInterval: Self.pollIntervalSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in await self?.tick() }
        }
    }

    func stop() {
        initialTimer?.invalidate()
        initialTimer = nil
        repeatingTimer?.invalidate()
        repeatingTimer = nil
    }

    // MARK: Kv

    private enum Key {
        static let enabled = "backup:enabled"
        static let keyConfirmed = "backup:key_confirmed"
        static let lastVerified = "backup:last_verified_at"
        static let lastAttempt = "backup:last_attempt"
        static let attemptsToday = "backup:attempts_today"
        static let attemptsDay = "backup:attempts_day"
        static let failures = "backup:failures_in_row"
        static let failureCode = "backup:last_failure_code"
        static let failureMessage = "backup:last_failure_message"
        static let paused = "backup:paused"
        static let pausedProgress = "backup:paused_progress"
        static let lastTestRestore = "backup:last_test_restore"
        static let lastTestResult = "backup:last_test_result"
        static let owedRemoval = "backup:owed_removal"
    }

    /// Today's date as the day key the attempt count resets on (local time).
    static func dayKey(_ date: Date, calendar: Calendar = .current) -> String {
        let c = calendar.dateComponents([.year, .month, .day], from: date)
        return String(format: "%04d-%02d-%02d", c.year ?? 0, c.month ?? 0, c.day ?? 0)
    }

    private static func ms(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }

    /// Reads what the scheduler keeps from the library.
    func loadState() async {
        var s = BackupSchedulerState()
        s.enabled = await env.kvGet(Key.enabled) == "1"
        s.keyConfirmed = await env.kvGet(Key.keyConfirmed) == "1"
        s.lastVerifiedMs = await env.kvGet(Key.lastVerified).flatMap { Int64($0) }
        s.lastAttemptMs = await env.kvGet(Key.lastAttempt).flatMap { Int64($0) }
        s.failuresInRow = await env.kvGet(Key.failures).flatMap { Int($0) } ?? 0
        s.lastTestRestoreMs = await env.kvGet(Key.lastTestRestore).flatMap { Int64($0) }
        // The attempt count belongs to one local day.
        if await env.kvGet(Key.attemptsDay) == Self.dayKey(env.now()) {
            s.attemptsToday = await env.kvGet(Key.attemptsToday).flatMap { Int($0) } ?? 0
        }
        state = s
        paused = await env.kvGet(Key.paused) == "1"
        if let raw = await env.kvGet(Key.pausedProgress) {
            let parts = raw.split(separator: "/").compactMap { Int64($0) }
            if parts.count == 2 { (pausedAtBytes, pausedTotalBytes) = (parts[0], parts[1]) }
        } else {
            (pausedAtBytes, pausedTotalBytes) = (nil, nil)
        }
        if let code = await env.kvGet(Key.failureCode) {
            lastFailure = BackupFailure(code: code, message: await env.kvGet(Key.failureMessage) ?? "")
        } else {
            lastFailure = nil
        }
    }

    // MARK: Recovery key

    /// The recovery key was stored on the server and typed back (task c2): backups may start. The only place
    /// `key_confirmed` and `enabled` are set; nothing calls it before the server has the key.
    func recoveryKeySaved() async {
        await env.kvSet(Key.keyConfirmed, "1")
        await env.kvSet(Key.enabled, "1")
        state.keyConfirmed = true
        state.enabled = true
        await refreshStatus()
        await tick()
    }

    /// What the Recovery screen needs from this Mac to store the key: a fresh token and the sync group key.
    var recoveryCredentials: () async -> BackupCredentials? { env.credentials }
    var recoveryGroupKey: () -> Data? { env.groupKey }

    // MARK: Status

    /// Asks the server what it says about this account. Keeps the last good answer when it cannot be reached.
    func refreshStatus() async {
        guard let credentials = await env.credentials() else {
            statusFailure = BackupFailure(code: "signed_out", message: "not signed in")
            return
        }
        let engine = env.engine
        let result = await Task.detached(priority: .utility) { engine.status(credentials) }.value
        switch result {
        case .success(let s):
            status = s
            statusFailure = nil
            statusAt = env.now()
        case .failure(let f):
            statusFailure = f
        }
    }

    private func statusIsFresh() -> Bool {
        guard let at = statusAt else { return false }
        return env.now().timeIntervalSince(at) < Self.statusMaxAgeSeconds
    }

    /// Whether the server lets this computer upload at all.
    private var mayUpload: Bool {
        guard let s = status else { return false }
        return s.available && s.eligible && s.access == "full"
    }

    // MARK: Decisions

    private func conditions(scratchNeeded: Int64, signedIn: Bool) -> BackupConditions {
        BackupConditions(
            signedIn: signedIn, onAC: env.onAC(), asleep: env.asleep(), freeDiskBytes: env.freeDiskBytes(),
            scratchNeededBytes: scratchNeeded, metered: env.metered())
    }

    /// One look: runs a backup when core says one is due. Called by the timer, and by a wake.
    func tick() async {
        await look(manual: false, ignoringPause: false)
    }

    /// "Back up now": the same checks without the 20 hour rule, the power rule, the backoff and the daily limit.
    func backUpNow() async {
        await look(manual: true, ignoringPause: true)
    }

    /// What the server says when an account cannot upload (not on a plan with backups, not rolled out, storage full,
    /// too many computers). Such an account has no copy to make on the server; the library set aside beside it is the net.
    private static let noUploadCodes: Set<String> = ["not_available", "not_rolled_out", "storage_full", "retired_bytes", "too_many_computers"]

    /// The backup before a restore over this computer's library. True when a backup finished and verified after this call
    /// began, or when no upload is possible for this account (restore only, a lapsed plan, a plan without backups, or an
    /// answer from the server that says so): the library set aside whole beside the restored one is then the safety net.
    /// False for a genuine failure on an account that can upload (offline, a failed run, a run that never started).
    func backUpBeforeRestore() async -> Bool {
        // An owed removal goes first (the backup below would be removed by it); still owed means this cannot go on.
        if await removalOwed() {
            if await removeBackupsNow() { return false }
        }
        await loadState()
        await refreshStatus()
        if let status {
            if !mayUpload { return true }
        } else if let code = statusFailure?.code, Self.noUploadCodes.contains(code) {
            return true
        }
        let before = state.lastVerifiedMs ?? 0
        await backUpNow()
        await finished()
        guard phase == .idle else { return false }
        await loadState()
        if let code = lastFailure?.code, Self.noUploadCodes.contains(code) { return true }
        return lastFailure == nil && (state.lastVerifiedMs ?? 0) > before
    }

    /// "Resume" after a pause: a normal run.
    func resume() async {
        await look(manual: false, ignoringPause: true)
    }

    private func look(manual: Bool, ignoringPause: Bool) async {
        guard phase == .idle else { return }
        // An owed removal comes first, and while one is owed no backup starts: a backup made now could hold the deleted
        // client's text.
        if await lookForRemoval() { return }
        await loadState()
        if paused && !ignoringPause {
            lastWait = nil
            return
        }
        if !statusIsFresh() || status == nil { await refreshStatus() }
        guard mayUpload else {
            lastWait = nil
            return
        }
        let credentials = await env.credentials()
        let scratch = env.engine.scratchNeeded(library: env.libraryPath)
        let decision = env.engine.decide(
            now: env.now(), state: state, conditions: conditions(scratchNeeded: scratch, signedIn: credentials != nil), manual: manual)
        switch decision {
        case .wait(let reason):
            lastWait = reason
        case .run:
            lastWait = nil
            guard let credentials else { return }
            startRun(credentials: credentials, manual: manual, totalBytes: scratch)
        }
    }

    // MARK: Remove from backups too

    /// "Remove from backups too" is offered on a client delete: backups are on for this Mac with the key saved, and the
    /// server keeps backups for the account (a plan with them, or the grace after a lapse). Unknown offers nothing.
    var removalOffered: Bool {
        guard state.enabled, state.keyConfirmed, let status else { return false }
        return status.available && status.access != "none"
    }

    /// Reads what the offer needs: the saved state, and the server's answer when there is none recent.
    func loadForRemovalOffer() async {
        await loadState()
        if state.enabled && state.keyConfirmed && (!statusIsFresh() || status == nil) { await refreshStatus() }
    }

    /// A client was deleted with "Remove from backups too" ticked. The debt is written to the library before anything is
    /// sent, so a restart or an offline Mac still ends in the removal. False (nothing written) when hosted backups are not
    /// on for this Mac: there is nothing of ours on the server to remove.
    func oweRemoval() async -> Bool {
        guard await env.kvGet(Key.enabled) == "1", await env.kvGet(Key.keyConfirmed) == "1" else { return false }
        await env.kvSet(Key.owedRemoval, "1")
        removalNotBefore = nil
        return true
    }

    func removalOwed() async -> Bool {
        await env.kvGet(Key.owedRemoval) == "1"
    }

    /// Tries the owed removal now (no spacing), waits for it, and says whether it is still owed. A removal that went
    /// through starts the fresh backup of its own; this does not wait for that one.
    func removeBackupsNow() async -> Bool {
        if phase == .idle {
            removalNotBefore = nil
            _ = await lookForRemoval()
        }
        await finishedRemoval()
        return await removalOwed()
    }

    /// True while a removal is owed (the caller then starts nothing else). Starts it when it can run now.
    private func lookForRemoval() async -> Bool {
        guard await removalOwed() else { return false }
        guard phase == .idle else { return true }
        if let notBefore = removalNotBefore, env.now() < notBefore { return true }
        guard let credentials = await env.credentials(), env.groupKey() != nil else { return true }
        if !statusIsFresh() || status == nil { await refreshStatus() }
        // The server cannot be asked right now: stay owed.
        guard let status else { return true }
        if !status.available || status.access == "none" {
            // No plan with backups: nothing of ours is kept there to remove, so the debt is void.
            log.info("No hosted backups on this account, so the owed removal is dropped")
            await env.kvSet(Key.owedRemoval, nil)
            return false
        }
        startRemoval(credentials: credentials)
        return true
    }

    /// The most calls one removal makes: a big account needs several, and the cap keeps a server that never says "done"
    /// from looping for good.
    static let removalCallLimit = 50

    private func startRemoval(credentials: BackupCredentials) {
        phase = .removing
        let cancel = BackupCancel()
        self.cancel = cancel
        let engine = env.engine
        let limit = Self.removalCallLimit
        runTask = Task { [weak self] in
            let result = await Task.detached(priority: .utility) { () -> Result<Void, BackupFailure> in
                for _ in 0..<limit {
                    if cancel.isCancelled { return .failure(.cancelled) }
                    switch engine.removeAll(credentials) {
                    case .success(true): return .success(())
                    case .success(false): continue
                    case .failure(let failure): return .failure(failure)
                    }
                }
                return .failure(BackupFailure(code: "server_error", message: "the removal did not finish"))
            }.value
            await self?.finishRemoval(result)
        }
    }

    /// Its own ending: a removal never counts as a failed backup and never turns the menu bar red.
    private func finishRemoval(_ result: Result<Void, BackupFailure>) async {
        phase = .idle
        cancel = nil
        runTask = nil
        switch result {
        case .success:
            await env.kvSet(Key.owedRemoval, nil)
            // Nothing is left to be "last backed up" or "last tested": the card must not claim either.
            for key in [Key.lastVerified, Key.lastTestRestore, Key.lastTestResult] { await env.kvSet(key, nil) }
            await clearFailure()
            await loadState()
            await refreshStatus()
            // The fresh full backup, tonight's: here and now, unless backups are paused.
            await look(manual: true, ignoringPause: false)
        case .failure(let failure) where failure.code == BackupFailure.cancelled.code:
            break
        case .failure(let failure) where failure.code == "not_available" || failure.code == "not_rolled_out":
            log.info("No hosted backups on this account, so the owed removal is dropped")
            await env.kvSet(Key.owedRemoval, nil)
        case .failure(let failure):
            log.info("The backup removal did not finish (\(failure.code, privacy: .public)); it stays owed")
            let wait = failure.code == "recovery_paused" ? TimeInterval(failure.retryAfterSeconds ?? 600) : 300
            removalNotBefore = env.now().addingTimeInterval(wait)
        }
    }

    /// Waits for a removal that is going now, not for the backup it starts afterwards.
    private func finishedRemoval() async {
        while phase == .removing, let task = runTask { await task.value }
    }

    // MARK: Running

    private func startRun(credentials: BackupCredentials, manual: Bool, totalBytes: Int64) {
        guard let groupKey = env.groupKey() else {
            record(failure: BackupFailure(code: "no_group_key", message: "the sync key is not on this computer"))
            return
        }
        phase = .running(manual: manual)
        progress = nil
        busyElsewhere = false
        self.totalBytes = totalBytes
        let startedAt = env.now()
        runStartedAt = startedAt
        if paused { Task { await self.setPaused(false, atBytes: nil, total: nil) } }
        let cancel = BackupCancel()
        self.cancel = cancel
        let request = BackupRunRequest(
            library: env.libraryPath, scratchDir: env.scratchDirectory, deviceId: env.deviceId, deviceName: env.deviceName(),
            appVersion: env.appVersion, createdAtMs: Self.ms(startedAt), manual: manual)
        let libraryKey = env.libraryKey()
        let engine = env.engine
        runTask = Task { [weak self] in
            guard let self else { return }
            await self.countAttempt(at: startedAt)
            let result = await Task.detached(priority: .utility) { [weak self] () -> Result<BackupRunOutcome, BackupFailure> in
                engine.run(request, credentials: credentials, groupKey: groupKey, libraryKey: libraryKey, cancel: cancel) { p in
                    Task { @MainActor in self?.progress = p }
                }
            }.value
            await self.finish(result, startedAt: startedAt)
        }
    }

    private func countAttempt(at date: Date) async {
        let today = Self.dayKey(date)
        let count = (await env.kvGet(Key.attemptsDay) == today ? (await env.kvGet(Key.attemptsToday).flatMap { Int($0) } ?? 0) : 0) + 1
        await env.kvSet(Key.attemptsDay, today)
        await env.kvSet(Key.attemptsToday, String(count))
        await env.kvSet(Key.lastAttempt, String(Self.ms(date)))
    }

    /// A busy slot, an "already done" or a pause is not an attempt that failed: give the attempt back.
    private func refundAttempt() async {
        let count = max(0, (await env.kvGet(Key.attemptsToday).flatMap { Int($0) } ?? 1) - 1)
        await env.kvSet(Key.attemptsToday, String(count))
    }

    private func finish(_ result: Result<BackupRunOutcome, BackupFailure>, startedAt: Date) async {
        let progressAtEnd = progress
        let total = totalBytes
        phase = .idle
        cancel = nil
        runTask = nil
        runStartedAt = nil
        progress = nil
        switch result {
        case .success(.verified):
            await env.kvSet(Key.lastVerified, String(Self.ms(env.now())))
            await clearFailure()
            await setPaused(false, atBytes: nil, total: nil)
        case .success(.alreadyDone):
            await refundAttempt()
            // A verified daily backup of this computer exists inside 20 hours: use the server's time for it.
            await refreshStatus()
            await env.kvSet(Key.lastVerified, String(status?.lastBackupAt ?? Self.ms(env.now())))
            await clearFailure()
        case .success(.busy):
            await refundAttempt()
            busyElsewhere = true
        case .failure(let failure) where failure.code == BackupFailure.cancelled.code:
            await refundAttempt()
            let done = Int64((progressAtEnd?.fraction ?? 0) * Double(total))
            await setPaused(true, atBytes: done, total: total)
        case .failure(let failure):
            record(failure: failure)
            await persistFailure(failure)
        }
        await loadState()
        await refreshStatus()
    }

    private func clearFailure() async {
        await env.kvSet(Key.failures, "0")
        await env.kvSet(Key.failureCode, nil)
        await env.kvSet(Key.failureMessage, nil)
        lastFailure = nil
    }

    private func persistFailure(_ failure: BackupFailure) async {
        let count = (await env.kvGet(Key.failures).flatMap { Int($0) } ?? 0) + 1
        await env.kvSet(Key.failures, String(count))
        await env.kvSet(Key.failureCode, failure.code)
        await env.kvSet(Key.failureMessage, String(failure.message.prefix(300)))
    }

    private func record(failure: BackupFailure) {
        lastFailure = failure
        // The code only: a message can carry a path or a server word, and nothing here has a token to show.
        log.error("Backup did not finish: \(failure.code, privacy: .public)")
    }

    /// "Pause": the run stops at the next piece; what was uploaded stays.
    func pause() {
        cancel?.cancel()
    }

    /// Returns when the run that is going now (if any) has finished and been recorded. For tests.
    func finished() async {
        await runTask?.value
    }

    private func setPaused(_ value: Bool, atBytes: Int64?, total: Int64?) async {
        paused = value
        await env.kvSet(Key.paused, value ? "1" : nil)
        if let atBytes, let total {
            await env.kvSet(Key.pausedProgress, "\(atBytes)/\(total)")
            (pausedAtBytes, pausedTotalBytes) = (atBytes, total)
        } else {
            await env.kvSet(Key.pausedProgress, nil)
            (pausedAtBytes, pausedTotalBytes) = (nil, nil)
        }
    }

    // MARK: What the card and the menu bar read

    /// Red: 7 days without a verified backup, or 3 failures in a row. Only red shows in the menu bar.
    func isRed() -> Bool {
        let h = env.engine.health(now: env.now(), lastVerifiedMs: state.lastVerifiedMs, failuresInRow: state.failuresInRow)
        return mayUpload && state.enabled && (h == .overdue || h == .failing)
    }

    /// Everything the card shows, read in one place.
    func cardInputs() -> BackupCardInputs {
        let now = env.now()
        let health = env.engine.health(now: now, lastVerifiedMs: state.lastVerifiedMs, failuresInRow: state.failuresInRow)
        return BackupCardInputs(
            now: now, status: status, statusFailure: statusFailure, enabled: state.enabled,
            keyConfirmed: state.keyConfirmed, groupKeyPresent: env.groupKey() != nil, lastVerifiedMs: state.lastVerifiedMs,
            failuresInRow: state.failuresInRow, lastFailureCode: lastFailure?.code, health: health,
            run: runInputs(), wait: lastWait, busyElsewhere: busyElsewhere)
    }

    private func runInputs() -> BackupCardInputs.Run {
        switch phase {
        case .running(let manual):
            let total = totalBytes
            let fraction = progress?.fraction ?? 0
            let elapsed = runStartedAt.map { env.now().timeIntervalSince($0) } ?? 0
            return .running(
                manual: manual, doneBytes: Int64(fraction * Double(total)), totalBytes: total, fraction: fraction, elapsedSeconds: elapsed)
        case .idle, .removing:
            if paused, let done = pausedAtBytes, let total = pausedTotalBytes { return .paused(doneBytes: done, totalBytes: total) }
            return .idle
        }
    }
}
