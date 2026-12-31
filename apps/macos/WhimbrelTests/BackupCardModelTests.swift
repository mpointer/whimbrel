import WhimbrelUI
import XCTest
@testable import Whimbrel

/// One case per state of the approved contract (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, section 2): the exact
/// words, the word beside the colour, and the buttons. Times are fixed in UTC so the words do not depend on the machine.
final class BackupCardModelTests: XCTestCase {
    private static let utc: Calendar = {
        var c = Calendar(identifier: .gregorian)
        c.timeZone = TimeZone(identifier: "UTC")!
        return c
    }()
    private let format = BackupCardFormat(calendar: BackupCardModelTests.utc, locale: Locale(identifier: "en_US_POSIX"))

    /// 2 Dec 2026, 14:00 UTC.
    private let now = Date(timeIntervalSince1970: 1_796_220_000)
    private func ms(daysAgo: Double, atHour hour: Int? = nil, minute: Int = 0) -> Int64 {
        var date = now.addingTimeInterval(-daysAgo * 86_400)
        if let hour {
            var c = Self.utc.dateComponents([.year, .month, .day], from: date)
            (c.hour, c.minute) = (hour, minute)
            date = Self.utc.date(from: c)!
        }
        return Int64(date.timeIntervalSince1970 * 1000)
    }

    private func inputs(
        status: BackupServerStatus? = .fixture(), statusFailure: BackupFailure? = nil, keyConfirmed: Bool = true, groupKey: Bool = true,
        lastVerified: Int64? = nil, failures: Int = 0, code: String? = nil, health: BackupHealth? = nil, run: BackupCardInputs.Run = .idle,
        wait: BackupWait? = nil, busy: Bool = false
    ) -> BackupCardInputs {
        let derived: BackupHealth = health ?? {
            guard let v = lastVerified else { return .noBackupYet }
            let age = Double(Int64(now.timeIntervalSince1970 * 1000) - v) / 86_400_000
            return age >= 7 ? .overdue : age >= 2 ? .behind : .healthy
        }()
        return BackupCardInputs(
            now: now, status: status, statusFailure: statusFailure, enabled: true, keyConfirmed: keyConfirmed, groupKeyPresent: groupKey,
            lastVerifiedMs: lastVerified, failuresInRow: failures, lastFailureCode: code, health: derived, run: run, wait: wait,
            busyElsewhere: busy)
    }

    private func card(_ i: BackupCardInputs, file: StaticString = #filePath, line: UInt = #line) -> WBackupsCardModel {
        guard let card = BackupCardModel.make(i, format: format) else {
            XCTFail("no card", file: file, line: line)
            return WBackupsCardModel(heading: "", statusText: nil, tone: .neutral, line: "")
        }
        return card
    }

    private func labels(_ c: WBackupsCardModel) -> [String] { c.buttons.map(\.label) }

    // MARK: Whether there is a card

    func testNoCardWhileTheFirstAnswerIsAwaitedOrSignedOut() {
        XCTAssertNil(BackupCardModel.make(inputs(status: nil), format: format))
        XCTAssertNil(BackupCardModel.make(inputs(status: nil, statusFailure: BackupFailure(code: "signed_out", message: "")), format: format))
    }

    func testTheCardIsCalledBackups() {
        XCTAssertEqual(card(inputs(lastVerified: ms(daysAgo: 0, atHour: 3, minute: 12))).heading, "Backups")
    }

    // MARK: Account states

    func testFreePlanShowsTheServersWordsOnceAndPointsToPlus() {
        let c = card(inputs(status: .fixture(eligible: false, access: "none", reason: "free_plan", message: "Hosted backups are included in Plus.")))
        XCTAssertEqual(c.statusText, "Not included")
        XCTAssertEqual(c.tone, .neutral)
        XCTAssertEqual(c.line, "Hosted backups are included in Plus.")
        XCTAssertEqual(labels(c), ["Save recovery key", "See Plus"], "the file button waits for its screen")
    }

    func testAMessageThatDoesNotMentionPlusGetsTheSentenceAfterIt() {
        let c = card(inputs(status: .fixture(eligible: false, access: "none", reason: "plan_ended", message: "Your plan ended more than 30 days ago, so your hosted backups were deleted.")))
        XCTAssertEqual(c.line, "Your plan ended more than 30 days ago, so your hosted backups were deleted. Included in Plus.")
    }

    func testNotRolledOut() {
        let c = card(inputs(status: .fixture(eligible: false, access: "none", reason: "not_rolled_out", message: "Hosted backups are not available on your account yet.")))
        XCTAssertEqual(c.statusText, "Not available")
        XCTAssertEqual(c.line, "Backups are not open to your account yet.")
        XCTAssertEqual(c.buttons, [])
    }

    func testSelfHostedWithoutBackups() {
        let c = card(inputs(status: nil, statusFailure: BackupFailure(code: "not_set_up", message: "")))
        XCTAssertEqual(c.statusText, "Not available")
        XCTAssertEqual(c.line, "Backups are not set up on this server.")
    }

    func testPlanEnded() {
        let until = ms(daysAgo: -27)
        let c = card(inputs(status: .fixture(access: "restore_only", reason: "plan_ended", restorableUntil: until)))
        XCTAssertEqual(c.statusText, "Plan ended")
        XCTAssertEqual(c.tone, .warning)
        XCTAssertEqual(c.line, "Your backups are kept until 29 Dec. You can restore or download them.")
        XCTAssertEqual(labels(c), ["See Plus", "Restore"], "Download comes with its screen")
    }

    func testNeedsRecoveryKeyBeforeTheFirstUpload() {
        let c = card(inputs(keyConfirmed: false))
        XCTAssertEqual(c.statusText, "Setup needed")
        XCTAssertEqual(c.line, "Confirm your recovery key to turn on backups.")
        XCTAssertEqual(c.tone, .neutral)
        XCTAssertEqual(labels(c), ["Confirm key", "Replace key"])
        let none = card(inputs(status: .fixture(keyExists: false)))
        XCTAssertEqual(none.line, "Save your recovery key to turn on backups.")
        XCTAssertEqual(labels(none), ["Save recovery key"])
    }

    func testKeySetterSignedOutOffersConfirmOrReplace() {
        let c = card(inputs(status: .fixture(reconfirm: true)))
        XCTAssertEqual(c.statusText, "Confirm key")
        XCTAssertEqual(c.tone, .warning)
        XCTAssertEqual(c.line, "The computer that saved your recovery key was signed out. Confirm or replace your key.")
        XCTAssertEqual(labels(c), ["Confirm key", "Replace key", "Back up now"])
    }

    func testAFailingBackupIsNotHiddenByTheReconfirmFlag() {
        let c = card(inputs(status: .fixture(reconfirm: true), lastVerified: ms(daysAgo: 1), failures: 3, code: "offline", health: .failing))
        XCTAssertEqual(c.statusText, "Needs attention")
    }

    func testKeyMissingOnThisComputer() {
        let c = card(inputs(groupKey: false))
        XCTAssertEqual(c.statusText, "Needs attention")
        XCTAssertEqual(c.tone, .problem)
        XCTAssertEqual(c.line, "Can't encrypt backups on this computer. Sign in to sync again.")
        XCTAssertTrue(c.lineIsError)
    }

    // MARK: Running

    func testFirstBackupRunning() {
        let c = card(inputs(run: .running(manual: false, doneBytes: 120 << 20, totalBytes: 400 << 20, fraction: 0.3, elapsedSeconds: 100)))
        XCTAssertEqual(c.line, "Backing up: 120 of 400 MB. About 4 minutes left.")
        XCTAssertEqual(c.progress, 0.3)
        XCTAssertNil(c.statusText)
        XCTAssertEqual(labels(c), ["Pause"])
    }

    func testFirstBackupPaused() {
        let c = card(inputs(run: .paused(doneBytes: 120 << 20, totalBytes: 400 << 20)))
        XCTAssertEqual(c.statusText, "Paused")
        XCTAssertEqual(c.tone, .neutral)
        XCTAssertEqual(c.line, "Paused at 120 of 400 MB.")
        XCTAssertEqual(labels(c), ["Resume"])
    }

    func testBigBackupsCountInGigabytes() {
        let c = card(inputs(run: .running(manual: false, doneBytes: Int64(1.2 * Double(1 << 30)), totalBytes: Int64(2.1 * Double(1 << 30)), fraction: 0.57, elapsedSeconds: 600)))
        XCTAssertTrue(c.line.hasPrefix("Backing up: 1.2 of 2.1 GB. About "), c.line)
    }

    func testAnEstimateThatIsNotKnownYetSaysWorking() {
        let c = card(inputs(run: .running(manual: false, doneBytes: 0, totalBytes: 400 << 20, fraction: 0, elapsedSeconds: 5)))
        XCTAssertEqual(c.line, "Working...")
        XCTAssertNil(BackupCardModel.timeLeft(fraction: 0.5, elapsed: -3))
        XCTAssertNil(BackupCardModel.timeLeft(fraction: 1, elapsed: 3))
        XCTAssertEqual(BackupCardModel.timeLeft(fraction: 0.5, elapsed: 60), "About 1 minute left.")
        XCTAssertEqual(BackupCardModel.timeLeft(fraction: 0.1, elapsed: 3600), "About 9 hours left.")
    }

    func testBackUpNowStaysInPlaceAndIsDisabledWhileADailyBackupRuns() {
        let c = card(inputs(lastVerified: ms(daysAgo: 1, atHour: 3), run: .running(manual: false, doneBytes: 1 << 20, totalBytes: 10 << 20, fraction: 0.1, elapsedSeconds: 30)))
        XCTAssertEqual(labels(c), ["Backing up..."])
        XCTAssertEqual(c.buttons.first?.id, "backUpNow")
        XCTAssertEqual(c.buttons.first?.isEnabled, false)
        XCTAssertEqual(c.buttons.first?.reason, "A backup is already running.")
    }

    // MARK: Health

    func testHealthy() {
        let c = card(inputs(lastVerified: ms(daysAgo: 0, atHour: 3, minute: 12)))
        XCTAssertEqual(c.statusText, "Up to date")
        XCTAssertEqual(c.tone, .good)
        XCTAssertEqual(c.line, "Last backup today at 03:12. 0.4 GB stored.")
        XCTAssertEqual(labels(c), ["Back up now", "Restore", "Replace key"], "Test restore now comes with its screen")
    }

    func testHealthyYesterday() {
        XCTAssertEqual(card(inputs(lastVerified: ms(daysAgo: 1, atHour: 22, minute: 5))).line, "Last backup yesterday at 22:05. 0.4 GB stored.")
    }

    func testBehind() {
        let c = card(inputs(lastVerified: ms(daysAgo: 3)))
        XCTAssertEqual(c.statusText, "Behind")
        XCTAssertEqual(c.tone, .warning)
        XCTAssertEqual(c.line, "Last backup 3 days ago. This computer was asleep or offline.")
        XCTAssertEqual(labels(c), ["Back up now"])
    }

    func testFailingAfterThreeFailuresNamesTheReasonAndOneFix() {
        let cases: [(code: String, reason: String, fix: String)] = [
            ("offline", "no internet", "Try again"),
            ("signed_out", "you are signed out of Google", "Sign in"),
            ("session_expired", "you are signed out of Google", "Sign in"),
            ("server_error", "the server had a problem", "Try again"),
            ("incompatible", "this version is too old, update Whimbrel", "Update Whimbrel"),
        ]
        for c in cases {
            let model = card(inputs(lastVerified: ms(daysAgo: 1), failures: 3, code: c.code, health: .failing))
            XCTAssertEqual(model.statusText, "Needs attention", c.code)
            XCTAssertEqual(model.tone, .problem, c.code)
            XCTAssertEqual(model.line, "Backups are failing: \(c.reason).", c.code)
            XCTAssertEqual(labels(model), ["Copy details", c.fix], c.code)
            XCTAssertTrue(model.lineIsError)
        }
    }

    func testTheDiskIsFull() {
        let c = card(inputs(lastVerified: ms(daysAgo: 1), wait: .disk(neededBytes: Int64(1.8 * Double(1 << 30)))))
        XCTAssertEqual(c.statusText, "Needs attention")
        XCTAssertEqual(c.line, "Backups are failing: the disk is full (needs 1.8 GB).")
        XCTAssertEqual(labels(c), ["Copy details", "Free up space"])
    }

    func testSevenDaysWithNothingOnRecordIsRedWithTheBehindWords() {
        let c = card(inputs(lastVerified: ms(daysAgo: 9)))
        XCTAssertEqual(c.tone, .problem)
        XCTAssertEqual(c.line, "Last backup 23 Nov. This computer was asleep or offline.")
    }

    func testWaitingForPowerAndForWifi() {
        let power = card(inputs(lastVerified: ms(daysAgo: 1), wait: .power))
        XCTAssertEqual(power.statusText, "Waiting")
        XCTAssertEqual(power.line, "Waiting for power.")
        XCTAssertEqual(labels(power), ["Back up now"], "Back up now is never hidden")
        XCTAssertEqual(card(inputs(lastVerified: ms(daysAgo: 1), wait: .wifi)).line, "Waiting for Wi-Fi.")
    }

    func testAnotherComputerIsBackingUp() {
        let c = card(inputs(lastVerified: ms(daysAgo: 1), busy: true))
        XCTAssertEqual(c.statusText, "Waiting")
        XCTAssertEqual(c.line, "Another computer is backing up. This one will try again soon.")
    }

    func testGettingFull() {
        let c = card(inputs(status: .fixture(bytesStored: Int64(5.4 * Double(1 << 30)), softCapReached: true), lastVerified: ms(daysAgo: 0, atHour: 3)))
        XCTAssertEqual(c.statusText, "Getting full")
        XCTAssertEqual(c.tone, .warning)
        XCTAssertEqual(c.line, "Getting full: backups use 5.4 GB of 10 GB.")
    }

    func testBackupsAreFull() {
        let c = card(inputs(status: .fixture(bytesStored: 10 << 30, hardCapReached: true), lastVerified: ms(daysAgo: 1)))
        XCTAssertEqual(c.statusText, "Needs attention")
        XCTAssertEqual(c.line, "Backups are full (10 GB). Nothing was deleted.")
        XCTAssertEqual(c.tone, .problem)
    }

    func testOldBackupsOverTheLimit() {
        let c = card(inputs(lastVerified: ms(daysAgo: 1), code: "retired_bytes"))
        XCTAssertEqual(c.statusText, "Waiting")
        XCTAssertEqual(c.tone, .warning)
        XCTAssertEqual(c.line, "Your old backups from before the fresh start are over the storage limit, so new backups wait while they clear. They clear after 30 days at the latest.")
    }

    func testLibraryError() {
        let c = card(inputs(lastVerified: ms(daysAgo: 20), code: "source_corrupt"))
        XCTAssertEqual(c.statusText, "Needs attention")
        XCTAssertEqual(c.line, "Your library has an error. Your last good backup is from 12 Nov.")
    }

    func testNoBackupsYet() {
        let c = card(inputs(lastVerified: nil))
        XCTAssertEqual(c.statusText, "Waiting")
        XCTAssertEqual(c.line, "No backups yet.")
    }

    func testNoBackupsYetIsNotShownBeforeTheKeyIsSaved() {
        XCTAssertEqual(card(inputs(keyConfirmed: false, lastVerified: nil)).line, "Confirm your recovery key to turn on backups.")
    }

    func testServerUnreachableIsNeverGreen() {
        let c = card(inputs(statusFailure: BackupFailure(code: "offline", message: ""), lastVerified: ms(daysAgo: 0, atHour: 3, minute: 12)))
        XCTAssertEqual(c.statusText, "Offline")
        XCTAssertEqual(c.tone, .neutral)
        XCTAssertEqual(c.line, "Could not reach the server. Last backup today at 03:12.")
        XCTAssertEqual(labels(c), ["Try again"])
        let first = card(inputs(status: nil, statusFailure: BackupFailure(code: "offline", message: "")))
        XCTAssertEqual(first.line, "Could not reach the server.")
    }

    // MARK: Words and buttons for every state

    func testNoStateEverUsesADashAndEveryButtonIsOneThisBuildCanDo() {
        let states: [BackupCardInputs] = [
            inputs(lastVerified: ms(daysAgo: 0, atHour: 3)), inputs(lastVerified: ms(daysAgo: 3)), inputs(keyConfirmed: false),
            inputs(groupKey: false), inputs(status: .fixture(reconfirm: true)), inputs(lastVerified: nil),
            inputs(lastVerified: ms(daysAgo: 1), failures: 3, code: "offline", health: .failing),
            inputs(status: .fixture(access: "restore_only", restorableUntil: ms(daysAgo: -20))),
            inputs(status: .fixture(eligible: false, access: "none", reason: "free_plan", message: "Hosted backups are included in Plus.")),
        ]
        for i in states {
            let c = card(i)
            for text in [c.line, c.statusText ?? ""] + c.buttons.map(\.label) {
                XCTAssertFalse(text.contains("\u{2014}") || text.contains("\u{2013}"), text)
            }
            for b in c.buttons { XCTAssertTrue(BackupCardButton.implemented.contains(BackupCardButton(rawValue: b.id)!), b.id) }
        }
    }

    func testSizesReadLikeTheContract() {
        XCTAssertEqual(format.bytes(Int64(0.4 * Double(1 << 30))), "0.4 GB")
        XCTAssertEqual(format.bytes(10 << 30), "10 GB")
        XCTAssertEqual(format.bytes(40 << 20), "40 MB")
        XCTAssertEqual(format.ofTotal(120 << 20, 400 << 20), "120 of 400 MB")
    }
}
