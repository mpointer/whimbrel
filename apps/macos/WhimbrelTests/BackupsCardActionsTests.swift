import XCTest
@testable import Whimbrel

/// Each button of the card does what its words say. The scheduler is the real one over a scripted engine.
@MainActor
final class BackupsCardActionsTests: XCTestCase {
    private var kv: [String: String] = [:]
    private var engine = ScriptedBackupEngine()
    private var copied: [String] = []
    private var opened: [URL] = []
    private var calls: [String] = []

    override func setUp() {
        super.setUp()
        kv = ["backup:enabled": "1", "backup:key_confirmed": "1"]
        engine = ScriptedBackupEngine()
        copied = []
        opened = []
        calls = []
    }

    private func actions() -> BackupsCardActions {
        let scheduler = BackupScheduler(environment: BackupScheduler.Environment(
            engine: engine, now: { Date(timeIntervalSince1970: 1_800_000_000) },
            kvGet: { [unowned self] in kv[$0] }, kvSet: { [unowned self] k, v in kv[k] = v },
            credentials: { BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "t", devicePublicKey: "k") },
            groupKey: { Data(repeating: 1, count: 32) }, libraryKey: { nil }, onAC: { true }, asleep: { false }, metered: { false },
            freeDiskBytes: { 1_000_000 }, libraryPath: "/tmp/l.sqlite", scratchDirectory: "/tmp/s", deviceId: "d", deviceName: { "Mac" },
            appVersion: "1"))
        return BackupsCardActions(
            scheduler: scheduler, signIn: { [unowned self] in calls.append("signIn") }, freeUpSpace: { [unowned self] in calls.append("freeUpSpace") },
            checkForUpdates: { [unowned self] in calls.append("update") }, openURL: { [unowned self] in opened.append($0) },
            copy: { [unowned self] in copied.append($0) }, appVersion: "9.9")
    }

    private func settle() async { try? await Task.sleep(nanoseconds: 300_000_000) }

    func testBackUpNowRunsAManualBackup() async {
        let a = actions()
        a.handle("backUpNow")
        await settle()
        await a.scheduler.finished()
        XCTAssertEqual(engine.runs.count, 1)
        XCTAssertEqual(engine.runs.first?.manual, true)
    }

    func testSeePlusOpensThePricingPage() {
        actions().handle("seePlus")
        XCTAssertEqual(opened, [URL(string: "https://whimbrelapp.com/pricing")!])
    }

    func testTheFixButtonsCallTheirOwnAction() {
        let a = actions()
        a.handle("signIn")
        a.handle("freeUpSpace")
        a.handle("updateWhimbrel")
        XCTAssertEqual(calls, ["signIn", "freeUpSpace", "update"])
    }

    func testCopyDetailsCopiesTheCodeAndTheVersionAndNothingSecret() async {
        let a = actions()
        engine.runResults = [.failure(BackupFailure(code: "offline", message: "backup server: offline"))]
        await a.scheduler.backUpNow()
        await a.scheduler.finished()
        a.handle("copyDetails")
        XCTAssertEqual(copied, ["Whimbrel 9.9\nBackup problem: offline\nbackup server: offline"])
        XCTAssertFalse(copied.joined().contains("device"), "no key or token in what is copied")
    }

    func testTryAgainReadsTheServerAndRetriesAFailedRun() async {
        let a = actions()
        engine.runResults = [.failure(BackupFailure(code: "offline", message: "x"))]
        await a.scheduler.backUpNow()
        await a.scheduler.finished()
        a.handle("tryAgain")
        await settle()
        await a.scheduler.finished()
        XCTAssertEqual(engine.runs.count, 2)
        XCTAssertGreaterThanOrEqual(engine.statusCalls, 2)
    }

    func testConfirmAndReplaceOpenTheKeyScreen() {
        var a = actions()
        var asked: [Bool] = []
        var saves = 0
        a.saveRecoveryKey = { saves += 1 }
        a.proveRecoveryKey = { asked.append($0) }
        a.handle("saveRecoveryKey")
        XCTAssertEqual(saves, 1)
        a.handle("confirmKey")
        a.handle("replaceKey")
        XCTAssertEqual(asked, [false, true])
    }

    func testButtonsForScreensThatComeLaterDoNothing() {
        let a = actions()
        for id in ["backUpToFile", "confirmKey", "replaceKey", "restore", "testRestore", "download", "unknown"] { a.handle(id) }
        XCTAssertTrue(calls.isEmpty && opened.isEmpty && copied.isEmpty)
        XCTAssertEqual(engine.runs.count, 0)
    }
}
