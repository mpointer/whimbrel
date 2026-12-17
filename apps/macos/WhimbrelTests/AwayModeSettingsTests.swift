import XCTest
@testable import Whimbrel

private final class FakeKeepAwake: KeepAwakeControlling {
    var begins = 0
    var ends = 0
    func begin() { begins += 1 }
    func end() { ends += 1 }
}

@MainActor
final class AwayModeSettingsTests: XCTestCase {
    private func makeDefaults() -> UserDefaults {
        let name = "AwayModeSettingsTests-\(UUID().uuidString)"
        let d = UserDefaults(suiteName: name)!
        addTeardownBlock { d.removePersistentDomain(forName: name) }
        return d
    }

    func test_default_off() {
        let fake = FakeKeepAwake()
        let s = AwayModeSettings(defaults: makeDefaults(), keepAwake: fake)
        XCTAssertFalse(s.enabled)
        XCTAssertEqual(fake.begins, 0)
    }

    func test_unavailable_stays_off_and_clears_an_earlier_choice() {
        let d = makeDefaults()
        AwayModeSettings(defaults: d, keepAwake: FakeKeepAwake()).enabled = true
        let fake = FakeKeepAwake()
        let s = AwayModeSettings(defaults: d, keepAwake: fake, available: false)
        XCTAssertFalse(s.enabled)
        XCTAssertEqual(fake.begins, 0, "a switch that can't join must not keep the Mac awake")
        XCTAssertFalse(AwayModeSettings(defaults: d, keepAwake: FakeKeepAwake()).enabled)
    }

    func test_enable_begins_keep_awake() {
        let fake = FakeKeepAwake()
        let s = AwayModeSettings(defaults: makeDefaults(), keepAwake: fake)
        s.enabled = true
        XCTAssertEqual(fake.begins, 1)
        XCTAssertEqual(fake.ends, 0)
    }

    func test_disable_ends() {
        let fake = FakeKeepAwake()
        let s = AwayModeSettings(defaults: makeDefaults(), keepAwake: fake)
        s.enabled = true
        s.enabled = false
        XCTAssertEqual(fake.ends, 1)
    }

    func test_restored_on_init_begins_keep_awake() {
        let d = makeDefaults()
        d.set(true, forKey: "com.mpointer.kestrel.awayModeEnabled")
        let fake = FakeKeepAwake()
        let s = AwayModeSettings(defaults: d, keepAwake: fake)
        XCTAssertTrue(s.enabled)
        XCTAssertEqual(fake.begins, 1)
    }

    private func settingsSync() -> SettingsSyncCoordinator {
        let suite = "AwayModeSettingsTests.rounds"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return SettingsSyncCoordinator(
            routing: RoutingSettings(), retention: RetentionSettings(), promptLibrary: PromptLibrarySettings(),
            profile: ProfileSettings(defaults: defaults), routineHost: RoutineHostSettings(defaults: defaults),
            syncState: SyncState(signIn: nil, worker: nil))
    }

    private final class RoundLog {
        var running = 0
        var most = 0
        var count = 0
        var completed: [Bool] = []
    }

    /// #1318: an Away Mode forced round while another round runs waits for it, then runs its own.
    func test_settings_rounds_run_one_at_a_time() async {
        let sync = settingsSync()
        let log = RoundLog()
        sync.onRoundCompleted = { log.completed.append($0) }
        sync.roundOverride = {
            log.running += 1
            log.most = max(log.most, log.running)
            log.count += 1
            try? await Task.sleep(nanoseconds: 50_000_000)
            log.running -= 1
            return true
        }
        async let first = sync.syncNow()
        async let second = sync.syncNow()
        async let third = sync.syncNow()
        let results = await [first, second, third]
        XCTAssertEqual(results, [true, true, true])
        XCTAssertEqual(log.count, 3, "each caller gets a round of its own")
        XCTAssertEqual(log.most, 1, "never two rounds at once")
        XCTAssertEqual(log.completed, [true, true, true])
    }

    /// #1318: the wait behind a running round is capped, so a forced Away round never times out behind a slow one.
    func test_a_settings_round_waits_at_most_the_limit() async {
        let sync = settingsSync()
        let log = RoundLog()
        sync.roundWaitLimitSeconds = 0.05
        sync.roundOverride = {
            log.running += 1
            log.most = max(log.most, log.running)
            log.count += 1
            try? await Task.sleep(nanoseconds: 1_000_000_000)
            log.running -= 1
            return true
        }
        async let first = sync.syncNow()
        async let second = sync.syncNow()
        let results = await [first, second]
        XCTAssertEqual(results, [true, true])
        XCTAssertEqual(log.count, 2)
        XCTAssertEqual(log.most, 2, "the second ran alongside once the wait passed the limit")
    }

    /// #1318: no-store mode runs no settings round, Away Mode's forced ones included.
    func test_no_store_mode_runs_no_settings_round() async {
        let sync = settingsSync()
        let log = RoundLog()
        sync.roundsAllowed = false
        sync.roundOverride = { log.count += 1; return true }
        let ok = await sync.syncNow()
        XCTAssertFalse(ok)
        XCTAssertEqual(log.count, 0)
    }

    /// #1328: a Mac removed from sync on another device never runs Away Mode or claims the Away device, whatever
    /// its stale idea of the choice; it still runs as before when it was never in sync.
    func test_a_mac_removed_from_sync_never_runs_or_claims_away_mode() {
        for role in [AwayDeviceRole.this, .unset, .other("A")] {
            XCTAssertFalse(AwayDevice.runsHere(enabled: true, enrolled: true, role: role, removed: true), "\(role)")
            XCTAssertFalse(AwayDevice.shouldClaim(enabled: true, roundCompleted: true, role: role, removed: true), "\(role)")
        }
        XCTAssertTrue(AwayDevice.runsHere(enabled: true, enrolled: true, role: .this, removed: false))
        XCTAssertTrue(AwayDevice.runsHere(enabled: true, enrolled: false, role: .unset))
        XCTAssertTrue(AwayDevice.shouldClaim(enabled: true, roundCompleted: true, role: .unset, removed: false))
    }
}
