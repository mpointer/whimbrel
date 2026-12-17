import XCTest
@testable import Whimbrel

@MainActor
final class AwaySyncSettingsTests: XCTestCase {
    private func settings() -> AwaySyncSettings {
        let suite = "AwaySyncSettingsTests"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return AwaySyncSettings(defaults: defaults)
    }

    func test_role_unset_this_other() {
        XCTAssertEqual(AwayDevice.role(awayId: "  ", ownId: "B", approved: ["A", "B"]), .unset)
        XCTAssertEqual(AwayDevice.role(awayId: "B", ownId: "B", approved: ["A", "B"]), .this)
        XCTAssertEqual(AwayDevice.role(awayId: "A", ownId: "B", approved: ["A", "B"]), .other("A"))
    }

    func test_removed_device_counts_as_unset() {
        XCTAssertEqual(AwayDevice.role(awayId: "A", ownId: "B", approved: ["B"]), .unset)
    }

    func test_empty_approved_list_keeps_current_answer() {
        XCTAssertEqual(AwayDevice.role(awayId: "A", ownId: "B", approved: []), .other("A"))
    }

    func test_on_enable() {
        XCTAssertEqual(AwayDevice.onEnable(awayId: "", ownId: "B", approved: ["A", "B"]), .claim)
        XCTAssertEqual(AwayDevice.onEnable(awayId: "B", ownId: "B", approved: ["A", "B"]), .alreadyThis)
        XCTAssertEqual(AwayDevice.onEnable(awayId: "A", ownId: "B", approved: ["A", "B"]), .askToMove(fromDeviceId: "A"))
    }

    /// M2: turning on from Settings pulls first only on an enrolled Mac with no round this launch.
    func test_enable_pulls_first_only_when_enrolled_without_a_round() {
        XCTAssertTrue(AwayDevice.pullsBeforeEnable(enrolled: true, roundCompleted: false))
        XCTAssertFalse(AwayDevice.pullsBeforeEnable(enrolled: true, roundCompleted: true))
        XCTAssertFalse(AwayDevice.pullsBeforeEnable(enrolled: false, roundCompleted: false))
    }

    /// M2: with no round completed (the pull failed), turning on never claims an unset choice it has not seen.
    func test_enable_decision_never_claims_before_a_round() {
        let approved: Set<String> = ["A", "B"]
        XCTAssertNil(AwayDevice.enableDecision(enrolled: false, roundCompleted: true, awayId: "A", ownId: "B", approved: approved))
        XCTAssertEqual(AwayDevice.enableDecision(enrolled: true, roundCompleted: true, awayId: "", ownId: "B", approved: approved), .claim)
        XCTAssertNil(AwayDevice.enableDecision(enrolled: true, roundCompleted: false, awayId: "", ownId: "B", approved: approved))
        XCTAssertEqual(AwayDevice.enableDecision(enrolled: true, roundCompleted: false, awayId: "A", ownId: "B", approved: approved),
                       .askToMove(fromDeviceId: "A"))
        XCTAssertEqual(AwayDevice.enableDecision(enrolled: true, roundCompleted: false, awayId: "B", ownId: "B", approved: approved),
                       .alreadyThis)
    }

    func test_enabled_mac_claims_unset_after_round() {
        XCTAssertTrue(AwayDevice.shouldClaim(enabled: true, roundCompleted: true, role: .unset))
    }

    func test_no_claim_before_first_round() {
        XCTAssertFalse(AwayDevice.shouldClaim(enabled: true, roundCompleted: false, role: .unset))
    }

    func test_no_claim_when_other_approved() {
        XCTAssertFalse(AwayDevice.shouldClaim(enabled: true, roundCompleted: true, role: .other("A")))
        XCTAssertFalse(AwayDevice.shouldClaim(enabled: true, roundCompleted: true, role: .this))
    }

    func test_no_claim_when_disabled() {
        XCTAssertFalse(AwayDevice.shouldClaim(enabled: false, roundCompleted: true, role: .unset))
    }

    func test_not_enrolled_runs_as_today() {
        for role in [AwayDeviceRole.unset, .this, .other("A")] {
            XCTAssertTrue(AwayDevice.runsHere(enabled: true, enrolled: false, role: role))
        }
        XCTAssertFalse(AwayDevice.runsHere(enabled: false, enrolled: false, role: .this))
    }

    func test_enrolled_unset_runs_until_claimed() {
        XCTAssertTrue(AwayDevice.runsHere(enabled: true, enrolled: true, role: .unset))
        XCTAssertFalse(AwayDevice.runsHere(enabled: false, enrolled: true, role: .unset))
    }

    /// A Mac that runs Away Mode never marks itself attending: its own Away join's Zoom call would
    /// otherwise make that join stand aside (a lone Mac, or an enrolled one before the claim).
    func test_marking_is_suppressed_where_away_runs() {
        for (enrolled, role) in [(false, AwayDeviceRole.unset), (false, .other("A")), (true, .unset), (true, .this)] {
            let runs = AwayDevice.runsHere(enabled: true, enrolled: enrolled, role: role)
            XCTAssertTrue(runs)
            XCTAssertFalse(AwayDevice.writesAttendingMark(runsHere: runs, role: role), "\(enrolled) \(role)")
        }
        // Off the Away device the user's own meetings are marked, so the Away device stands aside.
        XCTAssertTrue(AwayDevice.writesAttendingMark(
            runsHere: AwayDevice.runsHere(enabled: true, enrolled: true, role: .other("A")), role: .other("A")))
        XCTAssertTrue(AwayDevice.writesAttendingMark(
            runsHere: AwayDevice.runsHere(enabled: false, enrolled: true, role: .unset), role: .unset))
        // The Away device with Away Mode switched off still never marks.
        XCTAssertFalse(AwayDevice.writesAttendingMark(
            runsHere: AwayDevice.runsHere(enabled: false, enrolled: true, role: .this), role: .this))
    }

    func test_stand_aside_ignores_own_marks_but_not_own_skips() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        s.addMark(AwayMark(title: "Standup", startMs: now, atMs: now), ownId: "B", nowMs: now)
        XCTAssertNil(s.standAside(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        s.setSkip(AwaySkip(title: "Standup", startMs: now, setAtMs: now, skip: true), ownId: "B", nowMs: now)
        XCTAssertEqual(s.standAside(title: "Standup", startMs: now, ownId: "B", nowMs: now), .skipped)
    }

    func test_enrolled_this_runs() {
        XCTAssertTrue(AwayDevice.runsHere(enabled: true, enrolled: true, role: .this))
        XCTAssertFalse(AwayDevice.runsHere(enabled: false, enrolled: true, role: .this))
    }

    func test_enrolled_other_does_not_run() {
        XCTAssertFalse(AwayDevice.runsHere(enabled: true, enrolled: true, role: .other("A")))
    }

    func test_sync_values_carry_only_own_keys() {
        let s = settings()
        XCTAssertTrue(s.apply(fieldKey: "away.attending.X", value: "[]", ownId: "B"))
        XCTAssertEqual(s.syncValues(ownId: "B").map(\.0),
                       ["away.deviceId", "away.deviceId.setBy", "away.attending.B", "away.skip.B"])
    }

    /// Zeroes `keys`' sync timestamps, runs `body`, and returns the timestamps it left (then zeroes them again).
    private func timestamps(_ keys: [String], after body: () -> Void) -> [Int64] {
        keys.forEach { SettingsFieldTimestamps.setTimestamp(0, for: $0) }
        body()
        let stamps = keys.map { SettingsFieldTimestamps.timestamp(for: $0) }
        keys.forEach { SettingsFieldTimestamps.setTimestamp(0, for: $0) }
        return stamps
    }

    func test_claim_touches_the_choice_and_its_setter() {
        let s = settings()
        let stamps = timestamps(["away.deviceId", "away.deviceId.setBy"]) { s.claim(by: "LEDGER-B") }
        XCTAssertTrue(stamps.allSatisfy { $0 > 0 }, "\(stamps)")
    }

    func test_add_mark_touches_only_own_attending_key() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        let stamps = timestamps(["away.attending.LEDGER-B", "away.skip.LEDGER-B", "away.attending.LEDGER-X"]) {
            s.addMark(AwayMark(title: "Standup", startMs: now, atMs: now), ownId: "LEDGER-B", nowMs: now)
        }
        XCTAssertGreaterThan(stamps[0], 0)
        XCTAssertEqual(stamps[1], 0)
        XCTAssertEqual(stamps[2], 0)
    }

    func test_set_skip_touches_only_own_skip_key() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        let stamps = timestamps(["away.skip.LEDGER-B", "away.attending.LEDGER-B"]) {
            s.setSkip(AwaySkip(title: "Standup", startMs: now, setAtMs: now, skip: true), ownId: "LEDGER-B", nowMs: now)
        }
        XCTAssertGreaterThan(stamps[0], 0)
        XCTAssertEqual(stamps[1], 0)
    }

    func test_gathered_settings_carry_own_away_keys_only() {
        let suite = "AwaySyncSettingsTests.gather"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let away = AwaySyncSettings(defaults: defaults)
        let now: Int64 = 1_000_000_000
        let mark = AwayMark(title: "Standup", startMs: now, atMs: now)
        let skip = AwaySkip(title: "Standup", startMs: now, setAtMs: now, skip: true)
        XCTAssertTrue(away.apply(fieldKey: "away.attending.LEDGER-X", value: AwayPresence.json([mark]), ownId: "LEDGER-B"))
        away.claim(by: "LEDGER-B")
        away.addMark(mark, ownId: "LEDGER-B", nowMs: now)
        away.setSkip(skip, ownId: "LEDGER-B", nowMs: now)
        let sync = SettingsSyncCoordinator(
            routing: RoutingSettings(), retention: RetentionSettings(), promptLibrary: PromptLibrarySettings(),
            profile: ProfileSettings(defaults: defaults), routineHost: RoutineHostSettings(defaults: defaults),
            syncState: SyncState(signIn: nil, worker: nil), awaySync: away, ownDeviceId: "LEDGER-B"
        )
        let pushed = sync.gatherLocalSettings().fields
        XCTAssertEqual(pushed["away.deviceId"]?.value, "LEDGER-B")
        XCTAssertEqual(pushed["away.deviceId.setBy"]?.value, "LEDGER-B")
        XCTAssertEqual(pushed["away.attending.LEDGER-B"]?.value, AwayPresence.json([mark]))
        XCTAssertEqual(pushed["away.skip.LEDGER-B"]?.value, AwayPresence.json([skip]))
        XCTAssertGreaterThan(pushed["away.attending.LEDGER-B"]?.updatedAtUnixMs ?? 0, 0)
        XCTAssertGreaterThan(pushed["away.skip.LEDGER-B"]?.updatedAtUnixMs ?? 0, 0)
        XCTAssertNil(pushed["away.attending.LEDGER-X"], "another device's list is never pushed from here")
        for key in ["away.deviceId", "away.deviceId.setBy", "away.attending.LEDGER-B", "away.skip.LEDGER-B"] {
            SettingsFieldTimestamps.setTimestamp(0, for: key)
        }
    }

    func test_apply_routes_remote_and_own_keys() {
        let s = settings()
        XCTAssertTrue(s.apply(fieldKey: "away.attending.X", value: "v", ownId: "B"))
        XCTAssertEqual(s.remote["away.attending.X"], "v")
        XCTAssertTrue(s.apply(fieldKey: "away.attending.B", value: "own", ownId: "B"))
        XCTAssertEqual(s.ownMarks, "own")
        XCTAssertNil(s.remote["away.attending.B"])
        XCTAssertTrue(s.apply(fieldKey: "away.deviceId", value: "A", ownId: "B"))
        XCTAssertEqual(s.deviceId, "A")
        XCTAssertFalse(s.apply(fieldKey: "away.other", value: "v", ownId: "B"))
    }

    func test_stand_aside_reads_remote_marks() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        let mark = AwayMark(title: "Standup", startMs: now, atMs: now)
        _ = s.apply(fieldKey: "away.attending.X", value: AwayPresence.json([mark]), ownId: "B")
        XCTAssertEqual(s.standAside(title: "Standup", startMs: now, ownId: "B", nowMs: now), .attendingElsewhere)
        XCTAssertFalse(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        let skip = AwaySkip(title: "Standup", startMs: now, setAtMs: now, skip: true)
        _ = s.apply(fieldKey: "away.skip.X", value: AwayPresence.json([skip]), ownId: "B")
        XCTAssertTrue(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        XCTAssertEqual(s.standAside(title: "Standup", startMs: now, ownId: "B", nowMs: now), .skipped)
    }

    func test_toggle_skip_twice_unskips() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        XCTAssertFalse(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        s.setSkip(AwaySkip(title: "Standup", startMs: now, setAtMs: now,
                           skip: !s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now)),
                  ownId: "B", nowMs: now)
        XCTAssertTrue(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        s.setSkip(AwaySkip(title: "Standup", startMs: now, setAtMs: now + 1000,
                           skip: !s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000)),
                  ownId: "B", nowMs: now + 1000)
        XCTAssertFalse(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000))
    }

    func test_toggleSkip_flips_and_reports_the_new_state() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        XCTAssertTrue(s.toggleSkip(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        XCTAssertTrue(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now))
        XCTAssertFalse(s.toggleSkip(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000))
        XCTAssertFalse(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000))
    }

    func test_toggleSkip_undoes_a_skip_another_device_set() {
        let s = settings()
        let now: Int64 = 1_000_000_000
        let skip = AwaySkip(title: "Standup", startMs: now, setAtMs: now, skip: true)
        _ = s.apply(fieldKey: "away.skip.X", value: AwayPresence.json([skip]), ownId: "B")
        XCTAssertFalse(s.toggleSkip(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000))
        XCTAssertFalse(s.isSkipped(title: "Standup", startMs: now, ownId: "B", nowMs: now + 1000))
    }

    func test_skip_item_shows_only_when_enrolled_and_away_mode_is_in_use() {
        XCTAssertTrue(AwayDevice.showsSkip(enrolled: true, role: .this))
        XCTAssertTrue(AwayDevice.showsSkip(enrolled: true, role: .other("A")))
        XCTAssertFalse(AwayDevice.showsSkip(enrolled: true, role: .unset))
        for role in [AwayDeviceRole.unset, .this, .other("A")] {
            XCTAssertFalse(AwayDevice.showsSkip(enrolled: false, role: role))
        }
    }

    func test_alert_skip_shows_only_off_the_away_device() {
        XCTAssertTrue(AwayDevice.showsSkipInAlert(enrolled: true, role: .other("A")))
        XCTAssertFalse(AwayDevice.showsSkipInAlert(enrolled: true, role: .this))
        XCTAssertFalse(AwayDevice.showsSkipInAlert(enrolled: true, role: .unset))
        XCTAssertFalse(AwayDevice.showsSkipInAlert(enrolled: false, role: .other("A")))
    }

    func test_skip_label_follows_the_state() {
        XCTAssertEqual(AwayDevice.skipTitle(skipped: false), String(localized: "Don't join this one for me"))
        XCTAssertEqual(AwayDevice.skipTitle(skipped: true), String(localized: "Let Away Mode join this one"))
        XCTAssertNotEqual(AwayDevice.skipTitle(skipped: false), AwayDevice.skipTitle(skipped: true))
    }

    func test_skip_offered_until_a_local_meeting_ends() {
        let start = Date(timeIntervalSince1970: 1_000_000)
        let end = start.addingTimeInterval(1800)
        XCTAssertTrue(AwayDevice.skipOffered(start: start, end: end, synced: false, now: start.addingTimeInterval(-3600)))
        XCTAssertTrue(AwayDevice.skipOffered(start: start, end: end, synced: false, now: start.addingTimeInterval(1799)))
        XCTAssertFalse(AwayDevice.skipOffered(start: start, end: end, synced: false, now: end))
    }

    func test_skip_offered_for_a_synced_meeting_until_two_hours_after_start() {
        let start = Date(timeIntervalSince1970: 1_000_000)
        let defaultEnd = start.addingTimeInterval(1800)
        XCTAssertTrue(AwayDevice.skipOffered(start: start, end: defaultEnd, synced: true, now: start.addingTimeInterval(3600)))
        XCTAssertTrue(AwayDevice.skipOffered(start: start, end: defaultEnd, synced: true, now: start.addingTimeInterval(7199)))
        XCTAssertFalse(AwayDevice.skipOffered(start: start, end: defaultEnd, synced: true, now: start.addingTimeInterval(7200)))
    }
}
