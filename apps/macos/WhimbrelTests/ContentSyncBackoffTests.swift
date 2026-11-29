import XCTest
@testable import Whimbrel

final class ContentSyncBackoffTests: XCTestCase {
    func testABacklogIsStalledOnlyOnceItsOldestChangeIsAnHourOld() {
        let now = Date()
        XCTAssertFalse(SyncTiming.backlogIsStalled(pending: 0, oldest: nil, now: now))
        XCTAssertFalse(SyncTiming.backlogIsStalled(pending: 5, oldest: now.addingTimeInterval(-59 * 60), now: now))
        XCTAssertTrue(SyncTiming.backlogIsStalled(pending: 5, oldest: now.addingTimeInterval(-61 * 60), now: now))
    }

    func testOutboxBacklogDecodesTheCoreJSON() throws {
        let b = try JSONDecoder().decode(CoreOutboxBacklog.self, from: Data(#"{"pending":3,"oldest_unix_ms":1000}"#.utf8))
        XCTAssertEqual(b.pending, 3)
        XCTAssertEqual(b.oldest, Date(timeIntervalSince1970: 1))
    }

    func testHealthySyncKeepsTheNormalInterval() {
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 0), 60)
    }

    func testRepeatedFailuresBackOffAndCapAtFifteenMinutes() {
        let delays = (1...6).map { SyncTiming.nextDelaySeconds(consecutiveFailures: $0) }
        XCTAssertEqual(delays, [120, 240, 480, 900, 900, 900])
    }

    func testADeviceFarBehindComesBackSooner() {
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 0, moreToPull: true), 10)
    }

    func testJitterStaysWithinTenPercentAndNeverReachesZero() {
        XCTAssertEqual(SyncTiming.jittered(60, unit: 0), 54)
        XCTAssertEqual(SyncTiming.jittered(60, unit: 0.5), 60)
        XCTAssertEqual(SyncTiming.jittered(60, unit: 1), 66)
        XCTAssertEqual(SyncTiming.jittered(60, unit: 7), 66, "an out-of-range random number is clamped")
        XCTAssertEqual(SyncTiming.jittered(900, unit: 1), 990)
        XCTAssertEqual(SyncTiming.jittered(0, unit: 0), 1)
    }

    func testComingBackToTheAppSyncsAtOnceButNotTwiceInQuickSuccession() {
        let now = Date()
        XCTAssertTrue(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: nil, consecutiveFailures: 0))
        XCTAssertTrue(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: now.addingTimeInterval(-30), consecutiveFailures: 0))
        XCTAssertFalse(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: now.addingTimeInterval(-5), consecutiveFailures: 0))
        XCTAssertTrue(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: now.addingTimeInterval(60), consecutiveFailures: 0), "a clock set back allows it")
    }

    func testWhileRoundsFailActivationRetriesNoMoreThanEveryTwoMinutes() {
        let now = Date()
        XCTAssertFalse(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: now.addingTimeInterval(-60), consecutiveFailures: 2))
        XCTAssertTrue(SyncTiming.activationRoundAllowed(now: now, lastRoundFinishedAt: now.addingTimeInterval(-121), consecutiveFailures: 2))
    }

    func testALocalWriteStartsARoundAfterTheDebounceAndRoundsStayTenSecondsApart() {
        let now = Date()
        XCTAssertEqual(SyncTiming.writeRoundDelay(now: now, lastRoundFinishedAt: now.addingTimeInterval(-300), consecutiveFailures: 0), 3)
        XCTAssertEqual(SyncTiming.writeRoundDelay(now: now, lastRoundFinishedAt: nil, consecutiveFailures: 0), 3)
        XCTAssertEqual(SyncTiming.writeRoundDelay(now: now, lastRoundFinishedAt: now.addingTimeInterval(-2), consecutiveFailures: 0), 8)
    }

    func testALocalWriteDoesNotCutIntoTheFailureBackoff() {
        XCTAssertNil(SyncTiming.writeRoundDelay(now: Date(), lastRoundFinishedAt: nil, consecutiveFailures: 1))
    }

    func testFailuresBeatCatchingUp() {
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 2, moreToPull: true), 240)
    }

    // MARK: Perf review item 41: a slower pace while idle or on battery

    func testAQuietMacSyncsEveryFiveMinutes() {
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 0, quiet: true), 300)
    }

    func testQuietNeverShortensABackoffOrSlowsACatchUp() {
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 1, quiet: true), 300)
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 3, quiet: true), 480)
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 6, quiet: true), 900)
        XCTAssertEqual(SyncTiming.nextDelaySeconds(consecutiveFailures: 0, moreToPull: true, quiet: true), 10)
    }

    func testQuietMeansIdleFiveMinutesOrOnBatteryButNeverWhileRecording() {
        XCTAssertFalse(SyncTiming.isQuiet(onBattery: false, idleSeconds: 299, recording: false))
        XCTAssertTrue(SyncTiming.isQuiet(onBattery: false, idleSeconds: 300, recording: false))
        XCTAssertTrue(SyncTiming.isQuiet(onBattery: true, idleSeconds: 0, recording: false))
        XCTAssertFalse(SyncTiming.isQuiet(onBattery: true, idleSeconds: 3600, recording: true), "a meeting can record with no input")
    }

    func testTheWatchdogDoesNotRestartAHealthyQuietLoop() {
        let now = Date()
        let longestQuietWait = TimeInterval(SyncTiming.jittered(SyncTiming.quietIntervalSeconds, unit: 1))
        XCTAssertFalse(SyncTiming.roundIsOverdue(now: now, since: now.addingTimeInterval(-longestQuietWait - 60), consecutiveFailures: 0))
    }

    func testAQuietWaitLooksAgainEveryMinuteAndAnActiveOneSleepsOnce() {
        XCTAssertEqual(SyncTiming.nextWaitSlice(elapsed: 0, consecutiveFailures: 0, moreToPull: false, quiet: true, unit: 0.5), 60)
        XCTAssertEqual(SyncTiming.nextWaitSlice(elapsed: 240, consecutiveFailures: 0, moreToPull: false, quiet: true, unit: 0.5), 60)
        XCTAssertEqual(SyncTiming.nextWaitSlice(elapsed: 300, consecutiveFailures: 0, moreToPull: false, quiet: true, unit: 0.5), 0)
        XCTAssertEqual(SyncTiming.nextWaitSlice(elapsed: 0, consecutiveFailures: 0, moreToPull: false, quiet: false, unit: 0.5), 60)
        // Back at the keyboard two minutes into a quiet wait: due at once.
        XCTAssertEqual(SyncTiming.nextWaitSlice(elapsed: 120, consecutiveFailures: 0, moreToPull: false, quiet: false, unit: 0.5), 0)
    }

    @MainActor
    func testAQuietWaitRunsInMinuteSlicesUntilDue() async {
        let c = ContentSyncCoordinator(coreStore: nil, syncState: SyncState(signIn: nil, worker: nil), deviceId: "mac")
        var slept: [UInt64] = []
        c.isQuiet = { true }
        c.sleepSeconds = { slept.append($0); return true }
        await c.waitForNextRound(unit: 0.5)
        XCTAssertEqual(slept, [60, 60, 60, 60, 60])
    }

    /// Coming back to the app or a local write must end the whole quiet wait, not one slice of it.
    @MainActor
    func testANudgeEndsTheWholeQuietWait() async {
        let c = ContentSyncCoordinator(coreStore: nil, syncState: SyncState(signIn: nil, worker: nil), deviceId: "mac")
        var calls = 0
        c.isQuiet = { true }
        c.sleepSeconds = { [weak c] _ in
            calls += 1
            if calls == 2 { c?.nudge(afterLocalWrite: false) }
            try? await Task.sleep(nanoseconds: 20_000_000)
            return !Task.isCancelled
        }
        await c.waitForNextRound(unit: 0.5)
        XCTAssertEqual(calls, 2)
    }

    private func stale(hours: Double, failures: Int = 0, roundMinutes: Double? = nil) -> Bool {
        let now = Date()
        // A failure is a round that finished after the last success.
        let finished = failures > 0 ? now.addingTimeInterval(-60) : now.addingTimeInterval(-hours * 3600)
        return SyncTiming.isStale(now: now, lastSuccess: now.addingTimeInterval(-hours * 3600), lastRoundFinishedAt: finished,
                                  lastActivityAt: now.addingTimeInterval(-60), roundStartedAt: roundMinutes.map { now.addingTimeInterval(-$0 * 60) })
    }

    func testFailingForTwoHoursIsStale() {
        XCTAssertTrue(stale(hours: 2, failures: 1))
        XCTAssertFalse(stale(hours: 1.9, failures: 1))
    }

    func testAMacThatJustWokeIsNotStale() {
        let now = Date()
        XCTAssertFalse(SyncTiming.isStale(now: now, lastSuccess: now.addingTimeInterval(-12 * 3600), lastRoundFinishedAt: now.addingTimeInterval(-12 * 3600),
                                          lastActivityAt: now.addingTimeInterval(-30), roundStartedAt: nil))
    }

    func testAStuckRoundIsStale() {
        XCTAssertTrue(stale(hours: 3, roundMinutes: 6))
        XCTAssertFalse(stale(hours: 3, roundMinutes: 1))
    }

    func testNeverSyncedIsNotStale() {
        XCTAssertFalse(SyncTiming.isStale(now: Date(), lastSuccess: nil, lastRoundFinishedAt: nil, lastActivityAt: nil, roundStartedAt: nil))
    }
}
