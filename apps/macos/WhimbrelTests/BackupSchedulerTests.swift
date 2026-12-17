import XCTest
@testable import Whimbrel

/// A backup engine that answers from a script. The rules (`decide`, `health`) are core's, through the real C ABI, so these
/// tests pin the scheduler against the real rules. Nothing reaches a server.
final class ScriptedBackupEngine: BackupEngine, @unchecked Sendable {
    private let live = LiveBackupEngine()
    private let lock = NSLock()
    private var _runs: [BackupRunRequest] = []
    private var _statusCalls = 0
    var statusResult: Result<BackupServerStatus, BackupFailure> = .success(BackupServerStatus.fixture())
    var runResults: [Result<BackupRunOutcome, BackupFailure>] = []
    /// When set, `run` waits on it (a run that is still going), and a cancel makes it end as cancelled.
    var gate: DispatchSemaphore?
    var scratch: Int64 = 1_000
    private var _removeCalls = 0
    /// What each "remove all" call answers, in order; `.success(true)` once they run out.
    var removeResults: [Result<Bool, BackupFailure>] = []
    var removeCalls: Int { lock.lock(); defer { lock.unlock() }; return _removeCalls }

    func removeAll(_ credentials: BackupCredentials) -> Result<Bool, BackupFailure> {
        lock.lock(); defer { lock.unlock() }
        _removeCalls += 1
        return removeResults.isEmpty ? .success(true) : removeResults.removeFirst()
    }

    var runs: [BackupRunRequest] { lock.lock(); defer { lock.unlock() }; return _runs }
    var statusCalls: Int { lock.lock(); defer { lock.unlock() }; return _statusCalls }

    func status(_ credentials: BackupCredentials) -> Result<BackupServerStatus, BackupFailure> {
        lock.lock(); _statusCalls += 1; lock.unlock()
        return statusResult
    }

    func run(
        _ request: BackupRunRequest, credentials: BackupCredentials, groupKey: Data, libraryKey: Data?, cancel: BackupCancel,
        progress: @escaping @Sendable (BackupProgress) -> Void
    ) -> Result<BackupRunOutcome, BackupFailure> {
        lock.lock(); _runs.append(request); lock.unlock()
        progress(BackupProgress(table: "meeting", tablesDone: 1, tablesTotal: 4, rowsDone: 10))
        if let gate {
            // A pause arrives as a cancel; the gate lets the test end the run by hand.
            while gate.wait(timeout: .now() + 0.01) == .timedOut {
                if cancel.isCancelled { return .failure(.cancelled) }
            }
        }
        lock.lock(); defer { lock.unlock() }
        return runResults.isEmpty ? .success(.verified(.fixture())) : runResults.removeFirst()
    }

    func decide(now: Date, state: BackupSchedulerState, conditions: BackupConditions, manual: Bool) -> BackupDecision {
        live.decide(now: now, state: state, conditions: conditions, manual: manual)
    }
    func health(now: Date, lastVerifiedMs: Int64?, failuresInRow: Int) -> BackupHealth {
        live.health(now: now, lastVerifiedMs: lastVerifiedMs, failuresInRow: failuresInRow)
    }
    func scratchNeeded(library: String) -> Int64 { scratch }
}

extension BackupServerStatus {
    /// An account that can back up: Plus, rolled out, a recovery key saved.
    static func fixture(
        available: Bool = true, eligible: Bool = true, access: String = "full", reason: String? = nil, message: String? = nil,
        lastBackupAt: Int64? = nil, bytesStored: Int64 = 400 << 20, softCapReached: Bool = false, hardCapReached: Bool = false,
        restorableUntil: Int64? = nil, keyExists: Bool = true, reconfirm: Bool = false
    ) -> BackupServerStatus {
        BackupServerStatus(
            available: available, eligible: eligible, access: access, reason: reason, message: message, accountId: "acct",
            lastBackupAt: lastBackupAt, bytesStored: bytesStored, retiredBytes: 0, softCapBytes: 5 << 30, hardCapBytes: 10 << 30,
            softCapReached: softCapReached, hardCapReached: hardCapReached, series: 1, restorableUntil: restorableUntil,
            recoveryKey: .init(exists: keyExists, version: 1, updatedAt: nil, reconfirmNeeded: reconfirm))
    }
}

extension BackupRunReport {
    static func fixture() -> BackupRunReport {
        BackupRunReport(
            snapshotId: "s1", rows: 10, chunks: 4, chunksUploaded: 4, bytesUploaded: 100, bytesStored: 100, softCapReached: false,
            chunksChecked: 4)
    }
}

@MainActor
final class BackupSchedulerTests: XCTestCase {
    private static let now = Date(timeIntervalSince1970: 1_800_000_000)
    private var nowMs: Int64 { Int64(Self.now.timeIntervalSince1970 * 1000) }
    private let hour: Int64 = 3_600_000

    private var engine: ScriptedBackupEngine!
    private var kv: [String: String] = [:]
    private var onAC = true
    private var asleep = false
    private var signedIn = true
    private var freeDisk: Int64 = 1_000_000
    private var hasGroupKey = true
    private var clock = BackupSchedulerTests.now

    override func setUp() {
        super.setUp()
        engine = ScriptedBackupEngine()
        kv = ["backup:enabled": "1", "backup:key_confirmed": "1"]
        onAC = true
        asleep = false
        signedIn = true
        freeDisk = 1_000_000
        hasGroupKey = true
        clock = Self.now
    }

    private func makeScheduler() -> BackupScheduler {
        BackupScheduler(environment: BackupScheduler.Environment(
            engine: engine,
            now: { [unowned self] in clock },
            kvGet: { [unowned self] in kv[$0] },
            kvSet: { [unowned self] key, value in kv[key] = value },
            credentials: { [unowned self] in
                signedIn ? BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "id-token-secret", devicePublicKey: "device-key") : nil
            },
            groupKey: { [unowned self] in hasGroupKey ? Data(repeating: 7, count: 32) : nil },
            libraryKey: { nil },
            onAC: { [unowned self] in onAC },
            asleep: { [unowned self] in asleep },
            metered: { false },
            freeDiskBytes: { [unowned self] in freeDisk },
            libraryPath: "/tmp/library.sqlite",
            scratchDirectory: "/tmp/scratch",
            deviceId: "dev-1",
            deviceName: { "Test Mac" },
            appVersion: "1.0.0"))
    }

    private func tickAndFinish(_ s: BackupScheduler) async {
        await s.tick()
        await s.finished()
    }

    // MARK: When a backup runs

    func testADueBackupRunsOnceAndIsRecordedAsVerified() async {
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(engine.runs.first?.deviceId, "dev-1")
        XCTAssertEqual(engine.runs.first?.manual, false)
        XCTAssertEqual(kv["backup:last_verified_at"], String(nowMs))
        XCTAssertEqual(kv["backup:failures_in_row"], "0")
        XCTAssertEqual(kv["backup:attempts_today"], "1")
        XCTAssertEqual(kv["backup:last_attempt"], String(nowMs))
        XCTAssertEqual(s.phase, .idle)
    }

    func testNothingRunsUntilBackupsAreOnAndTheKeyIsSaved() async {
        kv["backup:enabled"] = nil
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
        kv["backup:enabled"] = "1"
        kv["backup:key_confirmed"] = nil
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertEqual(s.lastWait, .needsKey)
    }

    func testNothingIsDueInsideTwentyHours() async {
        kv["backup:last_verified_at"] = String(nowMs - 19 * hour)
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertEqual(s.lastWait, .notDue)
    }

    func testABackupDueAfterTwentyHoursRuns() async {
        kv["backup:last_verified_at"] = String(nowMs - 21 * hour)
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 1)
    }

    func testABackupWaitsOnBatteryAndWhileAsleepAndWhenTheDiskIsTooFull() async {
        let s = makeScheduler()
        onAC = false
        await tickAndFinish(s)
        XCTAssertEqual(s.lastWait, .power)
        onAC = true
        asleep = true
        await tickAndFinish(s)
        XCTAssertEqual(s.lastWait, .asleep)
        asleep = false
        freeDisk = 1_000
        engine.scratch = 10_000
        await tickAndFinish(s)
        XCTAssertEqual(s.lastWait, .disk(neededBytes: 12_000))
        XCTAssertEqual(engine.runs.count, 0, "no run in any of the three")
    }

    func testSignedOutNeverRuns() async {
        signedIn = false
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
    }

    func testAccountsThatCannotBackUpNeverRun() async {
        let s = makeScheduler()
        engine.statusResult = .success(.fixture(eligible: false, access: "none", reason: "free_plan", message: "Hosted backups are included in Plus."))
        await tickAndFinish(s)
        engine.statusResult = .success(.fixture(access: "restore_only", reason: "plan_ended"))
        await s.refreshStatus()
        await tickAndFinish(s)
        engine.statusResult = .failure(BackupFailure(code: "offline", message: "x"))
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
    }

    // MARK: The backup before a restore over this computer's library (backups c4)

    func testABeforeRestoreBackupPassesWhenItVerified() async {
        let s = makeScheduler()
        let passed = await s.backUpBeforeRestore()
        XCTAssertTrue(passed)
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(engine.runs.first?.manual, true)
        XCTAssertEqual(kv["backup:last_verified_at"], String(nowMs))
    }

    func testAGenuineUploadFailureStopsTheRestore() async {
        engine.runResults = [.failure(BackupFailure(code: "offline", message: "backup server: offline"))]
        let s = makeScheduler()
        let passed = await s.backUpBeforeRestore()
        XCTAssertFalse(passed)
        XCTAssertEqual(engine.runs.count, 1)
        // A server that cannot be asked at all is a failure too, not "no upload possible".
        engine.statusResult = .failure(BackupFailure(code: "offline", message: "x"))
        let again = makeScheduler()
        let stoppedOffline = await again.backUpBeforeRestore()
        XCTAssertFalse(stoppedOffline)
    }

    func testAnAccountThatCannotUploadProceedsOnTheSetAsideCopy() async {
        for answer in [
            BackupServerStatus.fixture(access: "restore_only", reason: "plan_ended"),
            BackupServerStatus.fixture(eligible: false, access: "none", reason: "free_plan"),
            BackupServerStatus.fixture(available: false, access: "none", reason: "not_rolled_out"),
        ] {
            engine.statusResult = .success(answer)
            let passed = await makeScheduler().backUpBeforeRestore()
            XCTAssertTrue(passed, "\(answer.access)")
        }
        XCTAssertEqual(engine.runs.count, 0, "nothing is uploaded for them")
    }

    func testAServerAnswerThatSaysNoUploadIsPossibleAlsoProceeds() async {
        for code in ["not_available", "storage_full", "too_many_computers"] {
            engine.runResults = [.failure(BackupFailure(code: code, message: "x"))]
            let passed = await makeScheduler().backUpBeforeRestore()
            XCTAssertTrue(passed, code)
        }
    }

    func testAMissingSyncKeyIsNotARunAndNotAFailureCount() async {
        hasGroupKey = false
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertNil(kv["backup:failures_in_row"])
        XCTAssertEqual(s.lastFailure?.code, "no_group_key")
    }

    // MARK: Attempts, failures and backoff

    func testAFailureIsRecordedAndBacksOff() async {
        engine.runResults = [.failure(BackupFailure(code: "offline", message: "backup server: offline"))]
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(kv["backup:failures_in_row"], "1")
        XCTAssertEqual(kv["backup:last_failure_code"], "offline")
        XCTAssertEqual(kv["backup:attempts_today"], "1")
        XCTAssertNil(kv["backup:last_verified_at"])
        // A minute later the backoff (5 minutes) still holds.
        clock = Self.now.addingTimeInterval(60)
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 1)
        guard case .backoff? = s.lastWait else { return XCTFail("expected a backoff, got \(String(describing: s.lastWait))") }
        // Ten minutes later it tries again, and a good run clears the failure.
        clock = Self.now.addingTimeInterval(600)
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 2)
        XCTAssertEqual(kv["backup:failures_in_row"], "0")
        XCTAssertNil(kv["backup:last_failure_code"])
        XCTAssertNil(s.lastFailure)
    }

    func testAtMostSixAttemptsADay() async {
        kv["backup:attempts_day"] = BackupScheduler.dayKey(Self.now)
        kv["backup:attempts_today"] = "6"
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertEqual(s.lastWait, .dailyLimit)
    }

    func testTheAttemptCountStartsAgainEachDay() async {
        kv["backup:attempts_day"] = BackupScheduler.dayKey(Self.now.addingTimeInterval(-86_400))
        kv["backup:attempts_today"] = "6"
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(kv["backup:attempts_today"], "1")
    }

    func testABusySlotIsNotAFailureAndGivesTheAttemptBack() async {
        engine.runResults = [.success(.busy)]
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertTrue(s.busyElsewhere)
        XCTAssertEqual(kv["backup:attempts_today"], "0")
        XCTAssertNil(kv["backup:failures_in_row"])
        XCTAssertNil(kv["backup:last_verified_at"])
    }

    func testAlreadyDoneIsNotAFailureAndTakesTheServersTime() async {
        engine.statusResult = .success(.fixture(lastBackupAt: nowMs - 5 * hour))
        engine.runResults = [.success(.alreadyDone)]
        let s = makeScheduler()
        await tickAndFinish(s)
        XCTAssertEqual(kv["backup:last_verified_at"], String(nowMs - 5 * hour))
        XCTAssertEqual(kv["backup:attempts_today"], "0")
        XCTAssertNil(s.lastFailure)
    }

    // MARK: Back up now

    func testBackUpNowSkipsTheTwentyHourRuleAndTheBatteryRule() async {
        kv["backup:last_verified_at"] = String(nowMs - hour)
        onAC = false
        let s = makeScheduler()
        await s.backUpNow()
        await s.finished()
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(engine.runs.first?.manual, true)
    }

    func testBackUpNowStillWaitsWhenSignedOutOrNotSetUp() async {
        signedIn = false
        let s = makeScheduler()
        await s.backUpNow()
        XCTAssertEqual(engine.runs.count, 0)
        signedIn = true
        kv["backup:key_confirmed"] = nil
        await s.backUpNow()
        XCTAssertEqual(engine.runs.count, 0)
    }

    func testASecondRequestWhileOneRunsIsIgnored() async {
        engine.gate = DispatchSemaphore(value: 0)
        let s = makeScheduler()
        await s.backUpNow()
        XCTAssertEqual(s.phase, .running(manual: true))
        for _ in 0..<200 where engine.runs.isEmpty { try? await Task.sleep(nanoseconds: 10_000_000) }
        await s.backUpNow()
        await s.tick()
        XCTAssertEqual(engine.runs.count, 1)
        engine.gate?.signal()
        await s.finished()
        XCTAssertEqual(s.phase, .idle)
    }

    // MARK: Pause and resume

    func testPauseStopsTheRunKeepsNoFailureAndHoldsScheduledRuns() async {
        engine.gate = DispatchSemaphore(value: 0)
        let s = makeScheduler()
        await s.tick()
        // The run reports one table of four done.
        try? await Task.sleep(nanoseconds: 100_000_000)
        s.pause()
        await s.finished()
        XCTAssertTrue(s.paused)
        XCTAssertEqual(kv["backup:paused"], "1")
        XCTAssertNil(kv["backup:failures_in_row"])
        XCTAssertNil(s.lastFailure)
        XCTAssertEqual(kv["backup:attempts_today"], "0", "a pause gives the attempt back")
        XCTAssertNotNil(s.pausedTotalBytes)
        // The timer does not start it again.
        engine.gate = nil
        await s.tick()
        XCTAssertEqual(engine.runs.count, 1)
        // Resume does.
        await s.resume()
        await s.finished()
        XCTAssertEqual(engine.runs.count, 2)
        XCTAssertFalse(s.paused)
        XCTAssertNil(kv["backup:paused"])
        XCTAssertEqual(kv["backup:last_verified_at"], String(nowMs))
    }

    // MARK: Red in the menu bar

    func testOnlyRedShowsInTheMenuBar() async {
        let s = makeScheduler()
        await s.refreshStatus()
        kv["backup:last_verified_at"] = String(nowMs - 3 * 24 * hour)
        await s.loadState()
        XCTAssertFalse(s.isRed(), "behind is amber, not red")
        kv["backup:last_verified_at"] = String(nowMs - 8 * 24 * hour)
        await s.loadState()
        XCTAssertTrue(s.isRed(), "seven days")
        kv["backup:last_verified_at"] = String(nowMs - hour)
        kv["backup:failures_in_row"] = "3"
        await s.loadState()
        XCTAssertTrue(s.isRed(), "three failures")
        kv["backup:failures_in_row"] = "2"
        await s.loadState()
        XCTAssertFalse(s.isRed())
    }

    func testRedNeverShowsForAnAccountThatCannotBackUp() async {
        engine.statusResult = .success(.fixture(eligible: false, access: "none", reason: "free_plan"))
        kv["backup:failures_in_row"] = "5"
        let s = makeScheduler()
        await s.refreshStatus()
        await s.loadState()
        XCTAssertFalse(s.isRed())
    }

    // MARK: Secrets

    func testNoTokenShowsInWhatTheCardOrTheDetailsHold() {
        let credentials = BackupCredentials(baseURL: "https://x", idToken: "id-token-secret", devicePublicKey: "device-key-secret")
        XCTAssertFalse("\(credentials)".contains("secret"))
        XCTAssertFalse(String(reflecting: credentials).contains("secret"))
        let text = BackupsCardActions.details(failure: BackupFailure(code: "offline", message: "backup server: offline"), appVersion: "1.2.3")
        XCTAssertEqual(text, "Whimbrel 1.2.3\nBackup problem: offline\nbackup server: offline")
    }

    // MARK: Remove from backups too (#1307)

    /// A tick, the removal it starts, and the fresh backup the removal starts.
    private func tickAndFinishAll(_ s: BackupScheduler) async {
        await s.tick()
        await s.finished()
        await s.finished()
    }

    func testTheRemovalIsOfferedOnlyWithBackupsOnAndAnAccountThatKeepsThem() async {
        let s = makeScheduler()
        await s.loadForRemovalOffer()
        XCTAssertTrue(s.removalOffered)
        engine.statusResult = .success(.fixture(available: false, access: "none"))
        await s.refreshStatus()
        XCTAssertFalse(s.removalOffered)
        engine.statusResult = .success(.fixture(access: "restore_only"))
        await s.refreshStatus()
        XCTAssertTrue(s.removalOffered, "the grace after a lapse still keeps backups to remove")
        kv["backup:key_confirmed"] = nil
        await s.loadForRemovalOffer()
        XCTAssertFalse(s.removalOffered)
    }

    func testOweRemovalWritesNothingWhenBackupsAreNotOn() async {
        kv["backup:key_confirmed"] = nil
        let s = makeScheduler()
        let owed = await s.oweRemoval()
        XCTAssertFalse(owed)
        XCTAssertNil(kv["backup:owed_removal"])
    }

    func testAnOwedRemovalRunsFirstClearsTheRecordAndStartsAFreshBackup() async {
        kv["backup:last_verified_at"] = String(nowMs - 2 * hour)
        kv["backup:last_test_restore"] = String(nowMs - hour)
        kv["backup:last_test_result"] = "passed"
        let s = makeScheduler()
        let owed = await s.oweRemoval()
        XCTAssertTrue(owed)
        XCTAssertEqual(kv["backup:owed_removal"], "1")
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 1)
        XCTAssertNil(kv["backup:owed_removal"])
        XCTAssertNil(kv["backup:last_test_restore"])
        XCTAssertNil(kv["backup:last_test_result"])
        // The fresh backup ran after the removal, though one had verified two hours before.
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(engine.runs.first?.manual, true)
        XCTAssertEqual(kv["backup:last_verified_at"], String(nowMs))
        XCTAssertEqual(s.phase, .idle)
    }

    func testARemovalAsksAgainUntilTheServerSaysDone() async {
        engine.removeResults = [.success(false), .success(false), .success(true)]
        let s = makeScheduler()
        _ = await s.oweRemoval()
        let stillOwed = await s.removeBackupsNow()
        XCTAssertFalse(stillOwed)
        XCTAssertEqual(engine.removeCalls, 3)
        await s.finished()
    }

    func testNoBackupStartsWhileARemovalIsOwedAndCannotRun() async {
        engine.statusResult = .failure(BackupFailure(code: "offline", message: "no network"))
        let s = makeScheduler()
        _ = await s.oweRemoval()
        await tickAndFinishAll(s)
        await s.backUpNow()
        await s.finished()
        XCTAssertEqual(engine.removeCalls, 0)
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertEqual(kv["backup:owed_removal"], "1")
    }

    func testAFailedRemovalStaysOwedAndWaitsFiveMinutes() async {
        engine.removeResults = [.failure(BackupFailure(code: "busy", message: "an upload holds the slot"))]
        let s = makeScheduler()
        _ = await s.oweRemoval()
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 1)
        XCTAssertEqual(kv["backup:owed_removal"], "1")
        XCTAssertEqual(engine.runs.count, 0)
        XCTAssertNil(s.lastFailure, "a removal never counts as a failed backup")
        clock = Self.now.addingTimeInterval(60)
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 1)
        clock = Self.now.addingTimeInterval(301)
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 2)
        XCTAssertNil(kv["backup:owed_removal"])
        XCTAssertEqual(engine.runs.count, 1)
    }

    func testAPausedRemovalWaitsAsLongAsTheServerSays() async {
        var paused = BackupFailure(code: "recovery_paused", message: "too many calls")
        paused.retryAfterSeconds = 1_200
        engine.removeResults = [.failure(paused)]
        let s = makeScheduler()
        _ = await s.oweRemoval()
        await tickAndFinishAll(s)
        clock = Self.now.addingTimeInterval(600)
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 1)
        clock = Self.now.addingTimeInterval(1_201)
        await tickAndFinishAll(s)
        XCTAssertEqual(engine.removeCalls, 2)
    }

    func testAnAccountWithoutBackupsDropsTheOwedRemoval() async {
        engine.statusResult = .success(.fixture(available: false, access: "none"))
        let s = makeScheduler()
        _ = await s.oweRemoval()
        let stillOwed = await s.removeBackupsNow()
        XCTAssertFalse(stillOwed)
        XCTAssertEqual(engine.removeCalls, 0)
        XCTAssertNil(kv["backup:owed_removal"])
    }

    func testRemoveBackupsNowSaysWhenTheRemovalIsStillOwed() async {
        engine.removeResults = [.failure(BackupFailure(code: "offline", message: "no network"))]
        let s = makeScheduler()
        _ = await s.oweRemoval()
        let stillOwed = await s.removeBackupsNow()
        XCTAssertTrue(stillOwed)
    }
}
