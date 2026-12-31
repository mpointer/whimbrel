import Foundation
import WhimbrelUI

/// Every fact the Backups card turns into words: the server's status, what the scheduler remembers, and what is
/// running now. Pure, so a test can set up each state of the approved contract (section 2 of
/// docs/superpowers/plans/2026-12-01-backups-phase3-apps.md) and read the exact words.
struct BackupCardInputs {
    enum Run: Equatable {
        case idle
        case running(manual: Bool, doneBytes: Int64, totalBytes: Int64, fraction: Double, elapsedSeconds: TimeInterval)
        case paused(doneBytes: Int64, totalBytes: Int64)
    }

    var now: Date
    var status: BackupServerStatus?
    /// The last status call failed. With a `status` it is a stale answer: the card then says it could not reach the server.
    var statusFailure: BackupFailure?
    var enabled: Bool
    var keyConfirmed: Bool
    var groupKeyPresent: Bool
    var lastVerifiedMs: Int64?
    var failuresInRow: Int
    var lastFailureCode: String?
    var health: BackupHealth
    var run: Run
    var wait: BackupWait?
    var busyElsewhere: Bool
}

/// The ids of the card's buttons, as `WBackupButton.id`.
enum BackupCardButton: String, CaseIterable {
    case backUpNow, pause, resume, tryAgain, copyDetails, signIn, freeUpSpace, updateWhimbrel, seePlus
    // Later pull requests: the recovery key flow, restore, test restore and the file backup.
    case saveRecoveryKey, backUpToFile, confirmKey, replaceKey, restore, testRestore, download

    /// What this build can do. A button outside this set is left off the card until the screen behind it exists.
    static let implemented: Set<BackupCardButton> = [
        .backUpNow, .pause, .resume, .tryAgain, .copyDetails, .signIn, .freeUpSpace, .updateWhimbrel, .seePlus, .restore,
        .saveRecoveryKey, .confirmKey, .replaceKey,
    ]
}

/// How dates and sizes read in the card: injected so tests do not depend on the machine's zone or language.
struct BackupCardFormat {
    var calendar = Calendar.current
    var locale = Locale.current

    func time(_ date: Date) -> String {
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.dateFormat = "HH:mm"
        return f.string(from: date)
    }

    /// "12 Nov": the day and the short month.
    func day(_ date: Date) -> String {
        let f = DateFormatter()
        f.locale = locale
        f.calendar = calendar
        f.timeZone = calendar.timeZone
        f.dateFormat = "d MMM"
        return f.string(from: date)
    }

    /// "0.4 GB", "10 GB", "400 MB". Gigabytes from 1 GB up; a tenth of a gigabyte when it is not whole.
    func bytes(_ n: Int64, unitOf reference: Int64? = nil) -> String {
        let gb = Double(1 << 30)
        let useGB = Double(reference ?? n) >= gb
        if useGB || n >= Int64(0.1 * gb) {
            let v = (Double(n) / gb * 10).rounded() / 10
            return v == v.rounded() ? "\(Int(v)) GB" : String(format: "%.1f GB", v)
        }
        return "\(Int((Double(n) / Double(1 << 20)).rounded())) MB"
    }

    /// "120 of 400 MB" or "1.2 of 2.1 GB": one unit for both numbers, the unit of the total.
    func ofTotal(_ done: Int64, _ total: Int64) -> String {
        let gb = Double(1 << 30)
        if Double(total) >= gb {
            func g(_ n: Int64) -> String { String(format: "%.1f", Double(n) / gb) }
            return "\(g(done)) of \(g(total)) GB"
        }
        func m(_ n: Int64) -> Int { Int((Double(n) / Double(1 << 20)).rounded()) }
        return "\(m(done)) of \(m(total)) MB"
    }
}

enum BackupCardModel {
    static let heading = String(localized: "Backups")

    private static func button(_ id: BackupCardButton, _ label: String, primary: Bool = false, enabled: Bool = true, reason: String? = nil) -> WBackupButton {
        WBackupButton(id: id.rawValue, label: label, isPrimary: primary, isEnabled: enabled, reason: reason)
    }

    private static func backUpNow(primary: Bool = false) -> WBackupButton { button(.backUpNow, String(localized: "Back up now"), primary: primary) }
    private static var seePlus: WBackupButton { button(.seePlus, String(localized: "See Plus")) }
    private static var tryAgain: WBackupButton { button(.tryAgain, String(localized: "Try again")) }

    private static func card(
        _ statusText: String?, _ tone: WStatusTone, _ line: String, error: Bool = false, progress: Double? = nil, _ buttons: [WBackupButton] = []
    ) -> WBackupsCardModel {
        WBackupsCardModel(
            heading: heading, statusText: statusText, tone: tone, line: line, lineIsError: error, progress: progress,
            buttons: buttons.filter { b in BackupCardButton(rawValue: b.id).map(BackupCardButton.implemented.contains) ?? false })
    }

    // MARK: Words for a failure

    /// The reason after "Backups are failing:" for a code, and the one fix button that goes with it.
    static func failureReason(code: String) -> (reason: String, fix: BackupCardButton) {
        switch code {
        case "offline": return (String(localized: "no internet"), .tryAgain)
        case "storage_full": return (String(localized: "backup storage is full"), .tryAgain)
        case "signed_out", "session_expired", "device_unavailable": return (String(localized: "you are signed out of Google"), .signIn)
        case "incompatible": return (String(localized: "this version is too old, update Whimbrel"), .updateWhimbrel)
        case "server_error", "not_set_up", "incomplete_upload", "too_large": return (String(localized: "the server had a problem"), .tryAgain)
        default: return (String(localized: "something went wrong"), .tryAgain)
        }
    }

    private static func fixButton(_ id: BackupCardButton) -> WBackupButton {
        switch id {
        case .signIn: return button(.signIn, String(localized: "Sign in"))
        case .freeUpSpace: return button(.freeUpSpace, String(localized: "Free up space"))
        case .updateWhimbrel: return button(.updateWhimbrel, String(localized: "Update Whimbrel"))
        default: return tryAgain
        }
    }

    private static func failing(_ reason: String, fix: BackupCardButton) -> WBackupsCardModel {
        card(
            String(localized: "Needs attention"), .problem, String(localized: "Backups are failing: \(reason)."), error: true,
            [button(.copyDetails, String(localized: "Copy details")), fixButton(fix)])
    }

    // MARK: When

    /// "today at 03:12", "yesterday at 03:12", "3 days ago", or the day ("12 Nov") past a week.
    static func when(_ date: Date, now: Date, format f: BackupCardFormat) -> String {
        let cal = f.calendar
        let days = cal.dateComponents([.day], from: cal.startOfDay(for: date), to: cal.startOfDay(for: now)).day ?? 0
        switch days {
        case ..<1: return String(localized: "today at \(f.time(date))")
        case 1: return String(localized: "yesterday at \(f.time(date))")
        case 2...6: return String(localized: "\(days) days ago")
        default: return f.day(date)
        }
    }

    private static func date(_ ms: Int64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    /// "About 4 minutes left." or nil when the pace is not known yet (a negative or missing estimate never shows).
    static func timeLeft(fraction: Double, elapsed: TimeInterval) -> String? {
        guard fraction >= 0.02, fraction < 1, elapsed > 0 else { return nil }
        let remaining = elapsed * (1 - fraction) / fraction
        guard remaining.isFinite, remaining >= 0 else { return nil }
        let minutes = max(1, Int((remaining / 60).rounded()))
        if minutes == 1 { return String(localized: "About 1 minute left.") }
        if minutes < 60 { return String(localized: "About \(minutes) minutes left.") }
        let hours = Int((Double(minutes) / 60).rounded())
        return hours == 1 ? String(localized: "About 1 hour left.") : String(localized: "About \(hours) hours left.")
    }

    // MARK: The card

    /// The card for these facts, or nil while there is nothing to say yet (the status has not come back) or the person is
    /// not signed in (the Devices card above already says so).
    static func make(_ i: BackupCardInputs, format f: BackupCardFormat = BackupCardFormat()) -> WBackupsCardModel? {
        let lastVerified = i.lastVerifiedMs.map(date)

        // The server could not be asked. Never a green state: the last known line, then "Try again".
        if let failure = i.statusFailure {
            if failure.code == "signed_out" || failure.code == "session_expired" { return nil }
            if failure.code == "not_set_up" {
                return card(String(localized: "Not available"), .neutral, String(localized: "Backups are not set up on this server."))
            }
            var line = String(localized: "Could not reach the server.")
            if let last = lastVerified { line += " " + String(localized: "Last backup \(when(last, now: i.now, format: f)).") }
            return card(String(localized: "Offline"), .neutral, line, [tryAgain])
        }
        guard let s = i.status else { return nil }

        if !s.available {
            return card(String(localized: "Not available"), .neutral, String(localized: "Backups are not set up on this server."))
        }
        if s.reason == "not_rolled_out" {
            return card(String(localized: "Not available"), .neutral, String(localized: "Backups are not open to your account yet."))
        }
        if s.access == "restore_only" {
            let until = s.restorableUntil.map { f.day(date($0)) } ?? ""
            return card(
                String(localized: "Plan ended"), .warning,
                String(localized: "Your backups are kept until \(until). You can restore or download them."),
                [seePlus, button(.restore, String(localized: "Restore")), button(.download, String(localized: "Download"))])
        }
        if s.access != "full" || !s.eligible {
            // The server's words, then the plain pointer to Plus (the server's own free-plan message already says it).
            let said = s.message ?? ""
            let line = said.lowercased().contains("included in plus") ? said : [said, String(localized: "Included in Plus.")].filter { !$0.isEmpty }.joined(separator: " ")
            return card(
                String(localized: "Not included"), .neutral, line,
                [button(.saveRecoveryKey, String(localized: "Save recovery key")), button(.backUpToFile, String(localized: "Back up to a file")), seePlus])
        }

        // An account that can back up.
        if !i.groupKeyPresent {
            return card(
                String(localized: "Needs attention"), .problem, String(localized: "Can't encrypt backups on this computer. Sign in to sync again."), error: true)
        }
        let keyButtons = [
            button(.confirmKey, String(localized: "Confirm key"), primary: true), button(.replaceKey, String(localized: "Replace key")),
        ]
        // Another computer saved the key: this one shows it holds it too before its backups start.
        if s.recoveryKey.exists && !i.keyConfirmed {
            return card(
                String(localized: "Setup needed"), .neutral, String(localized: "Confirm your recovery key to turn on backups."), keyButtons)
        }
        if !s.recoveryKey.exists {
            return card(
                String(localized: "Setup needed"), .neutral, String(localized: "Save your recovery key to turn on backups."),
                [button(.saveRecoveryKey, String(localized: "Save recovery key"))])
        }

        switch i.run {
        case .running(_, let done, let total, let fraction, let elapsed):
            let first = i.lastVerifiedMs == nil
            let line: String
            if let left = timeLeft(fraction: fraction, elapsed: elapsed), total > 0 {
                line = String(localized: "Backing up: \(f.ofTotal(done, total)). \(left)")
            } else {
                line = String(localized: "Working...")
            }
            if first {
                return card(nil, .neutral, line, progress: fraction, [button(.pause, String(localized: "Pause"))])
            }
            return card(
                nil, .neutral, line, progress: fraction,
                [button(.backUpNow, String(localized: "Backing up..."), enabled: false, reason: String(localized: "A backup is already running."))])
        case .paused(let done, let total):
            return card(
                String(localized: "Paused"), .neutral, String(localized: "Paused at \(f.ofTotal(done, total))."),
                [button(.resume, String(localized: "Resume"))])
        case .idle:
            break
        }

        let code = i.lastFailureCode
        if code == "source_corrupt" {
            let good = lastVerified.map { f.day($0) }
            let line = good.map { String(localized: "Your library has an error. Your last good backup is from \($0).") }
                ?? String(localized: "Your library has an error.")
            return card(String(localized: "Needs attention"), .problem, line, error: true)
        }
        if s.hardCapReached || code == "storage_full" {
            return card(
                String(localized: "Needs attention"), .problem,
                String(localized: "Backups are full (\(f.bytes(s.hardCapBytes))). Nothing was deleted."), error: true)
        }
        if code == "retired_bytes" {
            return card(
                String(localized: "Waiting"), .warning,
                String(localized: "Your old backups from before the fresh start are over the storage limit, so new backups wait while they clear. They clear after 30 days at the latest."))
        }
        if case .disk(let needed)? = i.wait {
            return failing(String(localized: "the disk is full (needs \(f.bytes(needed)))"), fix: .freeUpSpace)
        }
        if i.health == .failing || i.health == .overdue {
            if let code, i.failuresInRow > 0 {
                let r = failureReason(code: code)
                return failing(r.reason, fix: r.fix)
            }
            // Seven days without a backup and no failure on record: the computer was not able to try.
            let ago = lastVerified.map { when($0, now: i.now, format: f) } ?? ""
            return card(
                String(localized: "Needs attention"), .problem,
                String(localized: "Last backup \(ago). This computer was asleep or offline."), error: true, [backUpNow()])
        }
        // Backups work, but the computer that saved the key was signed out and may have saved one of its own. After every
        // state where a backup is running or failing: this must not hide those.
        if s.recoveryKey.reconfirmNeeded {
            return card(
                String(localized: "Confirm key"), .warning,
                String(localized: "The computer that saved your recovery key was signed out. Confirm or replace your key."),
                keyButtons + [backUpNow()])
        }
        if i.busyElsewhere {
            return card(
                String(localized: "Waiting"), .neutral, String(localized: "Another computer is backing up. This one will try again soon."), [backUpNow()])
        }
        if case .power? = i.wait { return card(String(localized: "Waiting"), .neutral, String(localized: "Waiting for power."), [backUpNow()]) }
        if case .wifi? = i.wait { return card(String(localized: "Waiting"), .neutral, String(localized: "Waiting for Wi-Fi."), [backUpNow()]) }

        guard let last = lastVerified else {
            return card(String(localized: "Waiting"), .neutral, String(localized: "No backups yet."), [backUpNow()])
        }
        let whenText = when(last, now: i.now, format: f)
        if s.softCapReached {
            return card(
                String(localized: "Getting full"), .warning,
                String(localized: "Getting full: backups use \(f.bytes(s.bytesStored)) of \(f.bytes(s.hardCapBytes))."), [backUpNow()])
        }
        if i.health == .behind {
            return card(
                String(localized: "Behind"), .warning, String(localized: "Last backup \(whenText). This computer was asleep or offline."), [backUpNow()])
        }
        return card(
            String(localized: "Up to date"), .good, String(localized: "Last backup \(whenText). \(f.bytes(s.bytesStored)) stored."),
            [
                backUpNow(), button(.restore, String(localized: "Restore")), button(.testRestore, String(localized: "Test restore now")),
                // For someone whose words another person has seen.
                button(.replaceKey, String(localized: "Replace key")),
            ])
    }
}
