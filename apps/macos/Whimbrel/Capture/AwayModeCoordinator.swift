import Foundation
import os

/// What the Away Mode coordinator needs from the app. A port, so the join logic is
/// tested against a scripted Zoom window and a fake clock.
@MainActor
protocol AwayEnvironment {
    var now: Date { get }
    var isScreenLocked: Bool { get }
    /// Whether macOS lets Whimbrel read other apps' windows (Accessibility). Read live, at join time.
    var isAccessibilityTrusted: Bool { get }
    var isMicInUse: Bool { get }
    var isRecording: Bool { get }
    func open(_ url: URL) -> Bool
    func zoomState() -> ZoomWindowState
    /// Starts capture tagged `away`. The meeting's id, or nil when capture didn't start.
    func startCapture(_ m: QualifyingMeeting) async -> Int64?
    /// Whether the meeting audio of the capture `startCapture` began is recording. An Away capture records the
    /// system audio only (#1302), so a failure there leaves nothing to record.
    func captureAudio() -> AwayCaptureAudio
    /// Ends the capture `startCapture` began (never another recording).
    func endCapture()
    /// The capture `startCapture` began has ended without the coordinator: the user pressed Stop, or a recording
    /// limit (the 4-hour cap) ended it (#1324).
    func captureEnded() -> Bool
    /// The notice wasn't posted (#1303): ends the capture `startCapture` began with no transcription, naming or
    /// summary, and deletes its audio files at once. False when it was no longer that capture to end.
    func endCaptureUnannounced() -> Bool
    /// The notice is up: a part of the capture that ended while it was being posted is transcribed as usual.
    func noticePosted()
    /// Forgets that meeting as "Forget meeting" does (row, files, a tombstone for other devices), waiting for it.
    /// False when it couldn't, or a recording continued into the row since (then it is kept).
    func forgetCapture(meetingId: Int64) async -> Bool
    /// A completed meeting row with trigger `away` and no audio.
    func insertMissedMeeting(_ m: QualifyingMeeting) async -> Int64?
    func setOutcome(meetingId: Int64, outcome: AwayOutcome, at: Date) async
    func recordFollowup(_ req: AwayFollowupRequest) async
    var chat: ZoomChatPosting { get }
    var leaver: ZoomLeaving { get }
    var profileName: String { get }
    func sleep(seconds: Double) async
    /// This device against the Away device choice. Not enrolled in sync: no grace and no presence checks.
    var deviceStatus: AwayDeviceStatus { get }
    /// Forces a settings round (pull). False when it failed (offline, signed out, sync off).
    func syncSettings() async -> Bool
    /// The marker (another device's) or skip already on this device for the meeting. A local read, no network.
    func standAside(_ m: QualifyingMeeting) -> AwayStandAside?
    /// Forgets a capture too short to keep (no missed-meeting row), after `endCapture`. Must not wait for
    /// the delete: true once it is scheduled (if it later can't run, the environment keeps the recording and
    /// marks it left for another device itself); false when it can't be, so the coordinator keeps it.
    func discardCapture(meetingId: Int64) async -> Bool
}

/// The meeting audio of an Away capture, as the coordinator reads it while it waits to post and while it stays.
enum AwayCaptureAudio: Equatable {
    /// Started, no audio has reached the file yet.
    case starting
    /// Recording (or paused by the user, which is still a recording).
    case recording
    /// System audio couldn't start, or stopped and didn't come back. There is no microphone to fall back to.
    case failed

    /// `ours` false: the app already ended or replaced this capture, which is not an audio failure.
    /// `startBegan` is the app's in-flight start flag, which the app clears once the start finishes; after that,
    /// `startFinished` is what says the audio start is behind us (0.9.97 and 0.9.98 read only the flag, so every
    /// Away capture looked never started and left after `audioConfirmTimeout`).
    static func of(ours: Bool, startBegan: Bool, startFinished: Bool, systemActive: Bool, arrived: Bool, degraded: Bool,
                   paused: Bool) -> AwayCaptureAudio {
        guard ours else { return .recording }
        guard startBegan || startFinished else { return .starting }
        if !systemActive { return degraded ? .failed : .starting }
        if arrived || paused { return .recording }
        return .starting
    }
}

/// Which of the app's own end rules an Away capture keeps (#1324). Nobody is there to answer the hourly
/// "Still recording?" check-in, and a quiet stretch (waiting for a speaker) is not the end of the meeting:
/// Away Mode reads Zoom itself and ends at the meeting's end or the scheduled end plus the overrun. The
/// 4-hour cap, the scheduled-end ceiling and the call going away still apply.
enum AwayEndRules {
    static func asksCheckIn(trigger: CoreMeetingTrigger) -> Bool { trigger != .away }
    static func endsOnSilence(trigger: CoreMeetingTrigger) -> Bool { trigger != .away }
}

/// This device against the Away device choice, as the Away log's `device=` names it.
enum AwayDeviceStatus: String {
    /// This device is the chosen Away device.
    case this = "yes"
    /// Enrolled in sync, no device chosen yet: runs until the claim settles.
    case unset
    /// Another device is chosen (Away Mode does not run here).
    case other = "no"
    /// Not enrolled in sync: a lone Mac, as before the Away device existed.
    case noSync = "nosync"

    /// Grace, settings rounds and marker checks: only with sync.
    var usesPresence: Bool { self != .noSync }

    static func of(enrolled: Bool, role: AwayDeviceRole) -> AwayDeviceStatus {
        guard enrolled else { return .noSync }
        switch role {
        case .this: return .this
        case .unset: return .unset
        case .other: return .other
        }
    }
}

/// What an Away run did with a meeting.
enum AwayRunResult: Equatable {
    /// Not Away Mode's meeting (ineligible, or already handled this app run).
    case notHandled
    /// Away Mode is off or the user is present: the meeting goes back to the normal prompt.
    case stoodAside
    /// Another device is attending, or the user skipped it: no meeting row, the normal prompt.
    case stoodAsideFor(AwayStandAside)
    case finished(AwayOutcome)

    /// The meeting goes back to the normal prompt.
    var goesToPrompt: Bool {
        if case .stoodAsideFor = self { return true }
        return self == .stoodAside
    }
}

/// Away Mode: joins a Zoom meeting for the user, muted with the camera off, and records it.
/// Capture starts only once Zoom shows the mic muted and the camera off, so nothing is
/// recorded (and no chat is posted) while the mic might be live. Every failure leaves
/// Zoom and records a missed meeting with a follow-up.
@MainActor
final class AwayModeCoordinator {
    static let pollSeconds = 2.0
    static let appOpenTimeout: TimeInterval = 60
    static let muteConfirmTimeout: TimeInterval = 15
    /// R3: give up on the waiting room this long after the start (or at the end, if sooner).
    static let waitingRoomLimit: TimeInterval = 10 * 60
    static let overrun: TimeInterval = 5 * 60
    /// How long after the start Away waits for a sign the user is attending on another device.
    static let grace: TimeInterval = 90
    /// Forced settings rounds during the grace, after the start.
    static let graceRoundOffsets: [TimeInterval] = [0, 45, 90]
    /// While joining or in the meeting: how often a settings round is forced.
    static let presenceCheckInterval: TimeInterval = 60
    /// A recording left for the user's own device is kept only if at least this long.
    static let minKeptRecording: TimeInterval = 120
    /// How long the meeting audio has to start before the chat notice. Longer than the audio service's own
    /// 5 s no-audio watchdog, so that check decides first.
    static let audioConfirmTimeout: TimeInterval = 10
    static let audioPollSeconds = 0.5
    /// Outcomes only, never the meeting's title (#1290).
    private static let log = Logger(subsystem: Bundle.main.bundleIdentifier ?? "Whimbrel", category: "away-mode")

    private let env: AwayEnvironment
    private let isEnabled: () -> Bool
    /// One join at a time.
    private(set) var isRunning = false
    /// In the grace before a join. A second meeting waits for the grace to decide: missed if it joins.
    private(set) var isWaiting = false
    /// The meeting in the grace. A second run for it meanwhile is not a second meeting.
    private var waitingId: String?
    /// The meeting being joined or recorded, while `isRunning`.
    private var runningId: String?
    /// Meetings waiting for another meeting's grace to decide. Their prompts are still Away Mode's.
    private var queuedIds: Set<String> = []
    /// When the last forced settings round ran.
    private var lastSyncAt: Date?
    /// This Mac's sync status, read once per run (it reads the keychain while sync isn't ready, #1318).
    private var runDeviceStatus: AwayDeviceStatus = .noSync
    /// Meetings already handled this app run. The end detector forgets a calendar event
    /// whose call went away, so the same meeting can be prompted again; it never rejoins.
    private var handled: Set<String> = []

    init(env: AwayEnvironment, isEnabled: @escaping () -> Bool) {
        self.env = env
        self.isEnabled = isEnabled
    }

    /// A calendar (EventKit or Google) Zoom meeting the user didn't organize or decline.
    static func eligible(_ m: QualifyingMeeting) -> Bool {
        m.source != .detected && m.conferenceLink?.provider == .zoom && !m.selfIsOrganizer && m.selfResponse != .declined
    }

    /// Whether Away Mode takes a meeting prompt instead of the alert panel. `joinAvailable`
    /// is false until Zoom can be opened and watched; then the prompt flow is unchanged.
    static func takesPrompt(_ m: QualifyingMeeting, enabled: Bool, joinAvailable: Bool) -> Bool {
        joinAvailable && enabled && eligible(m)
    }

    /// The meeting is in this coordinator's grace or join, or waiting for another meeting's grace,
    /// so its prompt is still Away Mode's.
    func owns(_ id: String) -> Bool { waitingId == id || runningId == id || queuedIds.contains(id) }

    /// The user is already in a call or recording (not this coordinator's own join), so
    /// Whimbrel records as it does without Away Mode.
    var userIsPresent: Bool { !isRunning && !isWaiting && (env.isMicInUse || env.isRecording) }

    static func chatMessage(profileName: String) -> String {
        let name = profileName.trimmingCharacters(in: .whitespacesAndNewlines)
        return name.isEmpty
            ? "I can't make it live. My Whimbrel notes app is capturing this meeting so I can catch up."
            : "\(name) can't make it live. Their Whimbrel notes app is capturing this meeting so they can catch up."
    }

    func run(for m: QualifyingMeeting) async -> AwayRunResult {
        guard Self.eligible(m), !handled.contains(m.id), !owns(m.id) else { return .notHandled }
        guard isEnabled() else { return .stoodAside }
        // Another meeting is in its grace: wait for it to decide. If it joins, this one is missed (below);
        // if it stands aside, this one goes on with its own checks and grace.
        if isWaiting, !isRunning {
            queuedIds.insert(m.id)
            while isWaiting, !isRunning {
                await env.sleep(seconds: Self.pollSeconds)
            }
            queuedIds.remove(m.id)
            guard isEnabled() else { return .stoodAside }
        }
        // Checked before standing aside: the active run's own capture holds the mic and a recording.
        if isRunning || isWaiting {
            handled.insert(m.id)
            return .finished(await missed(m, .missedOverlap))
        }
        if userIsPresent { return .stoodAside }
        // No stand-aside marks the meeting handled: a re-prompt runs again. Only a join (or a missed row) does.
        isWaiting = true
        waitingId = m.id
        runDeviceStatus = env.deviceStatus
        // Not enrolled in sync: no other device to wait for, so it joins at the start as before.
        let early: AwayRunResult?
        if runDeviceStatus.usesPresence {
            early = await grace(m)
        } else {
            Self.log.notice("away device=\(AwayDeviceStatus.noSync.rawValue, privacy: .public) rounds=0/0 match=none")
            early = nil
        }
        waitingId = nil
        if let early {
            isWaiting = false
            return early
        }
        // Switched off, or no longer this device's to run, during the grace: nothing opened, the normal prompt.
        guard isEnabled() else {
            isWaiting = false
            Self.log.notice("away stood aside: off after the grace")
            return .stoodAside
        }
        // Busy throughout: running is set before waiting clears.
        isRunning = true
        runningId = m.id
        isWaiting = false
        handled.insert(m.id)
        switch await join(m) {
        case .finished(let outcome): return .finished(outcome)
        case .stoodAside(let reason):
            // Nothing joined or recorded: a re-prompt runs again.
            handled.remove(m.id)
            return .stoodAsideFor(reason)
        }
    }

    /// The grace: settings rounds at each offset after the start, each followed by a marker
    /// and skip check. Nil when nothing matched and Away should join. A run that starts late
    /// does a passed offset's round at once, and only the last one passed.
    private func grace(_ m: QualifyingMeeting) async -> AwayRunResult? {
        let offsets = Self.graceRoundOffsets
        let device = runDeviceStatus.rawValue
        var rounds = 0
        var ok = 0
        for (i, offset) in offsets.enumerated() {
            if i + 1 < offsets.count, env.now >= m.startDate.addingTimeInterval(offsets[i + 1]) { continue }
            let at = m.startDate.addingTimeInterval(offset)
            while env.now < at {
                // `userIsPresent` is false while waiting; this run has no capture yet, so read the Mac directly.
                if env.isMicInUse || env.isRecording {
                    Self.log.notice("away device=\(device, privacy: .public) rounds=\(ok, privacy: .public)/\(rounds, privacy: .public) match=none present=yes")
                    return .stoodAside
                }
                await env.sleep(seconds: min(Self.pollSeconds, at.timeIntervalSince(env.now)))
            }
            rounds += 1
            if await forceSync() { ok += 1 }
            if let reason = env.standAside(m) {
                Self.log.notice("away device=\(device, privacy: .public) rounds=\(ok, privacy: .public)/\(rounds, privacy: .public) match=\(Self.matchName(reason), privacy: .public)")
                return .stoodAsideFor(reason)
            }
        }
        Self.log.notice("away device=\(device, privacy: .public) rounds=\(ok, privacy: .public)/\(rounds, privacy: .public) match=none")
        return nil
    }

    private func forceSync() async -> Bool {
        lastSyncAt = env.now
        return await env.syncSettings()
    }

    /// A settings round when `presenceCheckInterval` has passed since the last one. Whether one ran.
    @discardableResult
    private func syncIfDue() async -> Bool {
        guard runDeviceStatus.usesPresence else { return false }
        if let lastSyncAt, env.now.timeIntervalSince(lastSyncAt) < Self.presenceCheckInterval { return false }
        _ = await forceSync()
        return true
    }

    private static func matchName(_ reason: AwayStandAside) -> String {
        switch reason {
        case .attendingElsewhere: "attending"
        case .skipped: "skipped"
        }
    }

    private enum JoinResult {
        case finished(AwayOutcome)
        /// A marker or skip arrived before capture: nothing recorded, posted or inserted.
        case stoodAside(AwayStandAside)
    }

    private func join(_ m: QualifyingMeeting) async -> JoinResult {
        defer {
            isRunning = false
            runningId = nil
        }

        if env.isScreenLocked { return .finished(await missed(m, .screenLocked)) }
        // Without Accessibility the reader sees no Zoom window, so a join would end as "Zoom didn't open".
        // Nothing is opened: the meeting is missed for the real reason.
        guard env.isAccessibilityTrusted else {
            Self.log.notice("gave up: outcome=\(AwayOutcome.accessibilityNeeded.rawValue, privacy: .public) leave=none")
            return .finished(await missed(m, .accessibilityNeeded))
        }
        // Nothing opened: there is no meeting to leave.
        guard let link = m.conferenceLink?.url, let url = ZoomJoinURL.make(from: link), env.open(url) else {
            return .finished(await missed(m, .appFailed))
        }

        // Join: wait for Zoom to show the meeting with the mic muted and the camera off.
        let openedAt = env.now
        let waitingRoomDeadline = min(m.startDate.addingTimeInterval(Self.waitingRoomLimit), m.endDate)
        var joinedAt: Date?
        while true {
            await syncIfDue()
            let state = env.zoomState()
            // Checked before capture can start, so a marker on the confirming poll records nothing.
            if runDeviceStatus.usesPresence, let reason = env.standAside(m) {
                // Never press Leave before Zoom shows the meeting; once it has, always leave. Zoom may still be
                // launching the join already opened: watch until it shows the meeting (then leave) or the open times out.
                var leave = "none"
                if state == .notOpen && joinedAt == nil {
                    while env.now.timeIntervalSince(openedAt) < Self.appOpenTimeout {
                        await env.sleep(seconds: Self.pollSeconds)
                        if env.zoomState() != .notOpen {
                            leave = await env.leaver.leave() ? "ok" : "failed"
                            break
                        }
                    }
                } else {
                    leave = await env.leaver.leave() ? "ok" : "failed"
                }
                Self.log.notice("away stood aside while joining: match=\(Self.matchName(reason), privacy: .public) leave=\(leave, privacy: .public)")
                return .stoodAside(reason)
            }
            if state == .inMeeting(micMuted: true, videoOff: true) { break }
            if case .inMeeting = state {
                joinedAt = joinedAt ?? env.now
            } else if let failure = joinFailure(state, openedAt: openedAt, waitingRoomDeadline: waitingRoomDeadline) {
                // Zoom never showed the meeting: never press Leave on it. Once it has, always leave.
                return .finished(state == .notOpen && joinedAt == nil ? await missed(m, failure) : await leaveAndMiss(m, failure))
            }
            if let joinedAt, env.now.timeIntervalSince(joinedAt) >= Self.muteConfirmTimeout {
                return .finished(await leaveAndMiss(m, Self.unconfirmed(state)))
            }
            await env.sleep(seconds: Self.pollSeconds)
        }

        // Muted and camera off confirmed: only now record, then disclose in the chat.
        Self.log.notice("joined: mic muted and camera off confirmed, starting capture")
        guard let meetingId = await env.startCapture(m) else { return .finished(await leaveAndMiss(m, .appFailed)) }
        // The notice says Whimbrel is capturing: post it only once the meeting audio really is.
        guard await audioConfirmed() else { return .finished(await discardUnannounced(m, meetingId: meetingId, outcome: .audioFailed)) }
        let captureStartedAt = env.now
        // Nobody in the meeting was told: stop, delete what was recorded, and leave (#1303).
        guard await env.chat.post(Self.chatMessage(profileName: env.profileName)) else {
            return .finished(await noticeNotPosted(m, meetingId: meetingId))
        }
        env.noticePosted()
        let outcome = AwayOutcome.attended
        await env.setOutcome(meetingId: meetingId, outcome: outcome, at: env.now)

        // Stay until the meeting ends, the user is removed, or the scheduled end has passed.
        let leaveBy = m.endDate.addingTimeInterval(Self.overrun)
        while true {
            let state = env.zoomState()
            if state == .removed {
                env.endCapture()
                await env.setOutcome(meetingId: meetingId, outcome: .removed, at: env.now)
                await followup(m, meetingId: meetingId)
                return .finished(.removed)
            }
            if state == .ended { break }
            // Nothing is recording any more: stay no longer (#1324).
            if env.captureEnded() { return .finished(await recordingEndedEarly(m, meetingId: meetingId, state: state)) }
            if env.captureAudio() == .failed { return .finished(await audioFailed(m, meetingId: meetingId)) }
            // The user joined on another device (or skipped): leave, and keep the recording only if long enough.
            if await syncIfDue() {
                if let reason = env.standAside(m) {
                    let left = await env.leaver.leave()
                    env.endCapture()
                    // Marked left for another device first, so a recording the delete never reaches (a quit during
                    // its wait) keeps the right label. Too short: then forgotten (the delete may finish later).
                    await env.setOutcome(meetingId: meetingId, outcome: .userJoinedElsewhere, at: env.now)
                    let long = env.now.timeIntervalSince(captureStartedAt) >= Self.minKeptRecording
                    var discarded = false
                    if !long { discarded = await env.discardCapture(meetingId: meetingId) }
                    Self.log.notice("away left for another device: match=\(Self.matchName(reason), privacy: .public) recording=\(discarded ? "discarded" : "kept", privacy: .public) leave=\(left ? "ok" : "failed", privacy: .public)")
                    return .finished(.userJoinedElsewhere)
                }
            }
            if env.now >= leaveBy {
                // Still muted means nobody took over; an unmuted user stays in their meeting.
                if case .inMeeting(micMuted: true, _) = state {
                    let left = await env.leaver.leave()
                    Self.log.notice("away left at the scheduled end: leave=\(left ? "ok" : "failed", privacy: .public)")
                }
                break
            }
            await env.sleep(seconds: Self.pollSeconds)
        }
        env.endCapture()
        return .finished(outcome)
    }

    private func joinFailure(_ state: ZoomWindowState, openedAt: Date, waitingRoomDeadline: Date) -> AwayOutcome? {
        switch state {
        case .notOpen: return env.now.timeIntervalSince(openedAt) >= Self.appOpenTimeout ? .appFailed : nil
        case .waitingRoom: return env.now >= waitingRoomDeadline ? .waitingRoom : nil
        case .passcodePrompt: return .passcodeRequired
        case .signInRequired: return .signInRequired
        case .removed: return .removed
        // Ended before Whimbrel got in: no outcome fits better.
        case .ended: return .appFailed
        case .inMeeting: return nil
        }
    }

    /// Which check failed when the mic and camera were not both confirmed off in time. Unknown or both: the
    /// general outcome. Only the name changes: Away Mode leaves in every one of these cases.
    static func unconfirmed(_ state: ZoomWindowState) -> AwayOutcome {
        switch state {
        case .inMeeting(micMuted: true, videoOff: false): .cameraOn
        case .inMeeting(micMuted: false, videoOff: true): .micNotMuted
        default: .notMuted
        }
    }

    /// Waits for the meeting audio to start. False when it failed or didn't start in time.
    private func audioConfirmed() async -> Bool {
        let deadline = env.now.addingTimeInterval(Self.audioConfirmTimeout)
        while true {
            switch env.captureAudio() {
            case .recording: return true
            case .failed: return false
            case .starting: if env.now >= deadline { return false }
            }
            await env.sleep(seconds: Self.audioPollSeconds)
        }
    }

    /// The recording stops before any transcript and its audio goes at once; then the row is forgotten and a
    /// missed-meeting row with no audio takes its place. If the forget fails, the row stays with the outcome.
    private func noticeNotPosted(_ m: QualifyingMeeting, meetingId: Int64) async -> AwayOutcome {
        await discardUnannounced(m, meetingId: meetingId, outcome: .chatNotPostedLeft)
    }

    /// Gave up before the chat notice went up (it failed, or the meeting audio never started): nobody in the
    /// meeting was told, so nothing recorded is kept or transcribed (#1303, Mike 2026-12-18). Stop, leave,
    /// forget the capture, and leave a missed-meeting row with the outcome.
    private func discardUnannounced(_ m: QualifyingMeeting, meetingId: Int64, outcome: AwayOutcome) async -> AwayOutcome {
        let stopped = env.endCaptureUnannounced()
        let left = await env.leaver.leave()
        let forgotten = await env.forgetCapture(meetingId: meetingId)
        Self.log.notice("gave up: outcome=\(outcome.rawValue, privacy: .public) stop=\(stopped ? "discarded" : "not ours", privacy: .public) leave=\(left ? "ok" : "failed", privacy: .public) recording=\(forgotten ? "forgotten" : "kept", privacy: .public)")
        guard forgotten else {
            await env.setOutcome(meetingId: meetingId, outcome: outcome, at: env.now)
            await followup(m, meetingId: meetingId)
            return outcome
        }
        return await missed(m, outcome)
    }
    /// The meeting audio stopped after the notice went up: stop, leave, and mark this capture's own row (it keeps
    /// the audio recorded before the failure). Never falls back to the microphone.
    private func audioFailed(_ m: QualifyingMeeting, meetingId: Int64) async -> AwayOutcome {
        env.endCapture()
        let left = await env.leaver.leave()
        Self.log.notice("gave up: outcome=\(AwayOutcome.audioFailed.rawValue, privacy: .public) leave=\(left ? "ok" : "failed", privacy: .public)")
        await env.setOutcome(meetingId: meetingId, outcome: .audioFailed, at: env.now)
        await followup(m, meetingId: meetingId)
        return .audioFailed
    }

    /// The recording stopped while Whimbrel was still in the meeting. Leave unless the user took over (unmuted),
    /// as at the scheduled end, and mark the capture's own row. What was recorded is kept and transcribed.
    private func recordingEndedEarly(_ m: QualifyingMeeting, meetingId: Int64, state: ZoomWindowState) async -> AwayOutcome {
        let outcome = AwayOutcome.recordingEndedEarly
        var leave = "none"
        if case .inMeeting(micMuted: true, _) = state { leave = await env.leaver.leave() ? "ok" : "failed" }
        // Releases the notice hold; the recording itself is already over.
        env.endCapture()
        Self.log.notice("gave up: outcome=\(outcome.rawValue, privacy: .public) leave=\(leave, privacy: .public)")
        await env.setOutcome(meetingId: meetingId, outcome: outcome, at: env.now)
        await followup(m, meetingId: meetingId)
        return outcome
    }

    private func leaveAndMiss(_ m: QualifyingMeeting, _ outcome: AwayOutcome) async -> AwayOutcome {
        let left = await env.leaver.leave()
        Self.log.notice("gave up: outcome=\(outcome.rawValue, privacy: .public) leave=\(left ? "ok" : "failed", privacy: .public)")
        return await missed(m, outcome)
    }

    private func missed(_ m: QualifyingMeeting, _ outcome: AwayOutcome) async -> AwayOutcome {
        guard let id = await env.insertMissedMeeting(m) else { return outcome }
        await env.setOutcome(meetingId: id, outcome: outcome, at: env.now)
        await followup(m, meetingId: id)
        return outcome
    }

    private func followup(_ m: QualifyingMeeting, meetingId: Int64) async {
        await env.recordFollowup(AwayFollowupRequest(
            meetingId: meetingId,
            meetingTitle: m.title,
            meetingStartUnixMs: Int64(m.startDate.timeIntervalSince1970 * 1000),
            organizerEmail: m.organizerEmail,
            organizerName: m.organizerName,
            selfIsOrganizer: m.selfIsOrganizer,
            profileName: env.profileName,
            nowUnixMs: Int64(env.now.timeIntervalSince1970 * 1000)
        ))
    }
}
