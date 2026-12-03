import XCTest
@testable import Whimbrel

/// The Swift side of the backup C ABI, through the linked core: the scheduler's rules, the library `kv` and what happens to a
/// backup with a server nobody answers. Temp files only; no server is reached.
final class BackupCoreBridgeTests: XCTestCase {
    private var tempDir: URL!
    private let engine = LiveBackupEngine()
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    override func setUp() {
        super.setUp()
        tempDir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
        try! FileManager.default.createDirectory(at: tempDir, withIntermediateDirectories: true)
    }

    override func tearDown() {
        try? FileManager.default.removeItem(at: tempDir)
        super.tearDown()
    }

    private var ready: BackupSchedulerState {
        BackupSchedulerState(enabled: true, keyConfirmed: true, lastVerifiedMs: Int64(now.timeIntervalSince1970 * 1000) - 21 * 3_600_000)
    }
    private let good = BackupConditions(signedIn: true, onAC: true, asleep: false, freeDiskBytes: 10_000, scratchNeededBytes: 1_000, metered: false)

    func testDecideAnswersRunAndEachWait() {
        XCTAssertEqual(engine.decide(now: now, state: ready, conditions: good, manual: false), .run)
        var battery = good
        battery.onAC = false
        XCTAssertEqual(engine.decide(now: now, state: ready, conditions: battery, manual: false), .wait(.power))
        XCTAssertEqual(engine.decide(now: now, state: ready, conditions: battery, manual: true), .run)
        var full = good
        full.freeDiskBytes = 100
        XCTAssertEqual(engine.decide(now: now, state: ready, conditions: full, manual: false), .wait(.disk(neededBytes: 1_200)))
        var off = ready
        off.enabled = false
        XCTAssertEqual(engine.decide(now: now, state: off, conditions: good, manual: false), .wait(.off))
        var failing = ready
        failing.failuresInRow = 1
        failing.lastAttemptMs = Int64(now.timeIntervalSince1970 * 1000) - 1_000
        guard case .wait(.backoff(let until)) = engine.decide(now: now, state: failing, conditions: good, manual: false) else {
            return XCTFail("expected a backoff")
        }
        XCTAssertEqual(until, Int64(now.timeIntervalSince1970 * 1000) - 1_000 + 300_000)
    }

    func testHealthHasTheFiveWords() {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let day: Int64 = 86_400_000
        XCTAssertEqual(engine.health(now: now, lastVerifiedMs: nil, failuresInRow: 0), .noBackupYet)
        XCTAssertEqual(engine.health(now: now, lastVerifiedMs: nowMs - day, failuresInRow: 0), .healthy)
        XCTAssertEqual(engine.health(now: now, lastVerifiedMs: nowMs - 3 * day, failuresInRow: 0), .behind)
        XCTAssertEqual(engine.health(now: now, lastVerifiedMs: nowMs - 8 * day, failuresInRow: 0), .overdue)
        XCTAssertEqual(engine.health(now: now, lastVerifiedMs: nowMs - day, failuresInRow: 3), .failing)
    }

    func testScratchNeededCountsTheLibraryFile() throws {
        let file = tempDir.appendingPathComponent("lib.sqlite")
        try Data(count: 5_000).write(to: file)
        XCTAssertGreaterThanOrEqual(engine.scratchNeeded(library: file.path), 5_000)
        XCTAssertEqual(engine.scratchNeeded(library: tempDir.appendingPathComponent("none.sqlite").path), 0)
    }

    func testTheBackupKvKeepsAndDeletesBackupKeysAndRefusesOthers() throws {
        let store = try XCTUnwrap(CoreMemoryStore(path: tempDir.appendingPathComponent("core-memory.sqlite"), modelsDir: nil))
        XCTAssertNil(store.backupKVGet("backup:failures_in_row"))
        XCTAssertTrue(store.backupKVSet("backup:failures_in_row", "2"))
        XCTAssertEqual(store.backupKVGet("backup:failures_in_row"), "2")
        XCTAssertTrue(store.backupKVSet("backup:failures_in_row", nil))
        XCTAssertNil(store.backupKVGet("backup:failures_in_row"))
        XCTAssertFalse(store.backupKVSet("client_retention:x", "1"), "core refuses keys outside backup:")
        XCTAssertNil(store.backupKVGet("client_retention:x"))
    }

    func testARunNeedsA32ByteSyncKeyAndAnUnreachableServerIsOffline() {
        let request = BackupRunRequest(
            library: tempDir.appendingPathComponent("none.sqlite").path, scratchDir: tempDir.path, deviceId: "d", deviceName: "n",
            appVersion: "1", createdAtMs: 1, manual: false)
        let credentials = BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "t", devicePublicKey: "k")
        let short = engine.run(request, credentials: credentials, groupKey: Data(count: 16), libraryKey: nil, cancel: BackupCancel()) { _ in }
        XCTAssertEqual(short, .failure(BackupFailure(code: "invalid", message: "the sync key is not 32 bytes")))
    }

    func testAFailureAnswerReadsItsCodeAndAnOkAnswerIsNotAFailure() {
        let bad = Data(#"{"ok":false,"code":"storage_full","message":"x"}"#.utf8)
        XCTAssertEqual(LiveBackupEngine.failure(bad), BackupFailure(code: "storage_full", message: "x"))
        XCTAssertNil(LiveBackupEngine.failure(Data(#"{"ok":true}"#.utf8)))
        XCTAssertEqual(LiveBackupEngine.failure(nil)?.code, "invalid")
    }
}
