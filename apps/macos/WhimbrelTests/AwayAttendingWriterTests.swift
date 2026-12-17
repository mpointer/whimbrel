import XCTest
@testable import Whimbrel

final class AwayAttendingWriterTests: XCTestCase {
    private let now = Date(timeIntervalSince1970: 1_800_000_000)

    private func meeting(_ id: String, start: Date, minutes: Double = 60, provider: MeetingProvider? = .zoom,
                         source: MeetingSource = .calendar, bundle: String? = nil) -> QualifyingMeeting {
        QualifyingMeeting(
            id: id, title: id, startDate: start, endDate: start.addingTimeInterval(minutes * 60), attendees: [],
            conferenceLink: provider.map { DetectedConferenceLink(provider: $0, url: URL(string: "https://example.com/j/1")!) },
            source: source, appBundleID: bundle, organizerEmail: nil, organizerName: nil,
            selfIsOrganizer: false, selfResponse: nil
        )
    }

    func test_zoom_link_meeting_in_progress_is_picked() {
        let m = meeting("a", start: now.addingTimeInterval(-600))
        XCTAssertEqual(AwayAttendingWriter.meetingForZoomCall(now: now, local: [m], synced: [])?.id, "a")
    }

    func test_ten_minutes_early_counts_eleven_does_not() {
        let early = meeting("e", start: now.addingTimeInterval(600))
        let tooEarly = meeting("t", start: now.addingTimeInterval(660))
        XCTAssertEqual(AwayAttendingWriter.meetingForZoomCall(now: now, local: [early], synced: [])?.id, "e")
        XCTAssertNil(AwayAttendingWriter.meetingForZoomCall(now: now, local: [tooEarly], synced: []))
    }

    func test_overlap_picks_newest_start() {
        let old = meeting("old", start: now.addingTimeInterval(-1800))
        let new = meeting("new", start: now.addingTimeInterval(-300))
        XCTAssertEqual(AwayAttendingWriter.meetingForZoomCall(now: now, local: [old, new], synced: [])?.id, "new")
    }

    func test_local_beats_synced() {
        let local = meeting("local", start: now.addingTimeInterval(-1800))
        let synced = meeting("synced", start: now.addingTimeInterval(-60), provider: nil)
        XCTAssertEqual(AwayAttendingWriter.meetingForZoomCall(now: now, local: [local], synced: [synced])?.id, "local")
    }

    func test_synced_meeting_counts_until_two_hours() {
        // A synced row carries a default 30-minute end that is ignored.
        let inside = meeting("in", start: now.addingTimeInterval(-7200), minutes: 30, provider: nil)
        let outside = meeting("out", start: now.addingTimeInterval(-7201), minutes: 30, provider: nil)
        XCTAssertEqual(AwayAttendingWriter.meetingForZoomCall(now: now, local: [], synced: [inside])?.id, "in")
        XCTAssertNil(AwayAttendingWriter.meetingForZoomCall(now: now, local: [], synced: [outside]))
    }

    func test_teams_link_meeting_is_ignored() {
        let m = meeting("teams", start: now.addingTimeInterval(-60), provider: .teams)
        XCTAssertNil(AwayAttendingWriter.meetingForZoomCall(now: now, local: [m], synced: []))
    }

    func test_local_meeting_past_its_end_is_ignored() {
        let m = meeting("over", start: now.addingTimeInterval(-3700), minutes: 60)
        XCTAssertNil(AwayAttendingWriter.meetingForZoomCall(now: now, local: [m], synced: []))
    }

    func test_detected_local_meeting_is_ignored() {
        let m = meeting("d", start: now.addingTimeInterval(-60), source: .detected)
        XCTAssertNil(AwayAttendingWriter.meetingForZoomCall(now: now, local: [m], synced: []))
    }

    func test_is_zoom_call_native_and_browser() {
        XCTAssertTrue(AwayAttendingWriter.isZoomCall(meeting("n", start: now, provider: nil, source: .detected, bundle: "us.zoom.xos")))
        XCTAssertTrue(AwayAttendingWriter.isZoomCall(meeting("b", start: now, provider: .zoom, source: .detected, bundle: "com.google.Chrome")))
        XCTAssertFalse(AwayAttendingWriter.isZoomCall(meeting("m", start: now, provider: .googleMeet, source: .detected, bundle: "com.google.Chrome")))
        XCTAssertFalse(AwayAttendingWriter.isZoomCall(meeting("t", start: now, provider: nil, source: .detected, bundle: "com.microsoft.teams2")))
    }

    func test_recording_inside_window_writes() {
        let local = meeting("l", start: now.addingTimeInterval(-3000), minutes: 60)
        XCTAssertTrue(AwayAttendingWriter.recordingInWindow(now: now, start: local.startDate, end: local.endDate, synced: false))
        let early = now.addingTimeInterval(600)
        XCTAssertTrue(AwayAttendingWriter.recordingInWindow(now: now, start: early, end: early.addingTimeInterval(3600), synced: false))
    }

    func test_recording_outside_window_writes_nothing() {
        let late = now.addingTimeInterval(-3700)
        XCTAssertFalse(AwayAttendingWriter.recordingInWindow(now: now, start: late, end: late.addingTimeInterval(3600), synced: false))
        let tooEarly = now.addingTimeInterval(601)
        XCTAssertFalse(AwayAttendingWriter.recordingInWindow(now: now, start: tooEarly, end: tooEarly.addingTimeInterval(3600), synced: false))
    }

    func test_synced_recording_window_ignores_end_and_stops_at_two_hours() {
        let s1 = now.addingTimeInterval(-7200), s2 = now.addingTimeInterval(-7201)
        XCTAssertTrue(AwayAttendingWriter.recordingInWindow(now: now, start: s1, end: s1.addingTimeInterval(1800), synced: true))
        XCTAssertFalse(AwayAttendingWriter.recordingInWindow(now: now, start: s2, end: s2.addingTimeInterval(1800), synced: true))
    }

    func test_only_calendar_started_recordings_mark() {
        XCTAssertTrue(AwayAttendingWriter.recordingMarks(source: .calendar, trigger: .calendar))
        XCTAssertTrue(AwayAttendingWriter.recordingMarks(source: .googleCalendar, trigger: .calendar))
        XCTAssertFalse(AwayAttendingWriter.recordingMarks(source: .calendar, trigger: .away))
        XCTAssertFalse(AwayAttendingWriter.recordingMarks(source: .detected, trigger: .detected))
        XCTAssertFalse(AwayAttendingWriter.recordingMarks(source: .detected, trigger: .calendar))
        XCTAssertFalse(AwayAttendingWriter.recordingMarks(source: .calendar, trigger: .manual))
    }

    func test_retry_only_while_call_live_and_unmarked() {
        XCTAssertTrue(AwayAttendingWriter.shouldKeepTrying(markWritten: false, callLive: true))
        XCTAssertFalse(AwayAttendingWriter.shouldKeepTrying(markWritten: true, callLive: true))
        XCTAssertFalse(AwayAttendingWriter.shouldKeepTrying(markWritten: false, callLive: false))
        XCTAssertEqual(AwayAttendingWriter.retryInterval, 30)
    }
}
