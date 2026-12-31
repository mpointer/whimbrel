import XCTest
@testable import Whimbrel

final class FakeRestoreEngine: RestoreEngine, @unchecked Sendable {
    private let lock = NSLock()
    var wordsCheck: WordsCheck = .ok
    var probeResult: Result<Void, BackupFailure> = .success(())
    var enrolResult: Result<RecoveredEnrollment, BackupFailure> = .success(
        RecoveredEnrollment(accountId: "acct", tursoToken: "tt", tursoDatabaseUrl: "libsql://x", groupKey: Data(repeating: 5, count: 32)))
    var listResult: Result<[RestorePickerRow], BackupFailure> = .success([])
    var checkResult: Result<Void, BackupFailure> = .success(())
    var runResult: Result<Void, BackupFailure> = .success(())
    private var _enrols = 0, _checks = 0, _runs = 0, _cleared: [String] = []
    var enrols: Int { lock.lock(); defer { lock.unlock() }; return _enrols }
    var checks: Int { lock.lock(); defer { lock.unlock() }; return _checks }
    var runs: Int { lock.lock(); defer { lock.unlock() }; return _runs }
    var cleared: [String] { lock.lock(); defer { lock.unlock() }; return _cleared }

    func diagnose(words: [String]) -> WordsCheck { wordsCheck }
    func probe(_ c: BackupCredentials) -> Result<Void, BackupFailure> { probeResult }
    func enrol(_ c: BackupCredentials, key: RecoveryKeyInput) -> Result<RecoveredEnrollment, BackupFailure> {
        lock.lock(); _enrols += 1; lock.unlock()
        return enrolResult
    }
    var confirmResult: Result<Void, BackupFailure> = .success(())
    private var _confirms = 0
    var confirms: Int { lock.lock(); defer { lock.unlock() }; return _confirms }
    func confirmEnrolled(_ c: BackupCredentials, key: RecoveryKeyInput, enrollment: RecoveredEnrollment) -> Result<Void, BackupFailure> {
        lock.lock(); _confirms += 1; lock.unlock()
        return confirmResult
    }
    func list(_ c: BackupCredentials, groupKey: Data, appVersion: String) -> Result<[RestorePickerRow], BackupFailure> { listResult }
    func check(_ c: BackupCredentials, groupKey: Data, job: RestoreJob, cancel: BackupCancel, progress: @escaping @Sendable (Int64) -> Void) -> Result<Void, BackupFailure> {
        lock.lock(); _checks += 1; lock.unlock()
        return checkResult
    }
    func run(_ c: BackupCredentials, groupKey: Data, newLibraryKey: Data?, job: RestoreJob, cancel: BackupCancel, progress: @escaping @Sendable (Int64) -> Void) -> Result<Void, BackupFailure> {
        lock.lock(); _runs += 1; lock.unlock()
        progress(10)
        return runResult
    }
    func clearCache(_ directory: String) { lock.lock(); _cleared.append(directory); lock.unlock() }
}

@MainActor
final class LibraryRestoreModelTests: XCTestCase {
    private var engine: FakeRestoreEngine!
    private var events: [String] = []
    private var closed = 0
    private var free: Int64 = 1 << 40
    private var otherComputers = false
    private var stageResult = true
    private var swapReady = false
    private var swapFailureOnRecord = false
    private let now = Date(timeIntervalSince1970: 1_800_000_000)
    private let row = RestorePickerRow(id: "s1", createdAtMs: 1_700_000_000_000, bytes: 400_000_000, deviceName: "Mike's MacBook", state: .openable)

    override func setUp() {
        engine = FakeRestoreEngine()
        events = []
        closed = 0
        free = 1 << 40
        otherComputers = false
        stageResult = true
        swapReady = false
        swapFailureOnRecord = false
    }

    var snapshotWorks = true
    var canRestartNow = true

    private func makeModel(mode: LibraryRestoreModel.Mode = .newComputer) -> LibraryRestoreModel {
        LibraryRestoreModel(actions: .init(
            engine: engine,
            credentials: { BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "id-token-secret", devicePublicKey: "dk") },
            beginEnrol: { [unowned self] in events.append("begin") },
            endEnrolWithoutKey: { [unowned self] in events.append("end:\($0)") },
            saveKey: { [unowned self] _ in events.append("save") },
            release: { [unowned self] _ in events.append("release") },
            startNewLibrary: { [unowned self] in events.append("newLibrary") },
            otherComputersSignedIn: { [unowned self] in otherComputers },
            pickFile: { "file text" },
            newLibraryKey: { Data(repeating: 9, count: 32) },
            job: { RestoreJob(snapshotId: $0, appVersion: "1", cacheDir: "/tmp/c", destLibrary: "/tmp/d", modelsDir: "/tmp/m", newDeviceId: "dev") },
            freeDiskBytes: { [unowned self] in free },
            appVersion: "1",
            now: { [unowned self] in now },
            stageSwap: { [unowned self] in events.append("stage"); return stageResult },
            swapIsReady: { [unowned self] in swapReady },
            takeSwapFailure: { [unowned self] in defer { swapFailureOnRecord = false }; return swapFailureOnRecord },
            restart: { [unowned self] in events.append("restart") },
            canRestart: { [unowned self] in canRestartNow },
            snapshotCurrent: { [unowned self] in events.append("snapshot"); return snapshotWorks }),
            mode: mode,
            onClose: { [unowned self] in closed += 1 })
    }

    func testAnEnrolmentConfirmsTheKeyAndAFailedConfirmationDoesNotStopTheRestore() async {
        engine.confirmResult = .failure(BackupFailure(code: "offline", message: ""))
        let model = makeModel()
        await enrolWith(model)
        await model.confirmation?.value
        XCTAssertEqual(engine.confirms, 1)
        XCTAssertEqual(model.step, .noBackups)
    }

    func testARefusedEnrolmentConfirmsNothing() async {
        engine.enrolResult = .failure(BackupFailure(code: "wrong_key", message: ""))
        let model = makeModel()
        await enrolWith(model)
        XCTAssertNil(model.confirmation)
        XCTAssertEqual(engine.confirms, 0)
    }

    private func enrolWith(_ model: LibraryRestoreModel) async {
        model.chooseWords()
        model.wordsText = (1...24).map { "word\($0)" }.joined(separator: " ")
        model.submitWords()
        await model.continueAfterNotice()
    }

    func testTheEntryIsOfferedOnlyWhenTheAccountHasAKeyOrIsLocked() async {
        let m = makeModel()
        await m.probe()
        XCTAssertTrue(m.canOffer)
        engine.probeResult = .failure(BackupFailure(code: "no_recovery_key", message: ""))
        let none = makeModel()
        await none.probe()
        XCTAssertFalse(none.canOffer)
        engine.probeResult = .failure(BackupFailure(code: "recovery_paused", message: ""))
        let locked = makeModel()
        await locked.probe()
        XCTAssertTrue(locked.canOffer)
    }

    func testALocalWordProblemNeverReachesTheServerAndNamesOnlyAPosition() async {
        let m = makeModel()
        m.chooseWords()
        m.wordsText = (1...24).map { "w\($0)" }.joined(separator: " ")
        engine.wordsCheck = .badWord(7)
        m.submitWords()
        XCTAssertEqual(m.problem, "Word 7 is not a valid word.")
        engine.wordsCheck = .badChecksum
        m.submitWords()
        XCTAssertEqual(m.problem, LibraryRestoreCopy.badChecksum)
        XCTAssertEqual(m.step, .words)
        XCTAssertEqual(engine.enrols, 0)
    }

    func testContinueNeedsTwentyFourWords() {
        let m = makeModel()
        m.wordsText = "one two three"
        XCTAssertFalse(m.canSubmitWords)
        m.wordsText = (1...24).map { "w\($0)" }.joined(separator: "\n")
        XCTAssertTrue(m.canSubmitWords)
    }

    func testTheSignOutNoticeComesBeforeTheEnrolment() async {
        let m = makeModel()
        m.chooseWords()
        m.wordsText = (1...24).map { "w\($0)" }.joined(separator: " ")
        m.submitWords()
        XCTAssertEqual(m.step, .signOutNotice)
        XCTAssertEqual(engine.enrols, 0)
        m.cancelNotice()
        XCTAssertEqual(m.step, .words)
        XCTAssertEqual(engine.enrols, 0)
    }

    func testAWrongKeyIsTheFixedLineWithNoHintAndTheMarkerIsCleared() async {
        engine.enrolResult = .failure(BackupFailure(code: "wrong_key", message: "x"))
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.problem, "That is not the right key.")
        XCTAssertEqual(m.step, .words)
        XCTAssertEqual(events, ["begin", "end:false"])
    }

    func testTheLockShowsWhenItOpensFromTheServersWaitOrTenMinutes() async {
        engine.enrolResult = .failure(BackupFailure(code: "recovery_paused", message: "", retryAfterSeconds: 120))
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.step, .locked(until: now.addingTimeInterval(120)))
        XCTAssertTrue(m.lockedLine?.hasPrefix("Too many tries. This account is locked until ") ?? false)
        engine.enrolResult = .failure(BackupFailure(code: "recovery_paused", message: ""))
        let m2 = makeModel()
        await enrolWith(m2)
        XCTAssertEqual(m2.step, .locked(until: now.addingTimeInterval(600)))
    }

    func testAnAnswerLostInTheNetworkKeepsTheMarker() async {
        engine.enrolResult = .failure(BackupFailure(code: "offline", message: ""))
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.problem, "Could not reach the server.")
        XCTAssertEqual(events, ["begin", "end:true"])
    }

    func testNoBackupsAndContinueStartsSync() async {
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.step, .noBackups)
        XCTAssertEqual(events, ["begin", "save"])
        await m.continueWithoutRestore()
        XCTAssertEqual(events.last, "release")
        XCTAssertEqual(closed, 1)
    }

    func testAPlanWithNoHostedBackupsIsTheSameNoBackupsScreen() async {
        engine.listResult = .failure(BackupFailure(code: "not_available", message: "x"))
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.step, .noBackups)
    }

    func testThePickerRowAndTheRestoreToReady() async {
        engine.listResult = .success([row])
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.step, .picker)
        XCTAssertEqual(m.selected, "s1")
        XCTAssertTrue(m.rowText(row).hasSuffix(". Mike's MacBook. 0.4 GB."), m.rowText(row))
        await m.restoreSelected()
        XCTAssertEqual(m.step, .ready)
        XCTAssertEqual(engine.checks, 1)
        XCTAssertEqual(engine.runs, 1)
        XCTAssertFalse(events.contains("release"), "sync stays held until the swap")
    }

    func testAComputerWithNoNameIsUnknown() {
        let m = makeModel()
        let r = RestorePickerRow(id: "x", createdAtMs: 0, bytes: 1, deviceName: nil, state: .unreadable)
        XCTAssertTrue(m.rowText(r).contains("Unknown computer"))
    }

    func testRowsThatCannotOpenSayWhy() async {
        engine.listResult = .success([RestorePickerRow(id: "n", createdAtMs: 0, bytes: 1, deviceName: nil, state: .newer),
                                      RestorePickerRow(id: "u", createdAtMs: 0, bytes: 1, deviceName: nil, state: .unreadable)])
        let m = makeModel()
        await enrolWith(m)
        m.selected = "n"
        await m.restoreSelected()
        XCTAssertEqual(m.pickerNotice, LibraryRestoreCopy.newer)
        m.selected = "u"
        await m.restoreSelected()
        XCTAssertEqual(m.pickerNotice, LibraryRestoreCopy.cannotOpen)
        XCTAssertEqual(engine.checks, 0)
    }

    func testAFailedDryRunKeepsThePickerOpenAndDropsTheCache() async {
        engine.listResult = .success([row])
        engine.checkResult = .failure(BackupFailure(code: "damaged", message: ""))
        let m = makeModel()
        await enrolWith(m)
        await m.restoreSelected()
        XCTAssertEqual(m.step, .picker)
        XCTAssertEqual(m.pickerNotice, "This backup cannot be opened. Pick another backup.")
        XCTAssertEqual(engine.cleared, ["/tmp/c"])
        XCTAssertEqual(engine.runs, 0)
    }

    func testANewerBackupAsksForAnUpdate() async {
        engine.listResult = .success([row])
        engine.checkResult = .failure(BackupFailure(code: "newer_than_this_app", message: ""))
        let m = makeModel()
        await enrolWith(m)
        await m.restoreSelected()
        XCTAssertEqual(m.pickerNotice, "This backup was made by a newer Whimbrel. Update Whimbrel first.")
    }

    func testAnInterruptedDownloadSaysTheLibraryIsUnchangedAndTryAgainResumes() async {
        engine.listResult = .success([row])
        engine.runResult = .failure(BackupFailure(code: "offline", message: ""))
        let m = makeModel()
        await enrolWith(m)
        await m.restoreSelected()
        XCTAssertEqual(m.step, .failed(.interrupted))
        XCTAssertTrue(engine.cleared.isEmpty, "the pieces stay for the next try")
        engine.runResult = .success(())
        await m.tryAgain()
        XCTAssertEqual(m.step, .ready)
    }

    func testNotEnoughSpaceNamesWhatIsNeededAndWritesNothing() async {
        engine.listResult = .success([row])
        free = 1_000_000_000
        let m = makeModel()
        await enrolWith(m)
        await m.restoreSelected()
        XCTAssertEqual(m.step, .failed(.lowDisk(needed: 1_200_000_000)))
        XCTAssertEqual(LibraryRestoreCopy.lowDisk(needed: 2_400_000_000), "Not enough space to restore: needs 2.4 GB.")
        XCTAssertEqual(engine.checks, 0)
    }

    func testTheProgressWords() {
        XCTAssertEqual(LibraryRestoreCopy.downloading(done: 1_200_000_000, total: 2_100_000_000), "Restoring: 1.2 of 2.1 GB.")
        XCTAssertEqual(LibraryRestoreCopy.indexing(percent: 40), "Keyword search works now. Search by meaning is still being built: 40 percent.")
    }

    func testCancellingThePickerLetsSyncStart() async {
        engine.listResult = .success([row])
        let m = makeModel()
        await enrolWith(m)
        await m.continueWithoutRestore()
        XCTAssertEqual(events.last, "release")
    }

    func testTheLostKeyExitUsesTheAccountReset() async {
        let m = makeModel()
        m.chooseNoKey()
        XCTAssertEqual(m.step, .noKey)
        m.confirmStartNewLibrary()
        XCTAssertEqual(m.step, .confirmNewLibrary)
        await m.startNewLibrary()
        XCTAssertEqual(events, ["newLibrary"])
        XCTAssertEqual(closed, 1)
        XCTAssertEqual(engine.enrols, 0)
    }

    func testWordsAreDroppedAfterTheEnrolmentAndOnClose() async {
        let m = makeModel()
        await enrolWith(m)
        XCTAssertEqual(m.wordsText, "")
        m.chooseWords()
        m.wordsText = "secret words here"
        m.close()
        XCTAssertEqual(m.wordsText, "")
    }

    func testAFileThatWillNotOpenAsksToCheckThePassphrase() async {
        engine.enrolResult = .failure(BackupFailure(code: "wrong_passphrase", message: ""))
        let m = makeModel()
        m.chooseFile()
        XCTAssertEqual(m.step, .filePassphrase)
        m.passphrase = "x"
        m.submitFile()
        await m.continueAfterNotice()
        XCTAssertEqual(m.step, .filePassphrase)
        XCTAssertEqual(m.problem, LibraryRestoreCopy.wrongFilePassphrase)
    }
}

extension LibraryRestoreModelTests {
    func testGoingBackEnrolsAsANewIdentityThenAsksFirstThenBacksUpBeforeBuilding() async {
        engine.listResult = .success([row])
        let m = makeModel(mode: .existingLibrary)
        await m.open()
        await enrolWith(m)
        XCTAssertEqual(m.step, .picker)
        XCTAssertEqual(engine.enrols, 1, "the same recovery-key path as a new computer")
        await m.restoreSelected()
        XCTAssertEqual(m.step, .confirmGoBack)
        XCTAssertEqual(
            LibraryRestoreCopy.confirmGoBack,
            "Restore this backup? Whimbrel saves what you have now, builds the restored library beside it, and switches after a restart. Syncing stays paused until you keep it.")
        XCTAssertEqual(engine.runs, 0, "nothing is built before the person agrees")
        XCTAssertFalse(events.contains("snapshot"))
        m.cancelGoBack()
        XCTAssertEqual(m.step, .picker)
        await m.restoreSelected()
        await m.confirmGoBack()
        XCTAssertEqual(m.step, .ready)
        XCTAssertEqual(events.filter { $0 == "snapshot" || $0 == "stage" }, ["snapshot", "stage"], "saved first, built, then marked for the switch")
        XCTAssertEqual(engine.runs, 1)
    }

    func testAFailedBeforeRestoreBackupStopsTheRestoreAndBuildsNothing() async {
        engine.listResult = .success([row])
        snapshotWorks = false
        let m = makeModel(mode: .existingLibrary)
        await m.open()
        await enrolWith(m)
        await m.restoreSelected()
        await m.confirmGoBack()
        XCTAssertEqual(m.step, .failed(.snapshotFailed))
        XCTAssertEqual(
            LibraryRestoreCopy.snapshotFailed, "Couldn't back up this library first. Restore stopped. Your library is unchanged.")
        XCTAssertEqual(engine.runs, 0)
        XCTAssertFalse(events.contains("stage"))
        // Try again asks again and backs up again.
        snapshotWorks = true
        await m.tryAgain()
        XCTAssertEqual(m.step, .confirmGoBack)
        await m.confirmGoBack()
        XCTAssertEqual(m.step, .ready)
    }

    func testRestartIsOffWhileARecordingRunsAndSaysWhy() async {
        canRestartNow = false
        let m = makeModel(mode: .existingLibrary)
        XCTAssertFalse(m.canRestart)
        XCTAssertEqual(LibraryRestoreCopy.recordingBlocksRestart, "Finish the recording to restart.")
        XCTAssertEqual(LibraryRestoreCopy.goBackReady, "Your earlier library is ready. Restart Whimbrel to switch back.")
    }

    func testANewComputerNeverAsksOrSavesAnything() async {
        engine.listResult = .success([row])
        let m = makeModel()
        await enrolWith(m)
        await m.restoreSelected()
        XCTAssertEqual(m.step, .ready)
        XCTAssertFalse(events.contains("snapshot"))
    }
}

final class RestoreIndexingProgressTests: XCTestCase {
    func testThePercentAndTheContractLine() {
        let p = RestoreIndexingProgress(done: 40, total: 100)
        XCTAssertEqual(p.percent, 40)
        XCTAssertEqual(p.line, "Keyword search works now. Search by meaning is still being built: 40 percent.")
    }

    func testAFinishedOrEmptyIndexShowsNoLine() {
        XCTAssertNil(RestoreIndexingProgress(done: 100, total: 100).line)
        XCTAssertNil(RestoreIndexingProgress(done: 0, total: 0).line)
        XCTAssertEqual(RestoreIndexingProgress(done: 999, total: 1000).percent, 99)
    }

    func testDecodesCoresAnswer() {
        XCTAssertEqual(RestoreIndexingProgress.decode(#"{"ok":true,"done":3,"total":9,"flush_owed":null}"#), RestoreIndexingProgress(done: 3, total: 9))
        XCTAssertNil(RestoreIndexingProgress.decode(#"{"ok":false,"code":"io"}"#))
    }
}
