import XCTest
@testable import Whimbrel

private let t0 = Date(timeIntervalSince1970: 1_800_000_000)

private final class FakeChat: ZoomChatPosting {
    var result = true
    var posts: [String] = []
    func post(_ text: String) async -> Bool {
        posts.append(text)
        return result
    }
}

private final class FakeLeaver: ZoomLeaving {
    var leaves = 0
    func leave() async -> Bool {
        leaves += 1
        return true
    }
}

/// A scripted Zoom window (the last state repeats) on a fake clock that each sleep advances.
@MainActor
private final class FakeAwayEnvironment: AwayEnvironment {
    struct Outcome: Equatable {
        let meetingId: Int64
        let outcome: AwayOutcome
    }

    var now = t0
    var isScreenLocked = false
    var isAccessibilityTrusted = true
    var isMicInUse = false
    var isRecording = false
    var profileName = "Mike"
    /// Enrolled and the Away device by default, so the grace runs.
    var deviceStatus: AwayDeviceStatus {
        get { deviceStatusReads += 1; return stubDeviceStatus }
        set { stubDeviceStatus = newValue }
    }
    private var stubDeviceStatus = AwayDeviceStatus.this
    /// How often the coordinator read `deviceStatus` (it reads the keychain in the app).
    private(set) var deviceStatusReads = 0
    var openResult = true
    var states: [ZoomWindowState]
    let captureId: Int64 = 100

    private(set) var opened: [URL] = []
    /// When each `open` happened, and how many settings rounds had run by then.
    private(set) var openedAt: [Date] = []
    private(set) var syncCountAtOpen: [Int] = []
    private(set) var lastState: ZoomWindowState?
    /// The Zoom state last read when each capture started.
    private(set) var stateAtCapture: [ZoomWindowState?] = []
    private(set) var endCaptures = 0
    private(set) var missedRows: [String] = []
    private(set) var outcomes: [Outcome] = []
    private(set) var followups: [AwayFollowupRequest] = []
    let fakeChat = FakeChat()
    let fakeLeaver = FakeLeaver()
    var chat: ZoomChatPosting { fakeChat }
    var leaver: ZoomLeaving { fakeLeaver }

    init(states: [ZoomWindowState]) { self.states = states }

    /// Results of the forced settings rounds in order; the last repeats. Empty: every round succeeds.
    var syncResults: [Bool] = []
    private(set) var syncCount = 0
    /// The marker or skip visible on this device at a given time. Default: none.
    var standAsideAfter: (Date) -> AwayStandAside? = { _ in nil }
    /// Per meeting id; when set, it decides instead of `standAsideAfter`.
    var standAsideFor: ((String, Date) -> AwayStandAside?)?
    private(set) var discarded: [Int64] = []
    /// `outcomes` as each `discardCapture` began.
    private(set) var outcomesAtDiscard: [[Outcome]] = []

    func syncSettings() async -> Bool {
        syncCount += 1
        guard !syncResults.isEmpty else { return true }
        return syncResults.count > 1 ? syncResults.removeFirst() : syncResults[0]
    }

    func standAside(_ m: QualifyingMeeting) -> AwayStandAside? { standAsideFor?(m.id, now) ?? standAsideAfter(now) }

    /// What `discardCapture` answers: true, the delete was scheduled.
    var discardResult = true
    func discardCapture(meetingId: Int64) async -> Bool {
        discarded.append(meetingId)
        outcomesAtDiscard.append(outcomes)
        return discardResult
    }

    func open(_ url: URL) -> Bool {
        opened.append(url)
        openedAt.append(now)
        syncCountAtOpen.append(syncCount)
        onOpen?()
        return openResult
    }

    func zoomState() -> ZoomWindowState {
        let state = states.count > 1 ? states.removeFirst() : states[0]
        lastState = state
        return state
    }

    /// Runs inside `open`.
    var onOpen: (() -> Void)?

    /// Runs inside `startCapture`, while the coordinator's own join is still in progress.
    var onCapture: (() -> Void)?

    func startCapture(_ m: QualifyingMeeting) async -> Int64? {
        stateAtCapture.append(lastState)
        isRecording = true
        onCapture?()
        return captureId
    }

    /// The capture's meeting audio, read in order; the last repeats. Default: recording at once.
    var audio: [AwayCaptureAudio] = [.recording]
    private(set) var audioReads = 0
    /// How many audio reads had happened when each outcome was set.
    private(set) var audioReadsAtOutcome: [Int] = []

    func captureAudio() -> AwayCaptureAudio {
        audioReads += 1
        return audio.count > 1 ? audio.removeFirst() : audio[0]
    }

    /// When the app ends the capture on its own (Stop, a recording limit). Nil: never.
    var captureEndsAt: Date?
    func captureEnded() -> Bool {
        guard endCaptures == 0, let captureEndsAt else { return false }
        return now >= captureEndsAt
    }

    func endCapture() {
        endCaptures += 1
        isRecording = false
        steps.append("end")
    }

    /// The order of the capture and Zoom steps, for the failed-notice path.
    private(set) var steps: [String] = []
    private(set) var unannouncedEnds = 0
    func endCaptureUnannounced() -> Bool {
        unannouncedEnds += 1
        isRecording = false
        steps.append("discard-stop")
        return unannouncedResult
    }

    private(set) var noticesPosted = 0
    func noticePosted() {
        noticesPosted += 1
        steps.append("posted")
    }

    /// What `endCaptureUnannounced` answers: true, ended unheard.
    var unannouncedResult = true

    /// What `forgetCapture` answers: true, forgotten.
    var forgetResult = true
    private(set) var forgotten: [Int64] = []
    func forgetCapture(meetingId: Int64) async -> Bool {
        forgotten.append(meetingId)
        steps.append("forget")
        return forgetResult
    }

    func insertMissedMeeting(_ m: QualifyingMeeting) async -> Int64? {
        missedRows.append(m.id)
        return 200 + Int64(missedRows.count)
    }

    func setOutcome(meetingId: Int64, outcome: AwayOutcome, at: Date) async {
        audioReadsAtOutcome.append(audioReads)
        outcomes.append(Outcome(meetingId: meetingId, outcome: outcome))
    }

    func recordFollowup(_ req: AwayFollowupRequest) async {
        followups.append(req)
    }

    func sleep(seconds: Double) async {
        now = now.addingTimeInterval(seconds)
        await Task.yield()
    }
}

@MainActor
final class AwayModeCoordinatorTests: XCTestCase {
    private func meeting(id: String = "m1", start: Date = t0, minutes: Double = 30,
                         organizer: Bool = false, response: SelfResponse? = .accepted,
                         source: MeetingSource = .calendar) -> QualifyingMeeting {
        QualifyingMeeting(
            id: id, title: "Weekly sync", startDate: start, endDate: start.addingTimeInterval(minutes * 60),
            attendees: ["Ana"],
            conferenceLink: DetectedConferenceLink(provider: .zoom, url: URL(string: "https://acme.zoom.us/j/123456789?pwd=abc")!),
            source: source, appBundleID: nil, organizerEmail: "ana@acme.com", organizerName: "Ana",
            selfIsOrganizer: organizer, selfResponse: response
        )
    }

    private func coordinator(_ env: FakeAwayEnvironment, enabled: Bool = true) -> AwayModeCoordinator {
        AwayModeCoordinator(env: env, isEnabled: { enabled })
    }

    /// Nothing was captured or posted, Zoom was left, and the meeting got a missed row and a follow-up.
    private func assertMissed(_ env: FakeAwayEnvironment, _ outcome: AwayOutcome, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(env.stateAtCapture.isEmpty, "capture started", file: file, line: line)
        XCTAssertTrue(env.fakeChat.posts.isEmpty, "chat posted", file: file, line: line)
        XCTAssertEqual(env.missedRows, ["m1"], file: file, line: line)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 201, outcome: outcome)], file: file, line: line)
        XCTAssertEqual(env.followups.map(\.meetingId), [201], file: file, line: line)
    }

    func test_leaves_when_not_muted() async {
        let env = FakeAwayEnvironment(states: [.notOpen, .inMeeting(micMuted: false, videoOff: true)])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.micNotMuted))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .micNotMuted)
    }

    func test_camera_on_leaves_and_says_so() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: false)])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.cameraOn))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .cameraOn)
    }

    func test_mic_and_camera_both_unconfirmed_is_the_general_outcome() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: false, videoOff: false)])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.notMuted))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .notMuted)
    }

    func test_unconfirmed_names_only_a_known_single_failure() {
        XCTAssertEqual(AwayModeCoordinator.unconfirmed(.inMeeting(micMuted: true, videoOff: false)), .cameraOn)
        XCTAssertEqual(AwayModeCoordinator.unconfirmed(.inMeeting(micMuted: false, videoOff: true)), .micNotMuted)
        XCTAssertEqual(AwayModeCoordinator.unconfirmed(.inMeeting(micMuted: false, videoOff: false)), .notMuted)
        XCTAssertEqual(AwayModeCoordinator.unconfirmed(.notOpen), .notMuted)
    }

    func test_passcode_prompt_is_failure() async {
        let env = FakeAwayEnvironment(states: [.notOpen, .passcodePrompt])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.passcodeRequired))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .passcodeRequired)
    }

    func test_stands_aside_when_mic_in_use() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.isMicInUse = true
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_stands_aside_when_recording() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.isRecording = true
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
    }

    func test_overlap_marks_second_missed() async {
        let env = FakeAwayEnvironment(states: Array(repeating: .inMeeting(micMuted: true, videoOff: true), count: 5) + [.ended])
        let c = coordinator(env)
        let first = Task { await c.run(for: meeting(id: "m1")) }
        // Wait until the first run is in the meeting and recording.
        for _ in 0..<1000 where env.stateAtCapture.isEmpty { await Task.yield() }
        XCTAssertTrue(c.isRunning)
        XCTAssertTrue(env.isRecording)

        let second = await c.run(for: meeting(id: "m2", start: t0.addingTimeInterval(5 * 60)))
        XCTAssertEqual(second, .finished(.missedOverlap))
        XCTAssertEqual(env.missedRows, ["m2"])
        XCTAssertEqual(env.followups.map(\.meetingId), [201])
        XCTAssertEqual(env.opened.count, 1)

        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .finished(.attended))
        XCTAssertFalse(c.isRunning)
    }

    func test_app_never_opens_is_failure() async {
        let env = FakeAwayEnvironment(states: [.notOpen])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.appFailed))
        // The 90 s grace, then 60 s for Zoom to open.
        XCTAssertGreaterThanOrEqual(env.now.timeIntervalSince(t0), 150)
        XCTAssertLessThan(env.now.timeIntervalSince(t0), 153)
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
        assertMissed(env, .appFailed)
    }

    func test_seen_then_lost_window_still_leaves() async {
        // In the meeting (unmuted) at 50 s, then the window reads as gone past the 60 s mark.
        let env = FakeAwayEnvironment(states: Array(repeating: .notOpen, count: 25)
            + [.inMeeting(micMuted: false, videoOff: true), .notOpen])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.appFailed))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .appFailed)
    }

    func test_open_refused_is_failure_at_once() async {
        let env = FakeAwayEnvironment(states: [.notOpen])
        env.openResult = false
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.appFailed))
        // At once after the grace.
        XCTAssertEqual(env.now, t0.addingTimeInterval(AwayModeCoordinator.grace))
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
        assertMissed(env, .appFailed)
    }

    func test_happy_path_attended() async {
        let env = FakeAwayEnvironment(states: [
            .notOpen, .inMeeting(micMuted: true, videoOff: true), .inMeeting(micMuted: true, videoOff: true), .ended,
        ])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.opened, [URL(string: "zoommtg://zoom.us/join?action=join&confno=123456789&pwd=abc")!])
        XCTAssertEqual(env.stateAtCapture, [.inMeeting(micMuted: true, videoOff: true)])
        XCTAssertEqual(env.fakeChat.posts, [
            "Mike can't make it live. Their Whimbrel notes app is capturing this meeting so they can catch up.",
        ])
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended)])
        XCTAssertTrue(env.followups.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
    }

    // MARK: Meeting audio only, no microphone (#1302)

    /// Here rather than in AudioCaptureServiceTests, which CI's swift-tests list does not run.
    func test_an_away_meeting_records_no_microphone() {
        XCTAssertFalse(CaptureTracks.includesMicrophone(trigger: .away))
        for trigger: CoreMeetingTrigger in [.calendar, .detected, .manual] {
            XCTAssertTrue(CaptureTracks.includesMicrophone(trigger: trigger), "\(trigger)")
        }
    }

    func test_capture_audio_reading() {
        func of(ours: Bool = true, began: Bool = true, finished: Bool = false, active: Bool = true, arrived: Bool = false,
                degraded: Bool = false, paused: Bool = false) -> AwayCaptureAudio {
            AwayCaptureAudio.of(ours: ours, startBegan: began, startFinished: finished, systemActive: active, arrived: arrived,
                                degraded: degraded, paused: paused)
        }
        XCTAssertEqual(of(arrived: true), .recording)
        XCTAssertEqual(of(), .starting, "open, no audio yet")
        XCTAssertEqual(of(active: false), .starting, "not open yet")
        XCTAssertEqual(of(began: false, active: false, degraded: true), .starting, "a reason left from the last recording")
        XCTAssertEqual(of(active: false, degraded: true), .failed)
        XCTAssertEqual(of(active: false, degraded: true, paused: true), .failed, "a resume that couldn't reopen it")
        XCTAssertEqual(of(paused: true), .recording)
        XCTAssertEqual(of(ours: false, active: false, degraded: true), .recording, "the app ended it: not an audio failure")
        // The app clears its in-flight start flag when the start finishes, and the coordinator only reads the audio
        // after that: the finished start must count, or every Away capture reads as never started (0.9.97-0.9.98).
        XCTAssertEqual(of(began: false, finished: true, arrived: true), .recording, "start finished, audio arriving")
        XCTAssertEqual(of(began: false, finished: true), .starting, "start finished, no audio yet")
        XCTAssertEqual(of(began: false, finished: true, active: false, degraded: true), .failed)
        XCTAssertEqual(of(began: false, finished: false, arrived: true), .starting, "the start not yet begun")
    }

    /// The real app passes whether its start has finished; the flag it clears at that moment can't be the only input.
    func test_capture_audio_reads_the_finished_start_from_the_app() throws {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Whimbrel/AppState.swift")
        let text = try String(contentsOf: url, encoding: .utf8)
        let start = try XCTUnwrap(text.range(of: "func captureAudio() -> AwayCaptureAudio {"))
        let body = text[start.upperBound...].prefix(600)
        XCTAssertTrue(body.contains("startFinished: !app.isStartingMeeting"), "captureAudio must pass the finished start")
    }

    func test_chat_notice_waits_for_the_meeting_audio() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .ended])
        env.audio = [.starting, .starting, .recording]
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.fakeChat.posts.count, 1)
        XCTAssertEqual(env.audioReadsAtOutcome.first, 3, "posted and marked only after the audio arrived")
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
    }

    /// Nobody was told yet, so what was recorded is deleted unheard, as when the notice can't be posted
    /// (Mike, 2026-12-18): a missed row with no audio carries the outcome.
    func test_audio_that_never_starts_posts_nothing_discards_and_leaves() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.audio = [.starting]
        let m = meeting()
        let outcome = await coordinator(env).run(for: m)
        XCTAssertEqual(outcome, .finished(.audioFailed))
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.unannouncedEnds, 1)
        XCTAssertEqual(env.endCaptures, 0, "never the ending that transcribes")
        XCTAssertEqual(env.forgotten, [100])
        XCTAssertEqual(env.steps, ["discard-stop", "forget"])
        XCTAssertEqual(env.missedRows, [m.id])
        XCTAssertEqual(env.outcomes, [.init(meetingId: 201, outcome: .audioFailed)])
        XCTAssertEqual(env.followups.map(\.meetingId), [201])
        XCTAssertEqual(env.noticesPosted, 0, "nothing held is released")
        XCTAssertGreaterThanOrEqual(env.audioReads, Int(AwayModeCoordinator.audioConfirmTimeout / AwayModeCoordinator.audioPollSeconds))
    }

    func test_audio_that_fails_at_start_never_falls_back() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.audio = [.failed]
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.audioFailed))
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.unannouncedEnds, 1)
        XCTAssertEqual(env.endCaptures, 0)
        XCTAssertEqual(env.forgotten, [100])
        XCTAssertEqual(env.audioReads, 1)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 201, outcome: .audioFailed)])
    }

    /// The forget failed (or the capture continued an earlier recording's row): that row stays, labeled.
    func test_audio_that_never_starts_keeps_the_labeled_row_when_the_forget_fails() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.audio = [.starting]
        env.forgetResult = false
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.audioFailed))
        XCTAssertEqual(env.unannouncedEnds, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .audioFailed)])
        XCTAssertEqual(env.followups.map(\.meetingId), [100])
        XCTAssertEqual(env.noticesPosted, 0)
    }

    func test_audio_lost_mid_meeting_leaves_and_keeps_what_was_recorded() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.audio = [.recording, .recording, .recording, .failed]
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.audioFailed))
        XCTAssertEqual(env.fakeChat.posts.count, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertTrue(env.discarded.isEmpty, "the partial recording is kept")
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .audioFailed)])
        XCTAssertEqual(env.followups.map(\.meetingId), [100])
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    // MARK: The recording stops before the meeting ends (#1324)

    func test_recording_stopped_by_the_app_leaves_and_says_so() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.captureEndsAt = t0.addingTimeInterval(10 * 60)
        let outcome = await coordinator(env).run(for: meeting(minutes: 60))
        XCTAssertEqual(outcome, .finished(.recordingEndedEarly))
        XCTAssertLessThan(env.now, t0.addingTimeInterval(11 * 60), "left at once, not at the scheduled end")
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .recordingEndedEarly)])
        XCTAssertEqual(env.followups.map(\.meetingId), [100])
        XCTAssertTrue(env.discarded.isEmpty, "what was recorded is kept")
        XCTAssertTrue(env.forgotten.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_recording_stopped_after_the_user_unmuted_stays_in_the_meeting() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .inMeeting(micMuted: false, videoOff: true)])
        env.captureEndsAt = t0.addingTimeInterval(10 * 60)
        let outcome = await coordinator(env).run(for: meeting(minutes: 60))
        XCTAssertEqual(outcome, .finished(.recordingEndedEarly))
        XCTAssertEqual(env.fakeLeaver.leaves, 0, "the user took over: never pressed Leave on them")
        XCTAssertEqual(env.outcomes.last, .init(meetingId: 100, outcome: .recordingEndedEarly))
    }

    func test_zoom_showing_the_end_on_the_same_poll_is_attended() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .ended])
        env.captureEndsAt = t0
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
    }

    func test_the_app_end_rules_an_away_capture_keeps() {
        XCTAssertFalse(AwayEndRules.asksCheckIn(trigger: .away), "nobody is there to answer")
        XCTAssertFalse(AwayEndRules.endsOnSilence(trigger: .away))
        for trigger: CoreMeetingTrigger in [.calendar, .detected, .manual] {
            XCTAssertTrue(AwayEndRules.asksCheckIn(trigger: trigger), "\(trigger)")
            XCTAssertTrue(AwayEndRules.endsOnSilence(trigger: trigger), "\(trigger)")
        }
    }

    func test_mute_confirmed_within_window_joins() async {
        let env = FakeAwayEnvironment(states: [
            .inMeeting(micMuted: false, videoOff: false), .inMeeting(micMuted: true, videoOff: false),
            .inMeeting(micMuted: true, videoOff: true), .ended,
        ])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.stateAtCapture, [.inMeeting(micMuted: true, videoOff: true)])
    }

    func test_scheduled_end_leaves_while_still_muted() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        let outcome = await coordinator(env).run(for: meeting(minutes: 10))
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertGreaterThanOrEqual(env.now, t0.addingTimeInterval(15 * 60))
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
    }

    func test_scheduled_end_stays_when_user_took_over() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .inMeeting(micMuted: false, videoOff: true)])
        let outcome = await coordinator(env).run(for: meeting(minutes: 10))
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
    }

    func test_chat_copy_without_a_name() {
        XCTAssertEqual(AwayModeCoordinator.chatMessage(profileName: "  "),
                       "I can't make it live. My Whimbrel notes app is capturing this meeting so I can catch up.")
    }

    /// #1303: nobody was told, so the recording stops with no transcript, Away leaves, the capture is forgotten,
    /// and a missed row with no audio carries the outcome and the follow-up.
    func test_chat_failure_discards_the_recording_and_leaves() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.fakeChat.result = false
        let m = meeting()
        let outcome = await coordinator(env).run(for: m)
        XCTAssertEqual(outcome, .finished(.chatNotPostedLeft))
        XCTAssertEqual(env.stateAtCapture.count, 1)
        XCTAssertEqual(env.fakeChat.posts.count, 1)
        XCTAssertEqual(env.unannouncedEnds, 1)
        XCTAssertEqual(env.endCaptures, 0, "never the ending that transcribes")
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.forgotten, [100])
        XCTAssertEqual(env.steps, ["discard-stop", "forget"], "the recording stops before anything else")
        XCTAssertEqual(env.missedRows, [m.id])
        XCTAssertEqual(env.outcomes, [.init(meetingId: 201, outcome: .chatNotPostedLeft)])
        XCTAssertEqual(env.followups.map(\.meetingId), [201])
        XCTAssertFalse(env.outcomes.contains { $0.outcome == .chatNotPosted }, "the old outcome is never written")
        XCTAssertEqual(env.noticesPosted, 0, "nothing held is released")
    }

    /// The forget failed (or a recording continued into the row): the row stays, labeled, with the follow-up.
    func test_chat_failure_keeps_the_labeled_row_when_the_forget_fails() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.fakeChat.result = false
        env.forgetResult = false
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.chatNotPostedLeft))
        XCTAssertEqual(env.unannouncedEnds, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .chatNotPostedLeft)])
        XCTAssertEqual(env.followups.map(\.meetingId), [100])
        XCTAssertEqual(env.noticesPosted, 0)
    }

    /// The stop found nothing of its own to end: Away still leaves and reports the outcome, never `attended`.
    func test_chat_failure_when_the_stop_finds_nothing_still_leaves() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.fakeChat.result = false
        env.unannouncedResult = false
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.chatNotPostedLeft))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.endCaptures, 0)
        XCTAssertEqual(env.noticesPosted, 0)
    }

    func test_chat_posted_attends_and_keeps_the_recording() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .ended])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.unannouncedEnds, 0)
        XCTAssertTrue(env.forgotten.isEmpty)
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended)])
        XCTAssertTrue(env.followups.isEmpty)
        XCTAssertEqual(env.steps.first, "posted", "a part held while posting is released once the notice is up")
    }

    func test_removed_keeps_partial() async {
        let env = FakeAwayEnvironment(states: [
            .inMeeting(micMuted: true, videoOff: true), .inMeeting(micMuted: true, videoOff: true), .removed,
        ])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.removed))
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .removed)])
        XCTAssertEqual(env.followups.count, 1)
        let f = env.followups[0]
        XCTAssertEqual(f.meetingId, 100)
        XCTAssertEqual(f.organizerEmail, "ana@acme.com")
        XCTAssertEqual(f.organizerName, "Ana")
        XCTAssertEqual(f.profileName, "Mike")
        XCTAssertEqual(f.meetingStartUnixMs, Int64(t0.timeIntervalSince1970 * 1000))
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_locked_screen() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.isScreenLocked = true
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.screenLocked))
        XCTAssertTrue(env.opened.isEmpty)
        assertMissed(env, .screenLocked)
    }

    func test_accessibility_off_opens_nothing_and_says_why() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        env.isAccessibilityTrusted = false
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.accessibilityNeeded))
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
        XCTAssertEqual(env.endCaptures, 0)
        assertMissed(env, .accessibilityNeeded)
    }

    func test_accessibility_is_not_checked_when_you_are_already_in_a_call() async {
        let env = FakeAwayEnvironment(states: [.notOpen])
        env.isAccessibilityTrusted = false
        env.isMicInUse = true
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.outcomes.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_waiting_room_timeout() async {
        let env = FakeAwayEnvironment(states: [.notOpen, .waitingRoom])
        let outcome = await coordinator(env).run(for: meeting(minutes: 60))
        XCTAssertEqual(outcome, .finished(.waitingRoom))
        XCTAssertGreaterThanOrEqual(env.now, t0.addingTimeInterval(10 * 60))
        XCTAssertLessThan(env.now, t0.addingTimeInterval(10 * 60 + 3))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        assertMissed(env, .waitingRoom)
    }

    func test_waiting_room_gives_up_at_a_short_meetings_end() async {
        let env = FakeAwayEnvironment(states: [.waitingRoom])
        let outcome = await coordinator(env).run(for: meeting(minutes: 5))
        XCTAssertEqual(outcome, .finished(.waitingRoom))
        XCTAssertLessThan(env.now, t0.addingTimeInterval(5 * 60 + 3))
    }

    func test_ineligible_declined_or_organizer() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        let c = coordinator(env)
        let declined = await c.run(for: meeting(response: .declined))
        XCTAssertEqual(declined, .notHandled)
        let organized = await c.run(for: meeting(organizer: true))
        XCTAssertEqual(organized, .notHandled)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)

        XCTAssertTrue(AwayModeCoordinator.eligible(meeting(response: nil)))
        XCTAssertTrue(AwayModeCoordinator.eligible(meeting(response: .tentative)))
        XCTAssertTrue(AwayModeCoordinator.eligible(meeting(response: .needsAction)))
    }

    func test_disabled_before_start_hands_back() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        let outcome = await coordinator(env, enabled: false).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    /// Not the Away device (the gate is `isEnabled`): stands aside before any settings round.
    func test_not_away_device_stands_aside() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        let outcome = await coordinator(env, enabled: false).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertEqual(env.syncCount, 0)
        XCTAssertTrue(env.opened.isEmpty)
    }

    /// The coordinator owns a meeting through its grace and its join, and no longer once the run returns.
    func test_owns_meeting_during_grace_and_join() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .ended])
        let c = coordinator(env)
        var duringGrace: [Bool] = []
        var otherDuringGrace: [Bool] = []
        var duringJoin: [Bool] = []
        env.standAsideAfter = { [unowned c] _ in
            if !c.isRunning {
                duringGrace.append(c.owns("m1"))
                otherDuringGrace.append(c.owns("m2"))
            }
            return nil
        }
        env.onOpen = { [unowned c] in duringJoin.append(c.owns("m1")) }
        XCTAssertFalse(c.owns("m1"))
        let outcome = await c.run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertFalse(duringGrace.isEmpty)
        XCTAssertTrue(duringGrace.allSatisfy { $0 })
        XCTAssertTrue(otherDuringGrace.allSatisfy { !$0 })
        XCTAssertEqual(duringJoin, [true])
        XCTAssertFalse(c.owns("m1"))
    }

    func test_present_hands_back_to_alert() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true)])
        let c = coordinator(env)
        XCTAssertFalse(c.userIsPresent)
        env.isMicInUse = true
        XCTAssertTrue(c.userIsPresent)
        let outcome = await c.run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.followups.isEmpty)
    }

    /// Checked from inside the capture call, so the run is certainly still in progress. (Polling
    /// with `Task.yield()` raced: the scripted run could finish before the check, and then the
    /// mic really did mean the user was present.)
    func test_own_join_is_not_user_presence() async {
        let env = FakeAwayEnvironment(states: Array(repeating: .inMeeting(micMuted: true, videoOff: true), count: 3) + [.ended])
        let c = coordinator(env)
        var presentDuringOwnJoin: Bool?
        env.onCapture = { [unowned c] in
            env.isMicInUse = true
            presentDuringOwnJoin = c.userIsPresent
        }
        _ = await c.run(for: meeting())
        XCTAssertEqual(presentDuringOwnJoin, false)
        // Once the run is over, the same mic use does count as the user.
        XCTAssertTrue(c.userIsPresent)
    }

    func test_google_calendar_meeting_eligible() {
        XCTAssertTrue(AwayModeCoordinator.eligible(meeting(source: .googleCalendar)))
    }

    func test_detected_meeting_ineligible() {
        XCTAssertFalse(AwayModeCoordinator.eligible(meeting(source: .detected)))
    }

    func test_takes_prompt_only_when_join_available_and_enabled() {
        XCTAssertTrue(AwayModeCoordinator.takesPrompt(meeting(), enabled: true, joinAvailable: true))
        XCTAssertFalse(AwayModeCoordinator.takesPrompt(meeting(), enabled: true, joinAvailable: false))
        XCTAssertFalse(AwayModeCoordinator.takesPrompt(meeting(), enabled: false, joinAvailable: true))
        XCTAssertFalse(AwayModeCoordinator.takesPrompt(meeting(response: .declined), enabled: true, joinAvailable: true))
        // The live join is on only in DEBUG builds until the manual pass is done.
        #if DEBUG
        XCTAssertTrue(AppState.awayZoomJoinEnabled)
        #else
        XCTAssertFalse(AppState.awayZoomJoinEnabled)
        #endif
    }

    func test_same_meeting_never_rejoins() async {
        let env = FakeAwayEnvironment(states: [.inMeeting(micMuted: true, videoOff: true), .removed])
        let c = coordinator(env)
        let first = await c.run(for: meeting())
        XCTAssertEqual(first, .finished(.removed))
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .notHandled)
        XCTAssertEqual(env.opened.count, 1)
    }

    // MARK: - Several devices (#1283)

    private let muted = ZoomWindowState.inMeeting(micMuted: true, videoOff: true)

    func test_marker_at_start_stands_aside_without_row() async {
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { _ in .attendingElsewhere }
        let c = coordinator(env)
        let outcome = await c.run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertTrue(outcome.goesToPrompt)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.outcomes.isEmpty)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertGreaterThanOrEqual(env.syncCount, 1)
        XCTAssertEqual(env.now, t0, "decided at the start, without waiting")
        XCTAssertFalse(c.isWaiting)
        XCTAssertFalse(c.isRunning)
    }

    func test_stand_aside_does_not_mark_handled() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        var marked = true
        env.standAsideAfter = { _ in marked ? .attendingElsewhere : nil }
        let c = coordinator(env)
        let first = await c.run(for: meeting())
        XCTAssertEqual(first, .stoodAsideFor(.attendingElsewhere))
        XCTAssertTrue(env.opened.isEmpty)

        // Re-prompted after the marker went away: past the grace, so one round, a check, then the join.
        marked = false
        env.now = t0.addingTimeInterval(120)
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .finished(.attended))
        XCTAssertEqual(env.opened.count, 1)
        XCTAssertEqual(env.syncCountAtOpen, [2])
        let third = await c.run(for: meeting())
        XCTAssertEqual(third, .notHandled, "a joined meeting is handled")
    }

    func test_same_meeting_again_during_its_grace_is_not_a_second_meeting() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        let c = coordinator(env)
        let first = Task { await c.run(for: meeting()) }
        for _ in 0..<1000 where !c.isWaiting { await Task.yield() }
        XCTAssertTrue(c.isWaiting)
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .notHandled)
        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .finished(.attended))
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.opened.count, 1)
    }

    func test_skip_at_start_stands_aside() async {
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { _ in .skipped }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.skipped))
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_marker_at_60s_stands_aside_before_joining() async {
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(60) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.syncCount, 3, "rounds at 0, 45 and 90 s")
        XCTAssertEqual(env.now, t0.addingTimeInterval(90))
    }

    func test_no_marker_joins_after_grace() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt.count, 1)
        XCTAssertGreaterThanOrEqual(env.openedAt[0], t0.addingTimeInterval(90))
        XCTAssertEqual(env.syncCountAtOpen, [3])
    }

    func test_sync_failure_still_joins_after_grace() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        env.syncResults = [false]
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt, [t0.addingTimeInterval(90)])
        XCTAssertEqual(env.syncCountAtOpen, [3])
    }

    func test_late_run_does_one_round_then_joins() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        env.now = t0.addingTimeInterval(100)
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt, [t0.addingTimeInterval(100)], "never waits backwards")
        XCTAssertEqual(env.syncCountAtOpen, [1])
    }

    func test_run_between_rounds_does_the_passed_round_now() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        env.now = t0.addingTimeInterval(50)
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt, [t0.addingTimeInterval(90)])
        XCTAssertEqual(env.syncCountAtOpen, [2], "one round at once for 0 and 45 s, one at 90 s")
    }

    func test_user_present_during_grace_stands_aside() async {
        let env = FakeAwayEnvironment(states: [muted])
        let c = coordinator(env)
        let run = Task { await c.run(for: meeting()) }
        for _ in 0..<1000 where !c.isWaiting { await Task.yield() }
        XCTAssertTrue(c.isWaiting)
        XCTAssertFalse(c.userIsPresent)
        env.isMicInUse = true
        let outcome = await run.value
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertFalse(c.isWaiting)
        // Not handled: a re-prompt runs again.
        env.isMicInUse = false
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .finished(.attended))
    }

    func test_marker_during_join_leaves_without_row_or_chat() async {
        // The grace ends at 90 s; Zoom shows the waiting room at 90 and 92 s, the marker lands at 91 s.
        let env = FakeAwayEnvironment(states: [.waitingRoom, .waitingRoom, muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(91) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertEqual(env.opened.count, 1)
        XCTAssertTrue(env.stateAtCapture.isEmpty)
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.outcomes.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
    }

    func test_stand_aside_during_join_does_not_mark_handled() async {
        let env = FakeAwayEnvironment(states: [.waitingRoom, .waitingRoom, muted, .ended])
        var marked = true
        env.standAsideAfter = { marked && $0 >= t0.addingTimeInterval(91) ? .attendingElsewhere : nil }
        let c = coordinator(env)
        let first = await c.run(for: meeting())
        XCTAssertEqual(first, .stoodAsideFor(.attendingElsewhere))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)

        // The marker went away; a re-prompt runs again and joins.
        marked = false
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .finished(.attended))
        XCTAssertEqual(env.opened.count, 2)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    func test_marker_on_the_confirming_poll_never_records() async {
        let env = FakeAwayEnvironment(states: [.notOpen, muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(91) ? .skipped : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.skipped))
        XCTAssertTrue(env.stateAtCapture.isEmpty)
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
    }

    /// I1: the marker lands while Zoom is still launching the join. Away waits for Zoom to show the
    /// meeting and then leaves it, so the join it opened is never left unattended.
    func test_marker_before_zoom_shows_the_meeting_leaves_once_it_does() async {
        // Open at 90 s; Zoom reads not open at 90 and 92 s (marker from 91 s), then shows the meeting at 94 s.
        let env = FakeAwayEnvironment(states: [.notOpen, .notOpen, muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(91) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.now, t0.addingTimeInterval(94))
        XCTAssertTrue(env.stateAtCapture.isEmpty)
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.outcomes.isEmpty)
    }

    /// I1: Zoom never shows the meeting: no Leave is pressed, and the watch ends at the open timeout.
    func test_marker_before_zoom_shows_the_meeting_does_not_press_leave() async {
        let env = FakeAwayEnvironment(states: [.notOpen])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(91) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertEqual(env.fakeLeaver.leaves, 0)
        XCTAssertGreaterThanOrEqual(env.now, t0.addingTimeInterval(90 + AwayModeCoordinator.appOpenTimeout))
        XCTAssertLessThan(env.now, t0.addingTimeInterval(90 + AwayModeCoordinator.appOpenTimeout + 3))
        XCTAssertTrue(env.stateAtCapture.isEmpty)
        XCTAssertTrue(env.fakeChat.posts.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.outcomes.isEmpty)
    }

    func test_user_arrives_after_3_min_keeps_recording() async {
        // Capture starts at 90 s; the in-meeting checks run every 60 s. Marker at 3 min 40 s after capture.
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(90 + 220) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.userJoinedElsewhere))
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .userJoinedElsewhere)])
        XCTAssertTrue(env.discarded.isEmpty)
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertEqual(env.fakeChat.posts.count, 1)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.followups.isEmpty)
        XCTAssertLessThan(env.now, t0.addingTimeInterval(90 + 220 + 61))
    }

    /// #1318: the sync status (a keychain read in the app) is read once per run, not on every grace and
    /// in-meeting check.
    func test_device_status_is_read_once_per_run() async {
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(90 + 220) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.userJoinedElsewhere))
        XCTAssertGreaterThan(env.syncCount, 3, "the grace and the in-meeting checks ran")
        XCTAssertEqual(env.deviceStatusReads, 1)
    }

    func test_user_arrives_after_1_min_discards_recording() async {
        // Marker 30 s after capture; the first in-meeting check finds it under 2 minutes in.
        let env = FakeAwayEnvironment(states: [muted])
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(90 + 30) ? .attendingElsewhere : nil }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.userJoinedElsewhere))
        XCTAssertEqual(env.discarded, [100])
        // #1318: labeled before the delete's wait, so a quit during it keeps the right label.
        let labeled: [FakeAwayEnvironment.Outcome] = [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .userJoinedElsewhere)]
        XCTAssertEqual(env.outcomesAtDiscard, [labeled])
        XCTAssertEqual(env.outcomes, labeled)
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertTrue(env.missedRows.isEmpty)
    }

    /// I4: the delete could not be scheduled, so the short recording is kept and marked left for another device.
    func test_short_recording_kept_when_discard_is_not_possible() async {
        let env = FakeAwayEnvironment(states: [muted])
        env.discardResult = false
        env.standAsideAfter = { $0 >= t0.addingTimeInterval(90 + 30) ? .attendingElsewhere : nil }
        let c = coordinator(env)
        let outcome = await c.run(for: meeting())
        XCTAssertEqual(outcome, .finished(.userJoinedElsewhere))
        XCTAssertEqual(env.discarded, [100])
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended), .init(meetingId: 100, outcome: .userJoinedElsewhere)])
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertEqual(env.fakeLeaver.leaves, 1)
        XCTAssertFalse(c.isRunning)
    }

    /// I6: the second meeting arrives during the first one's grace and waits for it to decide. The first
    /// joins, so the second is missed.
    func test_double_booked_second_meeting_is_missed_overlap() async {
        // The first stays in its meeting (muted) until its scheduled end plus the overrun.
        let env = FakeAwayEnvironment(states: [muted])
        let c = coordinator(env)
        let first = Task { await c.run(for: meeting(id: "m1", minutes: 10)) }
        for _ in 0..<1000 where !c.isWaiting { await Task.yield() }
        XCTAssertTrue(c.isWaiting)
        XCTAssertTrue(env.opened.isEmpty)

        let second = await c.run(for: meeting(id: "m2"))
        XCTAssertEqual(second, .finished(.missedOverlap))
        XCTAssertEqual(env.missedRows, ["m2"])
        XCTAssertEqual(env.opened.count, 1, "missed only once the first had joined")
        XCTAssertFalse(c.owns("m2"))

        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .finished(.attended))
        XCTAssertEqual(env.opened.count, 1)
        XCTAssertFalse(c.isWaiting)
        XCTAssertFalse(c.isRunning)
    }

    /// I6: the second meeting arrives during the first one's grace; the first stands aside (a marker from
    /// 60 s), so the second goes on with its own checks and joins.
    func test_double_booked_first_stands_aside_second_joins() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        let c = coordinator(env)
        var secondQueuedDuringFirstGrace = false
        env.standAsideFor = { [unowned c] id, now in
            if id == "m1", c.owns("m2") { secondQueuedDuringFirstGrace = true }
            return id == "m1" && now >= t0.addingTimeInterval(60) ? .attendingElsewhere : nil
        }
        let first = Task { await c.run(for: meeting(id: "m1")) }
        for _ in 0..<1000 where !c.isWaiting { await Task.yield() }
        XCTAssertTrue(c.isWaiting)

        let second = await c.run(for: meeting(id: "m2"))
        let firstOutcome = await first.value
        XCTAssertEqual(firstOutcome, .stoodAsideFor(.attendingElsewhere))
        XCTAssertEqual(second, .finished(.attended))
        XCTAssertTrue(secondQueuedDuringFirstGrace, "the second waited (and was owned) while the first decided")
        XCTAssertEqual(env.opened.count, 1)
        XCTAssertGreaterThanOrEqual(env.openedAt[0], t0.addingTimeInterval(AwayModeCoordinator.grace))
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended)])
        XCTAssertFalse(c.owns("m2"))
        XCTAssertFalse(c.isWaiting)
        XCTAssertFalse(c.isRunning)
    }

    func test_waiting_hands_over_to_running_without_a_gap() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        let c = coordinator(env)
        var busyAtOpen: (waiting: Bool, running: Bool)?
        env.onOpen = { [unowned c] in busyAtOpen = (c.isWaiting, c.isRunning) }
        _ = await c.run(for: meeting())
        XCTAssertEqual(busyAtOpen?.waiting, false)
        XCTAssertEqual(busyAtOpen?.running, true)
    }

    /// I3: Away Mode switched off (or moved to another device) during the grace: nothing opens, no row.
    func test_disabled_during_grace_does_not_open() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        var enabled = true
        env.standAsideAfter = { now in
            if now >= t0.addingTimeInterval(45) { enabled = false }
            return nil
        }
        let c = AwayModeCoordinator(env: env, isEnabled: { enabled })
        let outcome = await c.run(for: meeting())
        XCTAssertEqual(outcome, .stoodAside)
        XCTAssertTrue(env.opened.isEmpty)
        XCTAssertTrue(env.missedRows.isEmpty)
        XCTAssertTrue(env.outcomes.isEmpty)
        XCTAssertFalse(c.isWaiting)
        XCTAssertFalse(c.isRunning)
        // Not handled: switched back on, a re-prompt runs again.
        enabled = true
        env.standAsideAfter = { _ in nil }
        let again = await c.run(for: meeting())
        XCTAssertEqual(again, .finished(.attended))
    }

    /// I5: a Mac not enrolled in sync joins at the start, as before the Away device existed: no grace,
    /// no settings rounds, no marker checks.
    func test_not_enrolled_joins_at_start_without_rounds() async {
        let env = FakeAwayEnvironment(states: [muted, muted, .ended])
        env.deviceStatus = .noSync
        var checks = 0
        env.standAsideAfter = { _ in
            checks += 1
            return .attendingElsewhere
        }
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt, [t0])
        XCTAssertEqual(env.syncCount, 0)
        XCTAssertEqual(checks, 0, "no presence check without sync")
    }

    /// An enrolled Mac before the claim runs the grace like the Away device.
    func test_enrolled_unset_still_has_the_grace() async {
        let env = FakeAwayEnvironment(states: [muted, .ended])
        env.deviceStatus = .unset
        let outcome = await coordinator(env).run(for: meeting())
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertEqual(env.openedAt, [t0.addingTimeInterval(AwayModeCoordinator.grace)])
        XCTAssertEqual(env.syncCountAtOpen, [3])
    }

    func test_device_status_names_for_the_log() {
        XCTAssertEqual(AwayDeviceStatus.of(enrolled: false, role: .this), .noSync)
        XCTAssertEqual(AwayDeviceStatus.of(enrolled: true, role: .this), .this)
        XCTAssertEqual(AwayDeviceStatus.of(enrolled: true, role: .unset), .unset)
        XCTAssertEqual(AwayDeviceStatus.of(enrolled: true, role: .other("A")), .other)
        XCTAssertEqual(AwayDeviceStatus.this.rawValue, "yes")
        XCTAssertEqual(AwayDeviceStatus.unset.rawValue, "unset")
        XCTAssertEqual(AwayDeviceStatus.noSync.rawValue, "nosync")
        XCTAssertFalse(AwayDeviceStatus.noSync.usesPresence)
        XCTAssertTrue(AwayDeviceStatus.unset.usesPresence)
    }

    /// C1: the Away join's own Zoom call writes this device's own marker (a lone Mac, or one before the
    /// claim). The run reads the real presence lists and must not stand aside for itself.
    func test_own_join_marking_its_own_meeting_still_attends() async {
        let suite = "AwayModeCoordinatorTests.ownMark"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        let presence = AwaySyncSettings(defaults: defaults)
        let own = "COORD-TEST-OWN"
        defer { SettingsFieldTimestamps.setTimestamp(0, for: AwayPresence.attendingPrefix + own) }
        let m = meeting(minutes: 10)
        let startMs = Int64(m.startDate.timeIntervalSince1970 * 1000)
        func ms(_ d: Date) -> Int64 { Int64(d.timeIntervalSince1970 * 1000) }
        let env = FakeAwayEnvironment(states: [muted])
        let mark = { [unowned env] in
            presence.addMark(AwayMark(title: m.title, startMs: startMs, atMs: ms(env.now)), ownId: own, nowMs: ms(env.now))
        }
        env.onOpen = mark
        env.onCapture = mark
        env.standAsideAfter = { now in presence.standAside(title: m.title, startMs: startMs, ownId: own, nowMs: ms(now)) }
        let outcome = await coordinator(env).run(for: m)
        XCTAssertEqual(outcome, .finished(.attended))
        XCTAssertFalse(AwayPresence.marks(presence.ownMarks).isEmpty, "the own marker was written")
        XCTAssertEqual(env.outcomes, [.init(meetingId: 100, outcome: .attended)])
        XCTAssertTrue(env.discarded.isEmpty)
        XCTAssertEqual(env.endCaptures, 1)
        XCTAssertGreaterThanOrEqual(env.now, m.endDate.addingTimeInterval(AwayModeCoordinator.overrun))
    }

    func test_goes_to_prompt() {
        XCTAssertTrue(AwayRunResult.stoodAside.goesToPrompt)
        XCTAssertTrue(AwayRunResult.stoodAsideFor(.skipped).goesToPrompt)
        XCTAssertFalse(AwayRunResult.notHandled.goesToPrompt)
        XCTAssertFalse(AwayRunResult.finished(.attended).goesToPrompt)
    }
}
