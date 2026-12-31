import Foundation

/// What each button of the Backups card does. The card itself is drawn by `WBackupsCard` inside Sync & Devices
/// (`SyncDevicesSettingsRedesign`); this is the part that is not drawing, so a test can press every button.
@MainActor
struct BackupsCardActions {
    var scheduler: BackupScheduler
    var signIn: () -> Void
    var freeUpSpace: () -> Void
    var checkForUpdates: () -> Void
    var openURL: (URL) -> Void
    var copy: (String) -> Void
    var appVersion: String
    /// Opens the Recovery screen (task c2).
    var saveRecoveryKey: () -> Void = {}
    /// Opens "Restore from a backup" on a computer that has a library (task c4). The card does not offer the button yet.
    var restore: () -> Void = {}
    /// "Confirm key" (false) and "Replace key" (true), issue 1383.
    var proveRecoveryKey: (_ replace: Bool) -> Void = { _ in }

    static let plusURL = URL(string: "https://whimbrelapp.com/pricing")!

    func handle(_ id: String) {
        guard let button = BackupCardButton(rawValue: id) else { return }
        switch button {
        case .backUpNow:
            Task { await scheduler.backUpNow() }
        case .pause:
            scheduler.pause()
        case .resume:
            Task { await scheduler.resume() }
        case .tryAgain:
            Task {
                await scheduler.refreshStatus()
                // A failed run is tried again now; a server that was out of reach just gets another look.
                if scheduler.lastFailure != nil { await scheduler.backUpNow() } else { await scheduler.tick() }
            }
        case .copyDetails:
            copy(Self.details(failure: scheduler.lastFailure, appVersion: appVersion))
        case .signIn:
            signIn()
        case .freeUpSpace:
            freeUpSpace()
        case .updateWhimbrel:
            checkForUpdates()
        case .seePlus:
            openURL(Self.plusURL)
        case .saveRecoveryKey:
            saveRecoveryKey()
        case .restore:
            restore()
        case .confirmKey:
            proveRecoveryKey(false)
        case .replaceKey:
            proveRecoveryKey(true)
        // The screens behind these arrive in later pull requests; the card does not offer them yet.
        case .backUpToFile, .testRestore, .download:
            break
        }
    }

    /// What "Copy details" puts on the pasteboard: the code and the library's own words, and the version. Never a token
    /// or a key (the library never puts one in a message).
    static func details(failure: BackupFailure?, appVersion: String) -> String {
        var lines = ["Whimbrel \(appVersion)"]
        if let failure {
            lines.append("Backup problem: \(failure.code)")
            if !failure.message.isEmpty { lines.append(failure.message) }
        } else {
            lines.append("No backup problem is on record.")
        }
        return lines.joined(separator: "\n")
    }
}
