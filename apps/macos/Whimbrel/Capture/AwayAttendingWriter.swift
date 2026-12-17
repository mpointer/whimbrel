import Foundation

/// Which meeting this Mac is attending, for the "attending" marker the Away device reads
/// (`AwayMark`). Pure rules only; `AppState.noteAttending` writes the marker.
enum AwayAttendingWriter {
    /// A meeting counts from this long before its start.
    static let leadIn: TimeInterval = 600
    /// A meeting that another device synced has no real end, so it counts this long after its start.
    static let syncedLength: TimeInterval = 7200
    /// While a detected Zoom call is live and no marker is written for it, the lookup repeats this often.
    static let retryInterval: TimeInterval = 30

    /// The meeting a live Zoom call belongs to. A local meeting with a Zoom link, from 10 minutes
    /// before its start to its end, wins (newest start first); else a synced meeting (no link needed)
    /// from 10 minutes before its start to two hours after it, ignoring its end. Else nil.
    static func meetingForZoomCall(now: Date, local: [QualifyingMeeting], synced: [QualifyingMeeting]) -> QualifyingMeeting? {
        let localHit = local
            .filter { $0.source != .detected && $0.conferenceLink?.provider == .zoom
                && recordingInWindow(now: now, start: $0.startDate, end: $0.endDate, synced: false) }
            .max { $0.startDate < $1.startDate }
        if let localHit { return localHit }
        return synced
            .filter { recordingInWindow(now: now, start: $0.startDate, end: $0.endDate, synced: true) }
            .max { $0.startDate < $1.startDate }
    }

    /// The native Zoom app, or a browser on a Zoom link.
    static func isZoomCall(_ detected: QualifyingMeeting) -> Bool {
        detected.appBundleID == "us.zoom.xos" || detected.conferenceLink?.provider == .zoom
    }

    /// Whether `now` is inside a meeting's marker window: `start - 600 s ... end` for a local meeting,
    /// `start - 600 s ... start + 7200 s` for a synced one (its end is a default and is ignored).
    static func recordingInWindow(now: Date, start: Date, end: Date, synced: Bool) -> Bool {
        let upper = synced ? start.addingTimeInterval(syncedLength) : end
        return now >= start.addingTimeInterval(-leadIn) && now <= upper
    }

    /// A recording writes a marker only when started for a calendar meeting: never a detected or
    /// hand-started recording, never the Away join itself.
    static func recordingMarks(source: MeetingSource, trigger: CoreMeetingTrigger) -> Bool {
        source != .detected && trigger == .calendar
    }

    /// Keep looking for the call's meeting while the call is live and no marker has been written for it.
    static func shouldKeepTrying(markWritten: Bool, callLive: Bool) -> Bool {
        !markWritten && callLive
    }
}
