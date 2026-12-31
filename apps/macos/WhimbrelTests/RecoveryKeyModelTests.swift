import AppKit
import SwiftUI
import XCTest
@testable import Whimbrel

/// A recovery engine with fixed words and a scripted server. The check itself is core's (the real C ABI).
final class FakeRecoveryKeyEngine: RecoveryKeyEngine, @unchecked Sendable {
    private let live = LiveRecoveryKeyEngine()
    private let lock = NSLock()
    let words: [String]
    var positions = [4, 11, 19]
    var putResult: Result<Void, BackupFailure> = .success(())
    private var _puts: [(accountId: String, words: [String], groupKey: Data)] = []
    var puts: [(accountId: String, words: [String], groupKey: Data)] { lock.lock(); defer { lock.unlock() }; return _puts }

    init() { words = LiveRecoveryKeyEngine().generateWords() ?? [] }

    func generateWords() -> [String]? { words }
    func checkPositions() -> [Int] { positions }
    func check(words: [String], positions: [Int], typed: [String]) -> Bool { live.check(words: words, positions: positions, typed: typed) }
    func sealedFile(words: [String], passphrase: String) -> String? { live.sealedFile(words: words, passphrase: passphrase) }
    func putFirst(_ credentials: BackupCredentials, accountId: String, words: [String], groupKey: Data) -> Result<Void, BackupFailure> {
        lock.lock(); _puts.append((accountId, words, groupKey)); lock.unlock()
        return putResult
    }
    var diagnosis: WordsCheck = .ok
    /// Answers for `replace`, in order; success once they run out.
    var replaceResults: [Result<Void, BackupFailure>] = []
    private var _replaces: [(current: [String], new: [String]?)] = []
    var replaces: [(current: [String], new: [String]?)] { lock.lock(); defer { lock.unlock() }; return _replaces }

    func diagnose(words: [String]) -> WordsCheck { diagnosis }
    func replace(
        _ credentials: BackupCredentials, accountId: String, current: RecoveryKeyInput, newWords: [String]?, groupKey: Data
    ) -> Result<Void, BackupFailure> {
        lock.lock(); defer { lock.unlock() }
        var given: [String] = []
        if case let .words(w) = current { given = w }
        _replaces.append((given, newWords))
        return replaceResults.isEmpty ? .success(()) : replaceResults.removeFirst()
    }
}

@MainActor
final class RecoveryKeyModelTests: XCTestCase {
    private var engine: FakeRecoveryKeyEngine!
    private var status: BackupServerStatus?
    private var hasGroupKey = true
    private var signedIn = true
    private var copies: [String] = []
    private var savedFiles: [String] = []
    private var confirmedCount = 0
    private var closed = 0

    override func setUp() {
        super.setUp()
        engine = FakeRecoveryKeyEngine()
        status = .fixture(keyExists: false)
        hasGroupKey = true
        signedIn = true
        copies = []
        savedFiles = []
        confirmedCount = 0
        closed = 0
    }

    private func makeModel(confirmed: (() async -> Void)? = nil) -> RecoveryKeyModel {
        RecoveryKeyModel(actions: .init(
            engine: engine,
            credentials: { [unowned self] in
                signedIn ? BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "id-token-secret", devicePublicKey: "device-key") : nil
            },
            groupKey: { [unowned self] in hasGroupKey ? Data(repeating: 7, count: 32) : nil },
            status: { [unowned self] in status },
            copy: { [unowned self] in copies.append($0) },
            saveFile: { [unowned self] in savedFiles.append($0); return .saved(path: "/tmp/x.txt", sameDiskAsDatabase: false) },
            print: { _ in .printed },
            minimumPassphrase: 12,
            confirmed: confirmed ?? { [unowned self] in confirmedCount += 1 }),
            onClose: { [unowned self] in closed += 1 })
    }

    private func typeBack(_ model: RecoveryKeyModel, wrongAt: Int? = nil) {
        model.typed = engine.positions.enumerated().map { i, p in i == wrongAt ? "zzzz" : engine.words[p - 1].uppercased() + " " }
    }

    private let oldWords = (1...24).map { "old\($0)" }

    private func proving(replace: Bool) async -> RecoveryKeyModel {
        status = .fixture(keyExists: true)
        let model = makeModel()
        model.startProving(replace: replace)
        model.currentWordsText = oldWords.joined(separator: " ")
        await model.submitCurrent()
        return model
    }

    func testConfirmSavesTheSameKeyAgainAndCloses() async {
        let model = await proving(replace: false)
        XCTAssertEqual(engine.replaces.count, 1)
        XCTAssertEqual(engine.replaces.first?.current, oldWords)
        XCTAssertNil(engine.replaces.first?.new)
        XCTAssertEqual(confirmedCount, 1)
        XCTAssertEqual(closed, 1)
        XCTAssertEqual(model.currentWordsText, "")
    }

    func testABadWordIsNeverSent() async {
        engine.diagnosis = .badWord(3)
        let model = await proving(replace: false)
        XCTAssertTrue(engine.replaces.isEmpty)
        XCTAssertEqual(model.failure, LibraryRestoreCopy.badWord(3))
    }

    func testAWrongKeyIsSaidAndNothingIsConfirmed() async {
        engine.replaceResults = [.failure(BackupFailure(code: "wrong_key", message: ""))]
        let model = await proving(replace: true)
        XCTAssertEqual(model.failure, LibraryRestoreCopy.wrongKey)
        XCTAssertEqual(model.step, .enterKey)
        XCTAssertEqual(confirmedCount, 0)
    }

    func testReplaceShowsNewWordsThenStoresThemSignedByTheOld() async {
        let model = await proving(replace: true)
        XCTAssertEqual(model.step, .words)
        XCTAssertEqual(model.words, engine.words)
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(engine.replaces.count, 2)
        XCTAssertEqual(engine.replaces.last?.current, oldWords)
        XCTAssertEqual(engine.replaces.last?.new, engine.words)
        XCTAssertTrue(engine.puts.isEmpty)
        XCTAssertEqual(closed, 1)
        XCTAssertTrue(model.words.isEmpty)
    }

    func testAWrongKeyAfterALostAnswerAsksWithTheNewKey() async {
        let model = await proving(replace: true)
        engine.replaceResults = [.failure(BackupFailure(code: "wrong_key", message: ""))]
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(engine.replaces.count, 3)
        XCTAssertEqual(engine.replaces.last?.current, engine.words)
        XCTAssertNil(engine.replaces.last?.new)
        XCTAssertEqual(model.step, .done)
    }

    func testAnUnreachableServerKeepsTheNewWordsForAnotherTry() async {
        let model = await proving(replace: true)
        engine.replaceResults = [.failure(BackupFailure(code: "offline", message: ""))]
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(model.failure, RecoveryKeyCopy.replaceUnreachable)
        XCTAssertEqual(model.step, .check)
        XCTAssertEqual(model.words, engine.words)
    }

    func testStartShowsTwentyFourWordsAndNothingIsStored() {
        let model = makeModel()
        model.start()
        XCTAssertEqual(model.step, .words)
        XCTAssertEqual(model.words.count, 24)
        XCTAssertTrue(engine.puts.isEmpty)
        XCTAssertEqual(confirmedCount, 0)
    }

    func testAnAccountWithAKeyGetsNoNewWords() {
        status = .fixture(keyExists: true)
        let model = makeModel()
        model.start()
        XCTAssertEqual(model.step, .alreadySaved)
        XCTAssertTrue(model.words.isEmpty)
    }

    func testCheckIsDisabledUntilAllThreeFieldsHaveText() {
        let model = makeModel()
        model.start()
        model.goToCheck()
        XCTAssertEqual(model.positions, [4, 11, 19])
        XCTAssertFalse(model.canCheck)
        model.typed = ["a", "b", " "]
        XCTAssertFalse(model.canCheck)
        model.typed = ["a", "b", "c"]
        XCTAssertTrue(model.canCheck)
    }

    func testWrongWordsShowTheLineAndStoreNothing() async {
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model, wrongAt: 1)
        await model.check()
        XCTAssertTrue(model.wrong)
        XCTAssertEqual(model.step, .check)
        XCTAssertTrue(engine.puts.isEmpty)
        XCTAssertEqual(confirmedCount, 0)
        model.typed[1] = "x"
        XCTAssertFalse(model.wrong, "editing a field clears the line")
    }

    func testRightWordsStoreTheKeyThenConfirmAndForgetTheWords() async {
        let model = makeModel()
        model.start()
        let words = model.words
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(engine.puts.count, 1)
        XCTAssertEqual(engine.puts.first?.accountId, "acct")
        XCTAssertEqual(engine.puts.first?.words, words)
        XCTAssertEqual(engine.puts.first?.groupKey, Data(repeating: 7, count: 32))
        XCTAssertEqual(confirmedCount, 1)
        XCTAssertEqual(model.step, .done)
        XCTAssertTrue(model.words.isEmpty)
        XCTAssertEqual(closed, 1)
    }

    func testAFailedPutDoesNotConfirmAndKeepsTheWordsForTryAgain() async {
        engine.putResult = .failure(BackupFailure(code: "server_error", message: "boom"))
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(confirmedCount, 0)
        XCTAssertEqual(model.step, .check)
        XCTAssertEqual(model.failure, RecoveryKeyCopy.notSaved)
        XCTAssertEqual(model.words.count, 24)
        engine.putResult = .success(())
        await model.check()
        XCTAssertEqual(confirmedCount, 1)
    }

    func testOfflineSaysTheServerCouldNotBeReached() async {
        engine.putResult = .failure(BackupFailure(code: "offline", message: ""))
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(model.failure, RecoveryKeyCopy.serverUnreachable)
    }

    func testAKeySavedElsewhereMeanwhileEndsOnAlreadySaved() async {
        engine.putResult = .failure(BackupFailure(code: "proof_required", message: ""))
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(model.step, .alreadySaved)
        XCTAssertTrue(model.words.isEmpty)
        XCTAssertEqual(confirmedCount, 0)
    }

    func testNoSyncKeyStoresNothing() async {
        hasGroupKey = false
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertTrue(engine.puts.isEmpty)
        XCTAssertEqual(model.failure, RecoveryKeyCopy.noSyncKey)
    }

    func testCancelStoresNothingAndForgetsTheWords() {
        let model = makeModel()
        model.start()
        model.goToCheck()
        model.cancel()
        XCTAssertTrue(model.words.isEmpty)
        XCTAssertTrue(engine.puts.isEmpty)
        XCTAssertEqual(confirmedCount, 0)
        XCTAssertEqual(closed, 1)
    }

    func testTheLibraryKeyButtonClosesAndOpensItsScreenStoringNothing() {
        var opened = 0
        var actions = makeModel().actions
        actions.openLibraryKey = { opened += 1 }
        let model = RecoveryKeyModel(actions: actions, onClose: { [unowned self] in closed += 1 })
        model.start()
        model.openLibraryKey()
        XCTAssertEqual(opened, 1)
        XCTAssertEqual(closed, 1)
        XCTAssertTrue(model.words.isEmpty)
        XCTAssertTrue(engine.puts.isEmpty)
    }

    func testShowMyWordsAgainGoesBackWithTheSameWords() {
        let model = makeModel()
        model.start()
        let words = model.words
        model.goToCheck()
        model.showWordsAgain()
        XCTAssertEqual(model.step, .words)
        XCTAssertEqual(model.words, words)
    }

    func testTheWordsReachTheCopyActionOnlyWhenCopyIsPressed() async {
        let model = makeModel()
        model.start()
        model.goToCheck()
        typeBack(model, wrongAt: 0)
        await model.check()
        XCTAssertTrue(copies.isEmpty)
        model.showWordsAgain()
        model.copyWords()
        XCTAssertEqual(copies, [engine.words.joined(separator: " ")])
        XCTAssertNotNil(model.copiedAt)
    }

    func testTheSavedFileIsSealedAndNeedsMatchingPassphrases() async {
        let model = makeModel()
        model.start()
        model.filePassphrase = "a long enough passphrase"
        model.fileConfirmation = "a long enough passphrasX"
        XCTAssertFalse(model.canSaveFile)
        model.fileConfirmation = model.filePassphrase
        XCTAssertTrue(model.canSaveFile)
        await model.saveFile()
        XCTAssertTrue(model.fileSaved)
        XCTAssertEqual(savedFiles.count, 1)
        XCTAssertTrue(savedFiles[0].hasPrefix("whimbrel-account-recovery 1\n"))
        XCTAssertFalse(engine.words.contains { savedFiles[0].contains(" \($0) ") })
    }

    func testTheWordsNeverReachDefaultsOrFailureLines() async {
        let before = UserDefaults.standard.dictionaryRepresentation().description
        engine.putResult = .failure(BackupFailure(code: "server_error", message: "boom"))
        let model = makeModel()
        model.start()
        model.copyWords()
        model.goToCheck()
        typeBack(model)
        await model.check()
        let after = UserDefaults.standard.dictionaryRepresentation().description
        let phrase = engine.words.joined(separator: " ")
        XCTAssertFalse(after.contains(phrase))
        XCTAssertEqual(before.contains(phrase), false)
        // The fixed sentence and nothing else. A random word ("key", "over") can be part of it by chance.
        XCTAssertEqual(model.failure, RecoveryKeyCopy.notSaved)
        XCTAssertFalse(BackupsCardActions.details(failure: BackupFailure(code: "server_error", message: "boom"), appVersion: "1").contains(phrase))
    }

    // MARK: The gate: no upload before the key is confirmed

    private func makeScheduler(_ backups: ScriptedBackupEngine, kv: KVBox) -> BackupScheduler {
        BackupScheduler(environment: .init(
            engine: backups,
            now: { Date(timeIntervalSince1970: 1_800_000_000) },
            kvGet: { kv.values[$0] },
            kvSet: { kv.values[$0] = $1 },
            credentials: { BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "t", devicePublicKey: "d") },
            groupKey: { Data(repeating: 7, count: 32) },
            libraryKey: { nil },
            onAC: { true }, asleep: { false }, metered: { false }, freeDiskBytes: { 1_000_000 },
            libraryPath: "/tmp/library.sqlite", scratchDirectory: "/tmp/scratch", deviceId: "dev-1",
            deviceName: { "Test Mac" }, appVersion: "1.0.0"))
    }

    final class KVBox { var values: [String: String] = [:] }

    func testNoBackupRunsUntilTheKeyIsStoredAndTypedBack() async {
        let backups = ScriptedBackupEngine()
        let kv = KVBox()
        let scheduler = makeScheduler(backups, kv: kv)
        await scheduler.loadState()
        await scheduler.refreshStatus()
        await scheduler.backUpNow()
        XCTAssertTrue(backups.runs.isEmpty, "no key: Back up now does not upload")

        // Wrong words, then Cancel: still nothing.
        let model = makeModel(confirmed: { await scheduler.recoveryKeySaved() })
        model.start()
        model.goToCheck()
        typeBack(model, wrongAt: 2)
        await model.check()
        model.cancel()
        await scheduler.backUpNow()
        XCTAssertTrue(backups.runs.isEmpty)
        XCTAssertNil(kv.values["backup:key_confirmed"])

        // A failed put: still nothing.
        engine.putResult = .failure(BackupFailure(code: "server_error", message: ""))
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        await scheduler.backUpNow()
        XCTAssertTrue(backups.runs.isEmpty)

        // Stored and typed back: the first backup may start.
        engine.putResult = .success(())
        await model.check()
        XCTAssertEqual(kv.values["backup:key_confirmed"], "1")
        XCTAssertEqual(kv.values["backup:enabled"], "1")
        await scheduler.finished()
        XCTAssertFalse(backups.runs.isEmpty)
    }

    func testAFreeAccountThatSavedAKeyNeverUploads() async {
        let backups = ScriptedBackupEngine()
        backups.statusResult = .success(.fixture(available: true, eligible: false, access: "none", reason: "plan", keyExists: false))
        let kv = KVBox()
        let scheduler = makeScheduler(backups, kv: kv)
        await scheduler.loadState()
        await scheduler.refreshStatus()
        status = scheduler.status
        let model = makeModel(confirmed: { await scheduler.recoveryKeySaved() })
        model.start()
        model.goToCheck()
        typeBack(model)
        await model.check()
        XCTAssertEqual(kv.values["backup:key_confirmed"], "1")
        await scheduler.backUpNow()
        await scheduler.finished()
        XCTAssertTrue(backups.runs.isEmpty)
    }
}

/// The live engine through the real C ABI, with no server.
final class RecoveryKeyBridgeTests: XCTestCase {
    func testWordsPositionsCheckAndFile() {
        let engine = LiveRecoveryKeyEngine()
        let words = try! XCTUnwrap(engine.generateWords())
        XCTAssertEqual(words.count, 24)
        let p = engine.checkPositions()
        XCTAssertEqual(p.count, 3)
        XCTAssertEqual(p, p.sorted())
        XCTAssertTrue(engine.check(words: words, positions: p, typed: p.map { words[$0 - 1] }))
        XCTAssertFalse(engine.check(words: words, positions: p, typed: ["a", "b", "c"]))
        let file = try! XCTUnwrap(engine.sealedFile(words: words, passphrase: "a long enough passphrase"))
        XCTAssertTrue(file.hasPrefix("whimbrel-account-recovery 1\n"))
        XCTAssertNil(engine.sealedFile(words: words, passphrase: "short"))
    }

    func testAPutWithoutAServerIsOfflineAndAShortKeyIsRefused() {
        let engine = LiveRecoveryKeyEngine()
        let words = engine.generateWords()!
        let creds = BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "t", devicePublicKey: "d")
        if case .success = engine.putFirst(creds, accountId: "acct", words: words, groupKey: Data(count: 16)) { XCTFail("16 bytes") }
        switch engine.putFirst(creds, accountId: "acct", words: words, groupKey: Data(count: 32)) {
        case .success: XCTFail("no server is listening")
        case .failure(let f): XCTAssertEqual(f.code, "offline")
        }
    }

    func testConfirmAndReplaceReachCoreWithEachArgumentInItsPlace() {
        let engine = LiveRecoveryKeyEngine()
        let words = engine.generateWords()!
        let new = engine.generateWords()!
        let creds = BackupCredentials(baseURL: "http://127.0.0.1:1", idToken: "t", devicePublicKey: "d")
        let file = engine.sealedFile(words: words, passphrase: "a long enough passphrase")!
        func code(_ r: Result<Void, BackupFailure>) -> String {
            if case let .failure(f) = r { return f.code }
            return "ok"
        }
        func replace(_ current: RecoveryKeyInput, _ newWords: [String]?) -> String {
            code(engine.replace(creds, accountId: "acct", current: current, newWords: newWords, groupKey: Data(count: 32)))
        }
        XCTAssertEqual(replace(.words(words), nil), "offline")
        XCTAssertEqual(replace(.words(words), new), "offline")
        XCTAssertEqual(replace(.file(text: file, passphrase: "a long enough passphrase"), nil), "offline")
        XCTAssertEqual(replace(.file(text: file, passphrase: "not the passphrase at all"), nil), "wrong_passphrase")
        let enrolled = RecoveredEnrollment(
            accountId: "acct", tursoToken: "t", tursoDatabaseUrl: "u", groupKey: Data(count: 32), recoveryBlob: "AQ==", recoveryVersion: 1)
        XCTAssertEqual(code(LiveRestoreEngine().confirmEnrolled(creds, key: .words(words), enrollment: enrolled)), "offline")
    }

    @MainActor
    func testCopyMarksThePasteboardConcealedAndClearsItAfterSixtySeconds() {
        let board = NSPasteboard(name: NSPasteboard.Name("whimbrel-recovery-test-\(UUID().uuidString)"))
        var pending: [(TimeInterval, @MainActor () -> Void)] = []
        RecoveryPasteboard.copy("one two", pasteboard: board, after: { pending.append(($0, $1)) })
        XCTAssertEqual(board.string(forType: .string), "one two")
        XCTAssertTrue(board.types?.contains(NSPasteboard.PasteboardType("org.nspasteboard.ConcealedType")) == true)
        XCTAssertEqual(pending.map(\.0), [60])
        pending[0].1()
        XCTAssertNil(board.string(forType: .string), "still the words after 60 seconds: cleared")
        board.releaseGlobally()
    }

    @MainActor
    func testTheClearLeavesAnythingCopiedSince() {
        let board = NSPasteboard(name: NSPasteboard.Name("whimbrel-recovery-test-\(UUID().uuidString)"))
        var pending: [@MainActor () -> Void] = []
        RecoveryPasteboard.copy("one two", pasteboard: board, after: { pending.append($1) })
        board.clearContents()
        board.setString("something else", forType: .string)
        pending[0]()
        XCTAssertEqual(board.string(forType: .string), "something else")
        board.releaseGlobally()
    }
}

/// The account key's printed page (task c2): the long warning is its footer, so it must fit in every language too.
@MainActor
final class RecoveryKeyPrintPageTests: XCTestCase {
    func testTheAccountKeyPageFitsInEveryLanguage() throws {
        let english = RecoveryKeyCopy.printCopy
        for language in EncryptionPrintPageTests.languages + ["fr-CA"] {
            var c = english
            if language != "en" {
                let path = try XCTUnwrap(Bundle.main.path(forResource: language, ofType: "lproj"), language)
                let table = try XCTUnwrap(Bundle(path: path))
                func t(_ key: String) -> String { table.localizedString(forKey: key, value: key, table: nil) }
                c = EncryptionPrintCopy(title: t(english.title), notice: t(english.notice), footer: t(english.footer), qrLabel: t(english.qrLabel))
                XCTAssertNotEqual(c.footer, english.footer, "\(language): the warning is translated")
            }
            let h = EncryptionPrintPageTests.contentHeight(c, language: language)
            XCTAssertGreaterThan(h, 400, language)
            XCTAssertLessThanOrEqual(h, EncryptionPrintPageTests.inner.height, "\(language): the warning is clipped (\(h))")
        }
    }
}

/// Renders each step of the Recovery screen for review when `WHIMBREL_RECOVERY_SCREENSHOTS=<folder>` is set.
@MainActor
final class RecoveryKeySheetRenderTests: XCTestCase {
    func testRenderEachStep() async throws {
        guard let folder = ProcessInfo.processInfo.environment["WHIMBREL_RECOVERY_SCREENSHOTS"] else {
            throw XCTSkip("Set WHIMBREL_RECOVERY_SCREENSHOTS=<folder> to render the Recovery screen")
        }
        let engine = FakeRecoveryKeyEngine()
        engine.putResult = .failure(BackupFailure(code: "server_error", message: ""))
        let model = RecoveryKeyModel(actions: .init(
            engine: engine, credentials: { BackupCredentials(baseURL: "x", idToken: "t", devicePublicKey: "d") },
            groupKey: { Data(count: 32) }, status: { .fixture(keyExists: false) }, copy: { _ in },
            saveFile: { _ in .cancelled }, print: { _ in .cancelled }, minimumPassphrase: 12, confirmed: {}))
        var hosts: [NSView] = []  // kept alive: a released host fires onDisappear, which clears the words
        func render(_ name: String) throws {
            let host = NSHostingView(rootView: RecoveryKeySheet(model: model).environment(\.colorScheme, .light))
            host.frame = CGRect(origin: .zero, size: host.fittingSize)
            host.layoutSubtreeIfNeeded()
            hosts.append(host)
            let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: rep)
            try XCTUnwrap(rep.representation(using: .png, properties: [:])).write(to: URL(fileURLWithPath: folder).appendingPathComponent("\(name).png"))
        }
        model.start()
        model.copyWords()
        try render("1-words")
        model.goToCheck()
        model.typed = ["one", "two", "three"]
        await model.check()
        try render("2-check-wrong")
        model.typed = engine.positions.map { engine.words[$0 - 1] }
        await model.check()
        try render("3-check-not-saved")
        XCTAssertEqual(hosts.count, 3)
    }
}
