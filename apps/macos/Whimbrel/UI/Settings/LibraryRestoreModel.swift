import Foundation

/// The words of the restore-on-a-new-computer screens. Rows under "Contract" are the approved Communication Contract
/// (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, section 2). The four failure rows at the end were approved by
/// Mike on #1214 (2026-12-04).
enum LibraryRestoreCopy {
    // Contract.
    static let title = String(localized: "Restore my library")
    static let approveElsewhere = String(localized: "Approve on another computer")
    static let useRecoveryKey = String(localized: "Use my recovery key")
    static let typeWords = String(localized: "Type your 24 words")
    static let openFile = String(localized: "Open recovery file")
    static let noKey = String(localized: "I don't have my key")
    static let filePassphrase = String(localized: "Passphrase for this file")
    static let signOutNotice = String(localized: "This signs out your other computers.")
    static let `continue` = String(localized: "Continue")
    static let cancel = String(localized: "Cancel")
    static let wrongKey = String(localized: "That is not the right key.")
    static let badChecksum = String(localized: "These words are not a valid recovery key. Check for a typo or a swapped word.")
    static func badWord(_ n: Int) -> String { String(localized: "Word \(n) is not a valid word.") }
    static func locked(until time: String) -> String { String(localized: "Too many tries. This account is locked until \(time). Try again then.") }
    static let lostKeyWarning = String(localized: "If you lose your recovery key and every computer that was signed in, your Whimbrel data cannot be opened by anyone, including us. We cannot reset it. You can start with a new library.")
    static let startNewLibrary = String(localized: "Start with a new library")
    static let startNewLibraryConfirm = String(localized: "This starts an empty library for your account. Your other computers and your old backups stop working with it. Old backups are deleted after 30 days.")
    static let noBackups = String(localized: "No backups are kept for this account. Your synced data will still come back.")
    static let checking = String(localized: "Checking this backup before changing anything.")
    static let cannotOpen = String(localized: "This backup cannot be opened. Pick another backup.")
    static let interrupted = String(localized: "Restore stopped. Your library is unchanged. Try again.")
    static let tryAgain = String(localized: "Try again")
    static let newer = String(localized: "This backup was made by a newer Whimbrel. Update Whimbrel first.")
    static let ready = String(localized: "Restore is ready. Restart Whimbrel to switch.")
    static let confirmGoBack = String(localized: "Restore this backup? Whimbrel saves what you have now, builds the restored library beside it, and switches after a restart. Syncing stays paused until you keep it.")
    static let restartFailed = String(localized: "Whimbrel couldn't switch to the restored library. Your library is unchanged. Restart to try again.")
    static let recordingBlocksRestart = String(localized: "Finish the recording to restart.")
    static let snapshotFailed = String(localized: "Couldn't back up this library first. Restore stopped. Your library is unchanged.")
    static let goBackReady = String(localized: "Your earlier library is ready. Restart Whimbrel to switch back.")
    static let swapFailed = String(localized: "Whimbrel could not switch to the restored library. Your library is unchanged.")
    static let restartNow = String(localized: "Restart now")
    static let later = String(localized: "Later")
    static let restore = String(localized: "Restore")
    static let working = String(localized: "Working...")
    static let unknownComputer = String(localized: "Unknown computer")
    static let serverUnreachable = String(localized: "Could not reach the server.")
    static func downloading(done: Int64, total: Int64) -> String {
        String(localized: "Restoring: \(gigabytes(done)) of \(gigabytes(total)) GB.")
    }
    static func lowDisk(needed: Int64) -> String { String(localized: "Not enough space to restore: needs \(gigabytes(needed)) GB.") }
    static func pickerRow(date: String, computer: String, size: Int64) -> String {
        String(localized: "\(date). \(computer). \(gigabytes(size)) GB.")
    }
    static func indexing(percent: Int) -> String {
        String(localized: "Keyword search works now. Search by meaning is still being built: \(percent) percent.")
    }

    // Approved by Mike, 2026-12-04 (#1214).
    static let wrongFilePassphrase = String(localized: "This file won't open. Check the passphrase and try again.")
    static let deviceUnavailable = String(localized: "This computer can't be added right now. Try again in a few minutes.")
    static let enrolledKeyDidNotOpen = String(localized: "The key was accepted, but your backups won't open with it. Contact support.")
    static let genericFailure = String(localized: "Something went wrong before the restore started. Nothing was changed. Try again.")

    /// One decimal, no unit: the unit is fixed in the sentence, as in the contract's "1.2 of 2.1 GB".
    static func gigabytes(_ bytes: Int64) -> String { String(format: "%.1f", Double(max(0, bytes)) / 1_000_000_000) }
}

/// The restore flow for a computer that has no library (spec section 9.2, task c3): the key, the sign-out notice,
/// the enrolment, the picker, the dry run and the download into a staged library. At "Restore is ready" the staged
/// library is marked for the switch (core's swap marker); the next launch moves it into place before it opens anything
/// (task c4, `RestoreSwapLaunch`), so "Later" switches at whatever launch comes next.
///
/// The words, the key and the tokens live only in this model's memory while the screen is open (`clearSecrets()`
/// drops them). Nothing here logs them or writes them to defaults. The sync state is held from the enrolment until
/// the person has chosen, so sync never starts on the placeholder library (see `SyncState.recoveryRestoreHold`).
@MainActor
final class LibraryRestoreModel: ObservableObject {
    enum Step: Equatable {
        case choose, words, filePassphrase, signOutNotice, working
        case noKey, confirmNewLibrary
        case locked(until: Date)
        case noBackups, picker, checking
        case downloading(done: Int64, total: Int64)
        /// A computer that has a library (spec 9.3): the person confirms before anything is saved or built.
        case confirmGoBack
        case ready
        case failed(Failure)
    }

    enum Failure: Equatable {
        case interrupted
        case lowDisk(needed: Int64)
        case newer
        case server
        /// The staged library did not pass its check, or could not be marked. The library in use is unchanged.
        case swapFailed
        /// The switch was tried at the last launch and everything was put back.
        case restartFailed
        /// The before-restore backup did not finish: nothing was built.
        case snapshotFailed
        case other(String)
    }

    /// A computer with no library (9.2: key, enrolment, picker) or one that has a library and goes back to an earlier
    /// backup (9.3: the picker, a confirm, a before-restore snapshot).
    enum Mode: Equatable { case newComputer, existingLibrary }

    struct Actions {
        var engine: RestoreEngine
        var credentials: () async -> BackupCredentials?
        var beginEnrol: () -> Void
        var endEnrolWithoutKey: (_ mayHaveEnrolled: Bool) -> Void
        var saveKey: (RecoveredEnrollment) throws -> Void
        /// The person has chosen: sync may start (no backups, Cancel at the picker).
        var release: (RecoveredEnrollment) async -> Void
        /// The existing account reset ("Start with a new library").
        var startNewLibrary: () async -> Void
        var otherComputersSignedIn: () async -> Bool
        /// Shows the file picker; the file's text, or nil when cancelled.
        var pickFile: @MainActor () -> String?
        /// A key for the new library, stored where the swap will find it. Nil makes a plain library.
        var newLibraryKey: () throws -> Data?
        var job: (_ snapshotId: String) -> RestoreJob?
        var freeDiskBytes: () -> Int64
        var appVersion: String
        var now: () -> Date
        /// Marks the finished staged library for the switch at the next launch (runs its integrity check, which can take
        /// minutes). False when it did not pass or could not be marked.
        var stageSwap: () async -> Bool
        /// A staged library is already marked for the switch (the person chose "Later" earlier).
        var swapIsReady: () -> Bool
        /// A switch failed and everything was put back; the record is cleared once it is read.
        var takeSwapFailure: () -> Bool
        var restart: () -> Void
        /// False while a meeting records: Restart stays off and says why.
        var canRestart: () -> Bool = { true }
        /// Existing library only: backs up what the person has now before anything is built. False stops the restore.
        var snapshotCurrent: () async -> Bool = { true }
    }

    @Published private(set) var step: Step = .choose
    @Published var wordsText = "" { didSet { if wordsText != oldValue { problem = nil } } }
    @Published var passphrase = "" { didSet { if passphrase != oldValue { problem = nil } } }
    /// The red line under the key fields.
    @Published private(set) var problem: String?
    @Published private(set) var otherComputers = false
    @Published private(set) var rows: [RestorePickerRow] = []
    @Published var selected: String?
    /// The red line on the picker.
    @Published private(set) var pickerNotice: String?
    /// Whether the entry (the button on the waiting screen) may be offered: the account has a recovery key, or is locked.
    @Published private(set) var canOffer = false

    let actions: Actions
    let mode: Mode
    let onClose: () -> Void
    private var key: RecoveryKeyInput?
    private var enrollment: RecoveredEnrollment?
    /// The sync key the picker and the restore read with: from the enrolment, or this computer's own.
    private var groupKey: Data?
    private var goBackConfirmed = false
    private var cancelFlag: BackupCancel?
    private var fileText: String?
    /// The confirmation sent after an enrolment, so a test can wait for it.
    private(set) var confirmation: Task<Void, Never>?

    init(actions: Actions, mode: Mode = .newComputer, onClose: @escaping () -> Void = {}) {
        self.actions = actions
        self.mode = mode
        self.onClose = onClose
    }

    // MARK: Entry

    /// Asks the server whether this account has a recovery key (the one question it answers for a computer it has not
    /// approved). A locked account still offers the entry, so the person sees why.
    func probe() async {
        guard let c = await actions.credentials() else { return }
        let engine = actions.engine
        let result = await Task.detached { engine.probe(c) }.value
        switch result {
        case .success: canOffer = true
        case let .failure(f) where f.code == "recovery_paused": canOffer = true
        case .failure: canOffer = false
        }
    }

    func open() async {
        reset()
        // A switch that failed at the last launch put everything back: say so once. A staged library that is
        // waiting for the next launch ("Later") opens straight at "Restore is ready".
        if actions.takeSwapFailure() { step = .failed(.restartFailed); return }
        if actions.swapIsReady() { step = .ready; return }
        otherComputers = await actions.otherComputersSignedIn()
        guard let c = await actions.credentials() else { return }
        let engine = actions.engine
        if case let .failure(f) = await Task.detached(operation: { engine.probe(c) }).value, f.code == "recovery_paused" {
            step = .locked(until: lockEnd(f))
        }
    }

    private func reset() {
        goBackConfirmed = false
        step = .choose
        wordsText = ""
        passphrase = ""
        problem = nil
        rows = []
        selected = nil
        pickerNotice = nil
        key = nil
        fileText = nil
    }

    // MARK: The key

    func approveOnAnotherComputer() { close() }
    func chooseWords() { step = .words }
    func chooseNoKey() { step = .noKey }

    func chooseFile() {
        guard let text = actions.pickFile() else { return }
        fileText = text
        passphrase = ""
        step = .filePassphrase
    }

    var typedWords: [String] {
        wordsText.split(whereSeparator: { $0.isWhitespace || $0 == "," }).map(String.init)
    }

    var canSubmitWords: Bool { typedWords.count == 24 }
    var canSubmitFile: Bool { !passphrase.isEmpty }

    /// The local check runs before the server hears anything, so a typo never spends one of the five tries.
    func submitWords() {
        switch actions.engine.diagnose(words: typedWords) {
        case .ok:
            key = .words(typedWords)
            problem = nil
            step = .signOutNotice
        case let .badWord(n): problem = LibraryRestoreCopy.badWord(n)
        case .badChecksum: problem = LibraryRestoreCopy.badChecksum
        }
    }

    func submitFile() {
        guard let fileText, canSubmitFile else { return }
        key = .file(text: fileText, passphrase: passphrase)
        step = .signOutNotice
    }

    func cancelNotice() {
        key = nil
        step = fileText != nil && wordsText.isEmpty ? .filePassphrase : .words
    }

    /// "Continue" on the sign-out notice: prove the key, enrol this computer, then look for backups.
    func continueAfterNotice() async {
        guard let key else {
            problem = LibraryRestoreCopy.genericFailure
            step = .words
            return
        }
        step = .working
        // The enrolment is sent under this computer's identity as it is when it starts: on a computer that has a library
        // that is a new one (`beginEnrol` makes it), so it is read after.
        actions.beginEnrol()
        guard let credentials = await actions.credentials() else {
            actions.endEnrolWithoutKey(false)
            problem = LibraryRestoreCopy.genericFailure
            step = .words
            return
        }
        let engine = actions.engine
        let result = await Task.detached { engine.enrol(credentials, key: key) }.value
        switch result {
        case let .success(got):
            do {
                try actions.saveKey(got)
            } catch {
                actions.endEnrolWithoutKey(true)
                fail(.other(LibraryRestoreCopy.genericFailure))
                return
            }
            enrollment = got
            groupKey = got.groupKey
            // Only after the sync key is safe, on the side, and never a reason for the restore to fail: the Backups
            // card asks instead.
            confirmation = Task.detached { _ = engine.confirmEnrolled(credentials, key: key, enrollment: got) }
            self.key = nil
            wordsText = ""
            passphrase = ""
            await listBackups(credentials)
        case let .failure(f):
            enrolFailed(f)
        }
    }

    private func enrolFailed(_ f: BackupFailure) {
        // Only an answer the server may not have given leaves the "key not saved" marker set.
        let unknown = ["offline", "server_error", "damaged"].contains(f.code)
        actions.endEnrolWithoutKey(unknown)
        let back: Step = fileText != nil && wordsText.isEmpty ? .filePassphrase : .words
        switch f.code {
        case "wrong_key":
            problem = LibraryRestoreCopy.wrongKey
            step = back
        case "recovery_paused":
            step = .locked(until: lockEnd(f))
        case "wrong_passphrase":
            problem = LibraryRestoreCopy.wrongFilePassphrase
            step = .filePassphrase
        case "offline":
            problem = LibraryRestoreCopy.serverUnreachable
            step = back
        case "device_unavailable":
            problem = LibraryRestoreCopy.deviceUnavailable
            step = back
        case "damaged":
            fail(.other(LibraryRestoreCopy.enrolledKeyDidNotOpen))
        default:
            problem = LibraryRestoreCopy.genericFailure
            step = back
        }
    }

    /// The server sends no wait time with its 429, so unless it did, the lock is taken as the full ten minutes: the
    /// real end can only be earlier.
    private func lockEnd(_ f: BackupFailure) -> Date {
        actions.now().addingTimeInterval(TimeInterval(f.retryAfterSeconds ?? 600))
    }

    // MARK: The picker

    private func listBackups(_ credentials: BackupCredentials) async {
        guard let groupKey else { return }
        step = .working
        let engine = actions.engine
        let version = actions.appVersion
        let result = await Task.detached { engine.list(credentials, groupKey: groupKey, appVersion: version) }.value
        switch result {
        case let .success(list) where list.isEmpty:
            step = .noBackups
        case let .success(list):
            rows = list
            selected = list.first(where: { $0.state == .openable })?.id
            pickerNotice = nil
            step = .picker
        case let .failure(f) where f.code == "not_available" || f.code == "not_rolled_out":
            // The server says this account has none; the app never compares plans.
            step = .noBackups
        case let .failure(f):
            fail(f.code == "offline" ? .server : .other(LibraryRestoreCopy.genericFailure))
        }
    }

    /// No backups, or the person left the picker: sync starts as for any signed-in computer.
    func continueWithoutRestore() async {
        if let enrollment { await actions.release(enrollment) }
        close()
    }

    // MARK: The restore

    func restoreSelected() async {
        guard let id = selected, let row = rows.first(where: { $0.id == id }), let groupKey else { return }
        switch row.state {
        case .newer: pickerNotice = LibraryRestoreCopy.newer; return
        case .unreadable: pickerNotice = LibraryRestoreCopy.cannotOpen; return
        case .openable: break
        }
        // A restore writes the library and keeps the sealed pieces beside it: about three times the backup's size.
        let needed = row.bytes * 3
        if actions.freeDiskBytes() < needed {
            fail(.lowDisk(needed: needed))
            return
        }
        // The library in use is replaced: say what happens and ask first.
        if mode == .existingLibrary, !goBackConfirmed {
            step = .confirmGoBack
            return
        }
        guard let job = actions.job(id), let credentials = await actions.credentials() else {
            fail(.other(LibraryRestoreCopy.genericFailure))
            return
        }
        pickerNotice = nil
        let cancel = BackupCancel()
        cancelFlag = cancel
        defer { cancelFlag = nil }
        let engine = actions.engine
        step = .checking
        let checked = await Task.detached { engine.check(credentials, groupKey: groupKey, job: job, cancel: cancel, progress: { _ in }) }.value
        if case let .failure(f) = checked {
            restoreFailed(f, drop: f.code == "damaged" ? job : nil)
            return
        }
        // What the person has now is saved before anything is built beside it.
        if mode == .existingLibrary {
            step = .working
            guard await actions.snapshotCurrent() else {
                goBackConfirmed = false
                fail(.snapshotFailed)
                return
            }
        }
        let newKey: Data?
        do { newKey = try actions.newLibraryKey() } catch {
            fail(.other(LibraryRestoreCopy.genericFailure))
            return
        }
        step = .downloading(done: 0, total: row.bytes)
        let total = row.bytes
        let model = self
        let ran = await Task.detached {
            engine.run(credentials, groupKey: groupKey, newLibraryKey: newKey, job: job, cancel: cancel, progress: { done in
                Task { @MainActor in model.progressed(done: done, total: total) }
            })
        }.value
        switch ran {
        case .success: await readyToSwitch()
        case let .failure(f): restoreFailed(f, drop: f.code == "damaged" ? job : nil)
        }
    }

    /// The library is built: check it once more and mark it for the switch. Until the next launch nothing is replaced.
    private func readyToSwitch() async {
        step = .working
        step = await actions.stageSwap() ? .ready : .failed(.swapFailed)
    }

    fileprivate func progressed(done: Int64, total: Int64) {
        if case .downloading = step { step = .downloading(done: min(done, max(total, done)), total: total) }
    }

    private func restoreFailed(_ f: BackupFailure, drop job: RestoreJob?) {
        // A piece that fails its checks may be a bad copy in the cache: the next try fetches it again.
        if let job { actions.engine.clearCache(job.cacheDir) }
        switch f.code {
        case "cancelled": step = .picker
        case "incomplete", "damaged": pickerNotice = LibraryRestoreCopy.cannotOpen; step = .picker
        case "newer_than_this_app": pickerNotice = LibraryRestoreCopy.newer; step = .picker
        default: fail(.interrupted)
        }
    }

    var canRestart: Bool { actions.canRestart() }

    func stopRestore() { cancelFlag?.cancel() }

    /// "Restore" on the go-back confirm.
    func confirmGoBack() async {
        goBackConfirmed = true
        await restoreSelected()
    }

    /// "Cancel" on the go-back confirm: back to the picker, nothing saved or built.
    func cancelGoBack() { step = .picker }

    private func fail(_ failure: Failure) { step = .failed(failure) }

    /// "Try again" after a stop: back to the picker, where the same row is still chosen.
    func tryAgain() async {
        if case .failed(.swapFailed) = step, !rows.isEmpty { await readyToSwitch(); return }
        if rows.isEmpty { close(); return }
        step = .picker
        await restoreSelected()
    }

    // MARK: The way out for a lost key

    func confirmStartNewLibrary() { step = .confirmNewLibrary }

    func startNewLibrary() async {
        step = .working
        await actions.startNewLibrary()
        close()
    }

    // MARK: Ending

    func restartNow() {
        actions.restart()
        close()
    }

    func close() {
        clearSecrets()
        onClose()
    }

    /// Drops the words, the passphrase and the keys from memory.
    func clearSecrets() {
        wordsText = ""
        passphrase = ""
        key = nil
        fileText = nil
    }

    var lockedLine: String? {
        guard case let .locked(until) = step else { return nil }
        return LibraryRestoreCopy.locked(until: until.formatted(date: .omitted, time: .shortened))
    }

    func rowText(_ r: RestorePickerRow) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(r.createdAtMs) / 1000)
            .formatted(.dateTime.day().month(.abbreviated).hour().minute())
        return LibraryRestoreCopy.pickerRow(date: date, computer: r.deviceName ?? LibraryRestoreCopy.unknownComputer, size: r.bytes)
    }
}
