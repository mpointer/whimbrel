import XCTest
@testable import Whimbrel

/// The sync side of a restore on a new computer: the key from the recovery enrolment is saved before anything can make a
/// second one, and sync does not start on the placeholder library until the person has chosen.
@MainActor
final class RecoveryRestoreSyncTests: XCTestCase {
    typealias T = SyncAccountActionsTests
    private var recorder: T.Recorder!
    private var worker: T.FakeWorker!
    private var keys: T.FakeKeys!
    private var state: SyncState!
    private let enrollment = RecoveredEnrollment(accountId: "acct", tursoToken: "tt", tursoDatabaseUrl: "libsql://x", groupKey: Data(repeating: 5, count: 32))

    override func setUp() async throws {
        recorder = T.Recorder()
        worker = T.FakeWorker(recorder)
        keys = T.FakeKeys(recorder)
        state = SyncState(signIn: T.FakeSignIn(recorder), worker: worker, keys: keys, defaults: UserDefaults(suiteName: "RecoveryRestoreSyncTests-\(UUID().uuidString)")!)
        state.resetPushCursor = { true }
        _ = state.ensureLocalDeviceIdentity()
    }

    override func tearDown() async throws { state.stopWaitingPoll() }

    private func approvedWithNoKey() { worker.authResults = [.approved(tursoToken: "t", tursoDatabaseUrl: "libsql://x", wrappedGroupKey: nil)] }

    func testTheRecoveredKeyIsSavedAndHoldsSyncOffUntilTheChoice() async throws {
        state.beginRecoveryEnrol()
        try state.saveRecoveredKey(enrollment)
        XCTAssertEqual(keys.groupKey, enrollment.groupKey.base64EncodedString())
        XCTAssertTrue(state.recoveryRestoreHold)
        XCTAssertTrue(state.interactiveFlowActive)
        approvedWithNoKey()
        await state.silentResumeIfPossible()
        if case .ready = state.status { XCTFail("sync started on the placeholder library") }
        XCTAssertEqual(keys.groupKey, enrollment.groupKey.base64EncodedString(), "no second key was made")
    }

    func testReleasingTheHoldStartsSyncWithTheSameKey() async throws {
        state.beginRecoveryEnrol()
        try state.saveRecoveredKey(enrollment)
        await state.releaseRecoveryHold(enrollment)
        guard case .ready = state.status else { return XCTFail("\(state.status)") }
        XCTAssertFalse(state.recoveryRestoreHold)
        XCTAssertEqual(keys.groupKey, enrollment.groupKey.base64EncodedString())
    }

    func testACrashBetweenTheEnrolmentAndTheSaveNeverMakesASecondKey() async {
        state.beginRecoveryEnrol()
        state.endRecoveryEnrolWithoutKey(mayHaveEnrolled: true)
        approvedWithNoKey()
        await state.silentResumeIfPossible()
        XCTAssertNil(keys.groupKey)
        XCTAssertEqual(state.status, .waitingForGroupKey)
    }

    func testAnEnrolmentTheServerRefusedClearsTheMarker() async {
        state.beginRecoveryEnrol()
        state.endRecoveryEnrolWithoutKey(mayHaveEnrolled: false)
        approvedWithNoKey()
        await state.silentResumeIfPossible()
        XCTAssertNotNil(keys.groupKey, "the first-computer path works as before")
    }

    func testAFreshStartDropsTheHold() async throws {
        state.beginRecoveryEnrol()
        try state.saveRecoveredKey(enrollment)
        await state.startFresh()
        XCTAssertFalse(state.recoveryRestoreHold)
    }

    func testTheEnrolmentDescriptionsShowNoSecret() {
        let text = "\(enrollment) \(String(reflecting: enrollment)) \(RecoveryKeyInput.words(["alpha"])) \(RecoveryKeyInput.file(text: "f", passphrase: "hunter22"))"
        XCTAssertFalse(text.contains("tt") && text.contains("libsql"))
        XCTAssertFalse(text.contains("alpha") || text.contains("hunter22"))
    }

    func testTheHoldIsReleasedAfterTheSwitchByTheLaunchAndSyncStartsWithTheSameKey() async throws {
        state.beginRecoveryEnrol()
        try state.saveRecoveredKey(enrollment)
        approvedWithNoKey()
        await state.releaseRecoveryHoldAfterSwap()
        guard case .ready = state.status else { return XCTFail("\(state.status)") }
        XCTAssertFalse(state.recoveryRestoreHold)
        XCTAssertEqual(keys.groupKey, enrollment.groupKey.base64EncodedString(), "no second key was made")
        // With no hold there is nothing to release.
        let calls = recorder.events.filter { $0 == "auth" }.count
        await state.releaseRecoveryHoldAfterSwap()
        XCTAssertEqual(recorder.events.filter { $0 == "auth" }.count, calls)
    }

    func testARestoredLibraryOnAComputerThatHadOneStaysPausedWhileTheMarkerSaysSo() {
        var paused = true
        state.restorePause = { paused }
        XCTAssertTrue(state.syncPausedForRestore)
        paused = false
        XCTAssertFalse(state.syncPausedForRestore)
        XCTAssertFalse(SyncState(signIn: T.FakeSignIn(recorder), worker: worker, keys: keys).syncPausedForRestore, "nothing is paused by default")
    }

    func testARestoreOverALibraryGetsANewIdentityAndKeepsTheOldOneAside() throws {
        let old = keys.deviceSecretKey
        let oldPublic = state.ensureLocalDeviceIdentity()
        try state.rotateDeviceIdentityForRestore()
        XCTAssertNotEqual(keys.deviceSecretKey, old)
        XCTAssertNotEqual(state.ensureLocalDeviceIdentity(), oldPublic)
        XCTAssertEqual(keys.previousDeviceSecretKey, old, "the old identity is kept for the way back")
        // Trying again (the first enrolment's answer was lost) never loses the first old identity.
        let second = keys.deviceSecretKey
        try state.rotateDeviceIdentityForRestore()
        XCTAssertNotEqual(keys.deviceSecretKey, second)
        XCTAssertEqual(keys.previousDeviceSecretKey, old)
    }

    func testARefusedEnrolmentPutsTheOldIdentityBackAndNothingElseDoes() throws {
        let old = keys.deviceSecretKey
        try state.rotateDeviceIdentityForRestore()
        try state.rollbackDeviceIdentityForRestore()
        XCTAssertEqual(keys.deviceSecretKey, old)
        XCTAssertNil(keys.previousDeviceSecretKey)
        // With nothing set aside, rolling back changes nothing.
        try state.rollbackDeviceIdentityForRestore()
        XCTAssertEqual(keys.deviceSecretKey, old)
    }

    func testTheOldIdentityIsForgottenOnlyWhenTheWayBackCloses() throws {
        try state.rotateDeviceIdentityForRestore()
        XCTAssertNotNil(keys.previousDeviceSecretKey)
        state.forgetPreviousDeviceIdentity()
        XCTAssertNil(keys.previousDeviceSecretKey)
    }
}
