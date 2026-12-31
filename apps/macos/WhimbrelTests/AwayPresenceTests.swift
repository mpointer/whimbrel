import XCTest
@testable import Whimbrel

final class AwayPresenceTests: XCTestCase {
    private let S: Int64 = 1_800_000_000_000
    private let hour: Int64 = 3_600_000

    func test_bad_json_reads_as_empty() {
        XCTAssertEqual(AwayPresence.marks("nope"), [])
        XCTAssertEqual(AwayPresence.skips("{"), [])
    }

    func test_match_within_60s() {
        XCTAssertTrue(AwayPresence.sameMeeting("Sync", 1_000_000, "Sync", 1_060_000))
        XCTAssertFalse(AwayPresence.sameMeeting("Sync", 1_000_000, "Sync", 1_060_001))
        XCTAssertFalse(AwayPresence.sameMeeting("sync", 1_000_000, "Sync", 1_000_000))
    }

    func test_far_apart_starts_never_trap() {
        XCTAssertFalse(AwayPresence.sameMeeting("Sync", Int64.max, "Sync", Int64.min))
        XCTAssertFalse(AwayPresence.sameMeeting("Sync", Int64.min, "Sync", Int64.max))
        XCTAssertFalse(AwayPresence.sameMeeting("Sync", Int64.min, "Sync", 0))
        XCTAssertTrue(AwayPresence.sameMeeting("Sync", Int64.min, "Sync", Int64.min + 60_000))
    }

    func test_attending_mark_stands_aside() {
        let list = AwayPresence.json([AwayMark(title: "Sync", startMs: S, atMs: S)])
        XCTAssertEqual(
            AwayPresence.standAside(title: "Sync", startMs: S, attending: [list], skips: [], nowMs: S + 30_000),
            .attendingElsewhere)
    }

    func test_expired_mark_ignored() {
        let list = AwayPresence.json([AwayMark(title: "Sync", startMs: S, atMs: S - 12 * hour - 1)])
        XCTAssertNil(
            AwayPresence.standAside(title: "Sync", startMs: S, attending: [list], skips: [], nowMs: S))
    }

    /// A fresh mark (not expired) for yesterday's meeting of the same title: only the start tells them apart.
    func test_recurring_title_other_day_does_not_match() {
        let list = AwayPresence.json([AwayMark(title: "Sync", startMs: S - 24 * hour, atMs: S - 60_000)])
        XCTAssertNil(
            AwayPresence.standAside(title: "Sync", startMs: S, attending: [list], skips: [], nowMs: S))
        let skips = AwayPresence.json([AwaySkip(title: "Sync", startMs: S - 2 * 60_000, setAtMs: S - 60_000, skip: true)])
        XCTAssertNil(
            AwayPresence.standAside(title: "Sync", startMs: S, attending: [], skips: [skips], nowMs: S))
    }

    /// Two devices set a skip and an undo at the same millisecond: the skip wins, in either order.
    func test_equal_set_at_tie_goes_to_the_skip() {
        func list(_ skip: Bool) -> String {
            AwayPresence.json([AwaySkip(title: "Sync", startMs: S, setAtMs: 10, skip: skip)])
        }
        XCTAssertEqual(AwayPresence.standAside(
            title: "Sync", startMs: S, attending: [], skips: [list(true), list(false)], nowMs: S), .skipped)
        XCTAssertEqual(AwayPresence.standAside(
            title: "Sync", startMs: S, attending: [], skips: [list(false), list(true)], nowMs: S), .skipped)
    }

    func test_skip_beats_mark() {
        let marks = AwayPresence.json([AwayMark(title: "Sync", startMs: S, atMs: S)])
        let skips = AwayPresence.json([AwaySkip(title: "Sync", startMs: S, setAtMs: S, skip: true)])
        XCTAssertEqual(
            AwayPresence.standAside(title: "Sync", startMs: S, attending: [marks], skips: [skips], nowMs: S),
            .skipped)
    }

    func test_unskip_on_other_device_wins_when_newer() {
        func list(_ at: Int64, _ skip: Bool) -> String {
            AwayPresence.json([AwaySkip(title: "Sync", startMs: S, setAtMs: at, skip: skip)])
        }
        XCTAssertNil(AwayPresence.standAside(
            title: "Sync", startMs: S, attending: [], skips: [list(10, true), list(20, false)], nowMs: S))
        XCTAssertEqual(AwayPresence.standAside(
            title: "Sync", startMs: S, attending: [], skips: [list(20, true), list(10, false)], nowMs: S),
            .skipped)
    }

    func test_adding_replaces_same_meeting_and_prunes() {
        var json = AwayPresence.adding(AwayMark(title: "Sync", startMs: S, atMs: S), to: "[]", nowMs: S)
        json = AwayPresence.adding(AwayMark(title: "Sync", startMs: S + 1_000, atMs: S + 5_000), to: json, nowMs: S + 5_000)
        XCTAssertEqual(AwayPresence.marks(json), [AwayMark(title: "Sync", startMs: S + 1_000, atMs: S + 5_000)])

        let old = AwayPresence.json([AwayMark(title: "Old", startMs: S - 20 * hour, atMs: S - 13 * hour)])
        let pruned = AwayPresence.adding(AwayMark(title: "Sync", startMs: S, atMs: S), to: old, nowMs: S)
        XCTAssertEqual(AwayPresence.marks(pruned).map(\.title), ["Sync"])
    }

    func test_json_uses_sorted_camelCase_keys() {
        XCTAssertEqual(AwayPresence.json([AwayMark(title: "T", startMs: 2, atMs: 3)]),
                       #"[{"atMs":3,"startMs":2,"title":"T"}]"#)
        XCTAssertEqual(AwayPresence.json([AwaySkip(title: "T", startMs: 2, setAtMs: 3, skip: true)]),
                       #"[{"setAtMs":3,"skip":true,"startMs":2,"title":"T"}]"#)
    }

    func test_adding_skip_replaces_and_prunes() {
        var json = AwayPresence.adding(AwaySkip(title: "A", startMs: S, setAtMs: 1, skip: true), to: "[]", nowMs: S)
        json = AwayPresence.adding(AwaySkip(title: "A", startMs: S, setAtMs: 2, skip: false), to: json, nowMs: S)
        XCTAssertEqual(AwayPresence.skips(json).map(\.setAtMs), [2])
        let old = AwayPresence.json([AwaySkip(title: "Old", startMs: S - 13 * hour, setAtMs: 1, skip: true)])
        let pruned = AwayPresence.adding(AwaySkip(title: "A", startMs: S, setAtMs: 2, skip: true), to: old, nowMs: S)
        XCTAssertEqual(AwayPresence.skips(pruned).map(\.title), ["A"])
    }
}
