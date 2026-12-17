import Foundation
import Testing
@testable import WhimbrelUI

@Suite struct CloudRelayAccessTests {
    let key = "relayAllowed"
    private func defaults() -> UserDefaults {
        let name = "CloudRelayAccessTests-\(UUID().uuidString)"
        let d = UserDefaults(suiteName: name)!
        d.removePersistentDomain(forName: name)
        return d
    }

    @Test func testUntilTheFirstAnswerTheCardIsHiddenAndTheRelayNeverRuns() {
        let access = CloudRelayAccess.load(defaults(), key: key)
        #expect(access.allowed == nil)
        #expect(!access.showsCard)
        #expect(!access.runs(switchOn: true))
    }

    @Test func testOnlyAYesShowsTheCardAndTheRelayRunsOnlyWithTheSwitchOn() {
        var access = CloudRelayAccess()
        access.apply(enabled: false)
        #expect(!access.showsCard && !access.runs(switchOn: true))
        access.apply(enabled: true)
        #expect(access.showsCard)
        #expect(access.runs(switchOn: true))
        #expect(!access.runs(switchOn: false))
    }

    @Test func testOnlyTheWorkersRefusalChangesTheAnswerOtherFailuresKeepIt() {
        var access = CloudRelayAccess(allowed: true)
        for code in ["network", "not_signed_in", "bad_request", "plus_required", "acme_failed", "relay_not_enabled "] {
            let refused = access.apply(errorCode: code)
            #expect(!refused)
            #expect(access.allowed == true)
        }
        let refused = access.apply(errorCode: "relay_not_enabled")
        #expect(refused)
        #expect(access.allowed == false)
        var unknown = CloudRelayAccess()
        unknown.apply(errorCode: "network")
        #expect(unknown.allowed == nil)
    }

    @Test func testTheLastAnswerIsKeptAcrossLaunches() {
        let d = defaults()
        CloudRelayAccess(allowed: true).save(d, key: key)
        #expect(CloudRelayAccess.load(d, key: key) == CloudRelayAccess(allowed: true))
        CloudRelayAccess(allowed: false).save(d, key: key)
        #expect(CloudRelayAccess.load(d, key: key) == CloudRelayAccess(allowed: false))
        CloudRelayAccess(allowed: nil).save(d, key: key)
        #expect(CloudRelayAccess.load(d, key: key).allowed == nil)
    }
}

@Suite struct CloudRelayScheduleTests {
    let t0 = Date(timeIntervalSince1970: 1_000_000)

    @Test func testARoundIsDueAtOnceThenAfterItsWait() {
        var s = CloudRelaySchedule()
        #expect(s.isDue(t0))
        s.begin()
        #expect(!s.isDue(t0))
        s.end(now: t0, wait: 3000)
        #expect(!s.isDue(t0.addingTimeInterval(2999)))
        #expect(s.isDue(t0.addingTimeInterval(3000)))
    }

    @Test func testAWakeMakesTheNextRoundDueAtOnce() {
        var s = CloudRelaySchedule()
        s.begin()
        s.end(now: t0, wait: 3000)
        s.wake()
        #expect(s.isDue(t0.addingTimeInterval(1)))
    }

    @Test func testAWakeDuringARoundIsNotLostWhenTheRoundEnds() {
        var s = CloudRelaySchedule()
        s.begin()
        s.wake()
        #expect(!s.isDue(t0))  // never two rounds at once
        s.end(now: t0, wait: 3000)
        #expect(s.isDue(t0.addingTimeInterval(1)))
        // The wake was used once: the round after that waits as usual.
        s.begin()
        s.end(now: t0, wait: 3000)
        #expect(!s.isDue(t0.addingTimeInterval(1)))
    }
}

@MainActor
@Suite struct CloudRelaySingleFlightTests {
    actor Counter {
        var starts = 0
        func start() -> Int {
            starts += 1
            return starts
        }
    }

    @Test func testTwoRequestsForTheSameKeyShareOneRun() async {
        let flight = CloudRelaySingleFlight<String, Int>()
        let counter = Counter()
        let gate = AsyncStream<Void>.makeStream()
        let operation: @Sendable () async -> Int = {
            let n = await counter.start()
            for await _ in gate.stream { break }
            return n
        }
        async let first = flight.run("label-a", operation)
        // Let the first one start before the second asks.
        while !flight.isRunning { await Task.yield() }
        async let second = flight.run("label-a", operation)
        await Task.yield()
        gate.continuation.yield()
        let (a, b) = await (first, second)
        #expect(a == 1 && b == 1)
        #expect(await counter.starts == 1)
        #expect(!flight.isRunning)
    }

    @Test func testTheRunOutlivesTheCallersCancelledTask() async {
        let flight = CloudRelaySingleFlight<String, Int>()
        let counter = Counter()
        let gate = AsyncStream<Void>.makeStream()
        let operation: @Sendable () async -> Int = {
            let n = await counter.start()
            for await _ in gate.stream { break }
            return n
        }
        // The first bring-up's loop is cancelled (a server restart) while its issuance runs.
        let first = Task { await flight.run("label-a", operation) }
        while !flight.isRunning { await Task.yield() }
        first.cancel()
        // The next bring-up joins the same issuance instead of starting a second one.
        async let second = flight.run("label-a", operation)
        await Task.yield()
        gate.continuation.yield()
        #expect(await second == 1)
        #expect(await counter.starts == 1)
    }

    @Test func testAnotherKeyWaitsForTheRunningOneThenRunsItsOwn() async {
        let flight = CloudRelaySingleFlight<String, String>()
        let gate = AsyncStream<Void>.makeStream()
        let log = Log()
        async let first = flight.run("old") {
            await log.add("old start")
            for await _ in gate.stream { break }
            await log.add("old end")
            return "old"
        }
        while !flight.isRunning { await Task.yield() }
        async let second = flight.run("new") {
            await log.add("new start")
            return "new"
        }
        await Task.yield()
        gate.continuation.yield()
        let (a, b) = await (first, second)
        #expect(a == "old" && b == "new")
        #expect(await log.lines == ["old start", "old end", "new start"])
    }

    actor Log {
        var lines: [String] = []
        func add(_ line: String) { lines.append(line) }
    }
}

@Suite struct CloudRelayCertificateRuleTests {
    let prod = "https://acme-v02.api.letsencrypt.org/directory"
    let staging = "https://acme-staging-v02.api.letsencrypt.org/directory"
    let day: Int64 = 24 * 60 * 60
    let now: Int64 = 1_800_000_000
    let renewBefore: TimeInterval = 30 * 24 * 60 * 60

    @Test func testAFreshCertificateFromTheSameDirectoryAndLabelIsReused() {
        #expect(CloudRelayCertificateRule.reusable(
            certLabel: "abc", certDirectory: prod, notAfterUnix: now + 60 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
    }

    @Test func testAStagingCertificateIsNeverReusedOrServedUnderProduction() {
        #expect(!CloudRelayCertificateRule.reusable(
            certLabel: "abc", certDirectory: staging, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
        #expect(!CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: staging, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
    }

    @Test func testACertificateSavedWithoutADirectoryIsIssuedAgain() {
        #expect(!CloudRelayCertificateRule.reusable(
            certLabel: "abc", certDirectory: nil, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
    }

    @Test func testAnotherLabelOrACertificateNearItsEndIsIssuedAgain() {
        #expect(!CloudRelayCertificateRule.reusable(
            certLabel: "old", certDirectory: prod, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
        #expect(!CloudRelayCertificateRule.reusable(
            certLabel: "abc", certDirectory: prod, notAfterUnix: now + 10 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
        // Still served after a failed renewal, until it expires.
        #expect(CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: prod, notAfterUnix: now + 10 * day, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
        #expect(!CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: prod, notAfterUnix: now, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
    }

    @Test func testAnUntaggedCertificateIsStillServedUnderProductionIfItsReissueFails() {
        // Re-issued (not reusable), but served meanwhile, only under production and only until it expires.
        #expect(!CloudRelayCertificateRule.reusable(
            certLabel: "abc", certDirectory: nil, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, renewBefore: renewBefore))
        #expect(CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: nil, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
        #expect(!CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: nil, notAfterUnix: now + 80 * day, label: "abc", directory: staging, nowUnix: now, untaggedDirectory: prod))
        #expect(!CloudRelayCertificateRule.usable(
            certLabel: "old", certDirectory: nil, notAfterUnix: now + 80 * day, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
        #expect(!CloudRelayCertificateRule.usable(
            certLabel: "abc", certDirectory: nil, notAfterUnix: now, label: "abc", directory: prod, nowUnix: now, untaggedDirectory: prod))
    }
}

@Suite struct CloudRelayAccessScheduleTests {
    let t0 = Date(timeIntervalSince1970: 1_000_000)

    @Test func testNoCheckWhileThePlanLacksCloudApps() {
        var s = CloudRelayAccessSchedule()
        #expect(!s.isDue(t0))
        s.setOnPlan(false)
        #expect(!s.isDue(t0.addingTimeInterval(1_000_000)))
    }

    @Test func testACheckIsDueAtOnceWhenThePlanTurnsOnAndAtLaunch() {
        var s = CloudRelayAccessSchedule()
        s.setOnPlan(true)
        #expect(s.isDue(t0))
        s.record(.answered, now: t0)
        #expect(!s.isDue(t0.addingTimeInterval(60)))
        // Off then on again: due at once.
        s.setOnPlan(false)
        s.setOnPlan(true)
        #expect(s.isDue(t0.addingTimeInterval(60)))
        // The plan read again with the same value changes nothing.
        s.record(.answered, now: t0)
        s.setOnPlan(true)
        #expect(!s.isDue(t0.addingTimeInterval(60)))
        // A new launch starts from a fresh schedule: due at once, even after a 404.
        s.record(.notFound, now: t0)
        var relaunched = CloudRelayAccessSchedule()
        relaunched.setOnPlan(true)
        #expect(relaunched.isDue(t0))
    }

    @Test func testEachOutcomeWaitsItsOwnTime() {
        for (outcome, wait) in [
            (CloudRelayAccessSchedule.Outcome.answered, 3600.0), (.notFound, 86400), (.failed, 600), (.noCredentials, 60),
        ] {
            var s = CloudRelayAccessSchedule()
            s.setOnPlan(true)
            s.record(outcome, now: t0)
            #expect(!s.isDue(t0.addingTimeInterval(wait - 1)), "\(outcome)")
            #expect(s.isDue(t0.addingTimeInterval(wait)), "\(outcome)")
        }
    }

    @Test func testOnlyA404IsNotFound() {
        #expect(CloudRelayAccessSchedule.outcome(errorCode: "not_found") == .notFound)
        for code in ["network", "not_signed_in", "bad_request", "relay_not_enabled"] {
            #expect(CloudRelayAccessSchedule.outcome(errorCode: code) == .failed)
        }
    }
}
