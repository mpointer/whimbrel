import AppKit
import Foundation

/// The words on the Recovery screen and the three-word check. Rows marked "contract" are the approved
/// Communication Contract (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md); the rest await Mike.
enum RecoveryKeyCopy {
    // Contract.
    static let libraryKeyTitle = String(localized: "This computer's library key")
    static let libraryKeyHelp = String(localized: "Opens this computer's library file.")
    static let accountKeyTitle = String(localized: "Your account recovery key")
    static let accountKeyHelp = String(localized: "Opens your backups on a new computer.")
    static let copyWords = String(localized: "Copy words")
    static let copied = String(localized: "Copied")
    static let saveAsFile = String(localized: "Save as file")
    static let printQR = String(localized: "Print QR code")
    static let fileNote = String(localized: "The passphrase protects the file only, not the words or the QR code.")
    static let warning = String(localized: "If you lose your recovery key and every computer that was signed in, your Whimbrel data cannot be opened by anyone, including us. We cannot reset it. You can start with a new library.")
    static func checkPrompt(_ p: [Int]) -> String {
        String(localized: "To make sure you saved it, type words \(p[0]), \(p[1]) and \(p[2]).")
    }
    static func wordField(_ n: Int) -> String { String(localized: "Word \(n)") }
    static let check = String(localized: "Check")
    static let showWordsAgain = String(localized: "Show my words again")
    static let cancel = String(localized: "Cancel")
    static let wrongWords = String(localized: "Those words do not match. Check your copy and try again.")
    static let qrLabel = String(localized: "Recovery key QR code")
    static let filePassphrase = String(localized: "Passphrase for this file")
    static let serverUnreachable = String(localized: "Could not reach the server.")

    // Not in the contract; approved by Mike 2026-12-03 except `openLibraryKey`.
    static let title = String(localized: "Save your recovery key")
    static let next = String(localized: "I saved it")
    static let saveFileButton = String(localized: "Save file")
    static let notSaved = String(localized: "Your recovery key was not saved. Try again.")
    static let alreadySaved = String(localized: "This account already has a recovery key.")
    // Confirm key and Replace key (issue 1383): the English Mike approved for Windows.
    static let confirmKey = String(localized: "Confirm key")
    static let replaceKey = String(localized: "Replace key")
    static let confirmIntro = String(localized: "Type the recovery words you saved, or open your recovery file.")
    static let replaceIntro = String(localized: "First, enter the recovery key you have now.")
    static let replaceWarning = String(localized: "Your old words and recovery file stop working once the new key is saved.")
    static let replaceUnreachable = String(localized: "Could not reach the server. Keep your old words and these new ones until this finishes.")
    static let notConfirmed = String(localized: "Your recovery key was not confirmed. Try again.")
    static let fileUnreadable = String(localized: "This file could not be read.")
    static let currentWords = String(localized: "Recovery words")
    /// Mike, 2026-12-03: the library-key section is one line and a way to the existing screen, no key controls.
    static let openLibraryKey = String(localized: "Open Memory & Privacy")
    static let noSyncKey = String(localized: "Can't encrypt backups on this computer. Sign in to sync again.")
    static let fileName = "Whimbrel account recovery key.txt"
}

/// The Recovery screen (task c2): make the account recovery key, show its 24 words, offer copy, file and print, ask
/// for three of the words back, then store the key on the server. Only after the server has it does the scheduler
/// learn the key is confirmed, so no backup can start before that. Cancel at any step writes nothing.
///
/// The words live in this model only while the screen is open; `clearSecrets()` drops them. Nothing here logs them
/// or writes them to defaults. They reach the pasteboard only when the person presses "Copy words".
@MainActor
final class RecoveryKeyModel: ObservableObject {
    /// What the screen was opened to do: save the first key, or show it holds the one on file and keep or replace it.
    enum Purpose: Equatable { case save, confirm, replace }

    /// The recovery file chosen for the key the person has now.
    enum PickedFile: Equatable { case chosen(name: String, text: String), cancelled, unreadable }

    enum Step: Equatable {
        /// Confirm and Replace: the key the person has now, typed or from its file.
        case enterKey
        /// The account already has a key: the card offers to confirm or replace it.
        case alreadySaved
        case words
        case check
        case saving
        case done
    }

    struct Actions {
        var engine: RecoveryKeyEngine
        var credentials: () async -> BackupCredentials?
        var groupKey: () -> Data?
        /// What the server last said: the account id and whether a key exists.
        var status: () -> BackupServerStatus?
        var copy: @MainActor (String) -> Void
        /// Shows this computer's library key screen (Memory & Privacy, Database encryption).
        var openLibraryKey: @MainActor () -> Void = {}
        var saveFile: @MainActor (String) async -> EncryptionSetupModel.SaveResult
        var print: @MainActor ([String]) -> EncryptionSetupModel.PrintResult
        var minimumPassphrase: Int
        /// The server has the key and it was typed back: let backups start.
        var confirmed: () async -> Void
        var pickFile: @MainActor () -> PickedFile = { .cancelled }
        var now: () -> Date = { Date() }
    }

    @Published private(set) var step: Step = .words
    @Published private(set) var words: [String] = []
    @Published private(set) var positions: [Int] = []
    @Published var typed: [String] = ["", "", ""] { didSet { if typed != oldValue { wrong = false } } }
    @Published private(set) var wrong = false
    /// A line under the fields when storing the key failed (never the server's own words).
    @Published private(set) var failure: String?
    @Published private(set) var copiedAt: Date?
    @Published var filePassphrase = ""
    @Published var fileConfirmation = ""
    @Published private(set) var fileSaved = false
    @Published private(set) var fileFailed = false
    @Published private(set) var purpose: Purpose = .save
    @Published var currentWordsText = "" { didSet { if currentWordsText != oldValue { failure = nil } } }
    @Published var currentPassphrase = "" { didSet { if currentPassphrase != oldValue { failure = nil } } }
    @Published private(set) var currentFileName: String?
    /// The key on file is being proved to the server.
    @Published private(set) var proving = false
    private var currentFileText: String?
    /// Replacing: the key on file, already proved, that signs for the new one.
    private var current: RecoveryKeyInput?
    /// Goes up on every clear, so an answer that arrives after the screen closed is dropped.
    private var generation = 0

    let actions: Actions
    let onClose: () -> Void

    init(actions: Actions, onClose: @escaping () -> Void = {}) {
        self.actions = actions
        self.onClose = onClose
    }

    /// Opens the screen: new words, or the "already saved" line when the account has a key.
    func start() {
        clearSecrets()
        purpose = .save
        if actions.status()?.recoveryKey.exists == true {
            step = .alreadySaved
            return
        }
        guard let fresh = actions.engine.generateWords() else {
            failure = RecoveryKeyCopy.notSaved
            step = .words
            return
        }
        words = fresh
        step = .words
    }

    /// Opens "Confirm key" or "Replace key": both start with the key the person has now.
    func startProving(replace: Bool) {
        clearSecrets()
        purpose = replace ? .replace : .confirm
        step = .enterKey
    }

    private var currentWords: [String] {
        currentWordsText.split(whereSeparator: { $0.isWhitespace || $0 == "," }).map(String.init)
    }

    var canSubmitCurrent: Bool {
        guard step == .enterKey, !proving else { return false }
        return currentFileName != nil ? !currentPassphrase.isEmpty : currentWords.count == 24
    }

    func chooseCurrentFile() {
        switch actions.pickFile() {
        case let .chosen(name, text):
            currentWordsText = ""
            currentPassphrase = ""
            currentFileName = name
            currentFileText = text
            failure = nil
        case .unreadable:
            failure = RecoveryKeyCopy.fileUnreadable
        case .cancelled:
            break
        }
    }

    func typeCurrentWords() {
        currentPassphrase = ""
        currentFileName = nil
        currentFileText = nil
        failure = nil
    }

    /// Proves the key given is the one on file by saving it again. That is all "Confirm key" does; "Replace key" goes on
    /// to new words, so a wrong key is found before anything is written down.
    func submitCurrent() async {
        guard canSubmitCurrent else { return }
        let given: RecoveryKeyInput
        if let text = currentFileText {
            given = .file(text: text, passphrase: currentPassphrase)
        } else {
            switch actions.engine.diagnose(words: currentWords) {
            case .ok: given = .words(currentWords)
            case let .badWord(n): failure = LibraryRestoreCopy.badWord(n); return
            case .badChecksum: failure = LibraryRestoreCopy.badChecksum; return
            }
        }
        let opened = generation
        proving = true
        failure = nil
        let result = await prove(current: given, newWords: nil)
        guard opened == generation else { return }
        if case let .failure(f) = result {
            proving = false
            failure = provingProblem(f)
            return
        }
        // Still `proving` until the scheduler has taken it in (`clearSecrets` ends it), so the button stays off.
        await actions.confirmed()
        guard opened == generation else { return }
        let replacing = purpose == .replace
        clearSecrets()
        guard replacing else {
            step = .done
            onClose()
            return
        }
        guard let fresh = actions.engine.generateWords() else {
            failure = RecoveryKeyCopy.notSaved
            return
        }
        current = given
        words = fresh
        step = .words
    }

    private func prove(current: RecoveryKeyInput, newWords: [String]?) async -> Result<Void, BackupFailure> {
        guard let groupKey = actions.groupKey() else { return .failure(BackupFailure(code: "no_group_key", message: "")) }
        guard let accountId = actions.status()?.accountId, !accountId.isEmpty,
              let credentials = await actions.credentials() else { return .failure(BackupFailure(code: "offline", message: "")) }
        let engine = actions.engine
        return await Task.detached(priority: .userInitiated) {
            engine.replace(credentials, accountId: accountId, current: current, newWords: newWords, groupKey: groupKey)
        }.value
    }

    private func provingProblem(_ f: BackupFailure) -> String {
        switch f.code {
        case "wrong_key": return LibraryRestoreCopy.wrongKey
        case "wrong_passphrase": return LibraryRestoreCopy.wrongFilePassphrase
        case "recovery_paused":
            let until = actions.now().addingTimeInterval(TimeInterval(f.retryAfterSeconds ?? 600))
            return LibraryRestoreCopy.locked(until: until.formatted(date: .omitted, time: .shortened))
        case "offline": return RecoveryKeyCopy.serverUnreachable
        case "no_group_key": return RecoveryKeyCopy.noSyncKey
        default: return RecoveryKeyCopy.notConfirmed
        }
    }

    /// The three words matched and a key is being replaced: store the new one, signed by the old.
    private func storeReplacement(of current: RecoveryKeyInput) async {
        step = .saving
        failure = nil
        let opened = generation
        let new = words
        var result = await prove(current: current, newWords: new)
        if case let .failure(f) = result, f.code == "wrong_key" {
            // The old key was proved a moment ago. If an earlier "Check" reached the server and its answer was lost, the
            // new key is already the one on file: ask with that one before saying it was not saved.
            result = await prove(current: .words(new), newWords: nil)
        }
        switch result {
        case .success:
            await actions.confirmed()
            guard opened == generation else { return }
            clearSecrets()
            step = .done
            onClose()
        case let .failure(f):
            guard opened == generation else { return }
            step = .check
            switch f.code {
            case "offline": failure = RecoveryKeyCopy.replaceUnreachable
            case "no_group_key": failure = RecoveryKeyCopy.noSyncKey
            default: failure = RecoveryKeyCopy.notSaved
            }
        }
    }

    var qrImage: NSImage? { words.isEmpty ? nil : EncryptionQR.image(for: words.joined(separator: " ")) }

    func copyWords() {
        guard !words.isEmpty else { return }
        actions.copy(words.joined(separator: " "))
        copiedAt = Date()
    }

    var canSaveFile: Bool {
        !words.isEmpty && filePassphrase.count >= actions.minimumPassphrase && filePassphrase == fileConfirmation
    }

    func saveFile() async {
        guard canSaveFile, let file = actions.engine.sealedFile(words: words, passphrase: filePassphrase) else {
            fileFailed = true
            return
        }
        switch await actions.saveFile(file) {
        case .saved: fileSaved = true; fileFailed = false
        case .cancelled: break
        case .failed: fileFailed = true
        }
    }

    func printWords() {
        guard !words.isEmpty else { return }
        _ = actions.print(words)
    }

    /// From the words to the check: three new positions, empty fields.
    func goToCheck() {
        guard !words.isEmpty else { return }
        positions = actions.engine.checkPositions()
        typed = ["", "", ""]
        wrong = false
        failure = nil
        step = .check
    }

    func showWordsAgain() {
        guard step == .check else { return }
        step = .words
    }

    /// "Check" is enabled once all three fields have text.
    var canCheck: Bool {
        step == .check && typed.allSatisfy { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
    }

    /// Checks the three words here first (no server call on a wrong word), then stores the key.
    func check() async {
        guard canCheck else { return }
        guard actions.engine.check(words: words, positions: positions, typed: typed) else {
            wrong = true
            return
        }
        if let current {
            await storeReplacement(of: current)
            return
        }
        guard let groupKey = actions.groupKey() else {
            failure = RecoveryKeyCopy.noSyncKey
            return
        }
        guard let accountId = actions.status()?.accountId, !accountId.isEmpty,
              let credentials = await actions.credentials() else {
            failure = RecoveryKeyCopy.serverUnreachable
            return
        }
        step = .saving
        failure = nil
        let engine = actions.engine
        let w = words
        let result = await Task.detached(priority: .userInitiated) {
            engine.putFirst(credentials, accountId: accountId, words: w, groupKey: groupKey)
        }.value
        switch result {
        case .success:
            await actions.confirmed()
            clearSecrets()
            step = .done
            onClose()
        case .failure(let f):
            step = .check
            if f.code == "proof_required" {
                clearSecrets()
                step = .alreadySaved
            } else {
                failure = f.code == "offline" ? RecoveryKeyCopy.serverUnreachable : RecoveryKeyCopy.notSaved
            }
        }
    }

    /// The library-key section's button: closes this screen (nothing stored) and opens the library key's own screen.
    func openLibraryKey() {
        clearSecrets()
        onClose()
        actions.openLibraryKey()
    }

    /// Cancel: nothing is stored, the card keeps "Save your recovery key to turn on backups."
    func cancel() {
        clearSecrets()
        onClose()
    }

    func clearSecrets() {
        words = []
        positions = []
        typed = ["", "", ""]
        wrong = false
        failure = nil
        copiedAt = nil
        filePassphrase = ""
        fileConfirmation = ""
        fileSaved = false
        fileFailed = false
        current = nil
        currentWordsText = ""
        currentPassphrase = ""
        currentFileName = nil
        currentFileText = nil
        proving = false
        generation += 1
    }
}

extension RecoveryKeyModel.Actions {
    @MainActor
    static func live(scheduler: BackupScheduler, openLibraryKey: @escaping @MainActor () -> Void = {}) -> Self {
        Self(
            engine: LiveRecoveryKeyEngine(),
            credentials: scheduler.recoveryCredentials,
            groupKey: scheduler.recoveryGroupKey,
            status: { [weak scheduler] in scheduler?.status },
            copy: { RecoveryPasteboard.copy($0) },
            openLibraryKey: openLibraryKey,
            saveFile: { contents in RecoveryKeyFilePanel.save(contents) },
            print: { words in EncryptionPrint.printWords(words, copy: RecoveryKeyCopy.printCopy) },
            minimumPassphrase: CoreEncryptionSetup.minimumPassphraseLength,
            confirmed: { [weak scheduler] in await scheduler?.recoveryKeySaved() },
            pickFile: { RecoveryKeyFilePanel.open() })
    }
}

extension RecoveryKeyCopy {
    /// The printed page in the account key's words, not the library key's.
    static var printCopy: EncryptionPrintCopy {
        EncryptionPrintCopy(title: accountKeyTitle, notice: accountKeyHelp, footer: warning, qrLabel: qrLabel)
    }
}

/// Saves the sealed account key file through an NSSavePanel.
enum RecoveryKeyFilePanel {
    @MainActor
    static func open() -> RecoveryKeyModel.PickedFile {
        let panel = NSOpenPanel()
        panel.canChooseDirectories = false
        panel.allowsMultipleSelection = false
        guard panel.runModal() == .OK, let url = panel.url else { return .cancelled }
        guard (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0 < 1_000_000,
              let text = try? String(contentsOf: url, encoding: .utf8) else { return .unreadable }
        return .chosen(name: url.lastPathComponent, text: text)
    }

    @MainActor
    static func save(_ contents: String) -> EncryptionSetupModel.SaveResult {
        let panel = NSSavePanel()
        panel.nameFieldStringValue = RecoveryKeyCopy.fileName
        panel.allowedContentTypes = [.plainText]
        panel.canCreateDirectories = true
        guard panel.runModal() == .OK, let url = panel.url else { return .cancelled }
        do {
            try Data(contents.utf8).write(to: url, options: .atomic)
            return .saved(path: url.path, sameDiskAsDatabase: false)
        } catch {
            return .failed
        }
    }
}
