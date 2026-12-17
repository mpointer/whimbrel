import AppKit
import SwiftUI
import WhimbrelUI

/// A floating panel for the redesigned small windows. It never takes focus when it appears (it is shown with
/// `orderFrontRegardless`, as today), but it can take the keyboard once the person clicks it, so Return then activates the
/// main action and Escape runs `onCancel`.
final class RedesignFloatingPanel: NSPanel {
    var onCancel: (() -> Void)?

    override var canBecomeKey: Bool { true }
    override var canBecomeMain: Bool { false }

    /// Sizes the panel to its content (see `PanelSizer`).
    var sizer: PanelSizer?

    /// Escape.
    override func cancelOperation(_ sender: Any?) { onCancel?() }

    /// Keeps the top right corner fixed as the content grows (a button appears) or shrinks.
    override func setContentSize(_ size: NSSize) {
        let top = frame.maxY
        let right = frame.maxX
        super.setContentSize(size)
        setFrameTopLeftPoint(NSPoint(x: right - frame.width, y: top))
    }

    /// The panel the meeting alert and the check-in share: transparent, floating, on every Space and over full screen apps.
    static func make(content: NSViewController, sizer: PanelSizer) -> RedesignFloatingPanel {
        let panel = RedesignFloatingPanel(
            contentRect: NSRect(x: 0, y: 0, width: 440, height: 160),
            styleMask: [.nonactivatingPanel, .borderless], backing: .buffered, defer: false)
        panel.isOpaque = false
        panel.backgroundColor = .clear
        panel.hasShadow = false   // the card draws its own
        panel.level = .floating
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .ignoresCycle]
        panel.hidesOnDeactivate = false
        panel.isReleasedWhenClosed = false
        sizer.install(content, in: panel)
        panel.sizer = sizer
        return panel
    }

    /// Sizes the panel to its content and puts its top right corner `margin` points in from the corner of the main screen.
    func placeTopRight(margin: CGFloat) {
        contentView?.layoutSubtreeIfNeeded()
        sizer?.apply()
        guard let area = NSScreen.main?.visibleFrame else { return }
        setFrameTopLeftPoint(NSPoint(x: area.maxX - frame.width - margin, y: area.maxY - margin))
    }
}

/// Sizes a floating panel to its SwiftUI content.
///
/// The small windows (in-meeting window, meeting alert, recording check-in, hotkey panel) used SwiftUI's own window
/// sizing (`NSHostingController.sizingOptions = [.preferredContentSize]`). That resizes the window from inside the
/// window's layout pass. When the frame AppKit settled on was not exactly the one SwiftUI asked for, each asked again
/// from inside the other's layout until the main thread's stack overflowed: `NSHostingView.windowDidLayout` →
/// `updateAnimatedWindowSize` → `setFrame` → layout, thousands of levels deep. That was the crash on starting a recording
/// in 0.9.87 (and once in 0.9.82), on a Mac with several displays.
///
/// Here SwiftUI never resizes the window. The content reports its natural size (`reportsPanelSize(to:)`), and the size
/// is applied on the next turn of the run loop, rounded up to whole points, and only when it differs from the window's
/// by a point or more. Resizing the window cannot re-enter layout, whatever the number, scale or arrangement of displays.
@MainActor
final class PanelSizer {
    weak var window: NSWindow?
    /// The SwiftUI host, kept here because the window holds only its view (see `install`).
    private var host: NSViewController?
    /// The content's natural size, rounded up to whole points; nil until SwiftUI first lays it out.
    private(set) var size: CGSize?
    private var scheduled = false

    /// From SwiftUI: the content's natural size. Applied on the next turn of the run loop, never inside layout.
    func report(_ new: CGSize) {
        guard let rounded = Self.wholePoints(new) else { return }
        size = rounded
        guard !scheduled else { return }
        scheduled = true
        DispatchQueue.main.async { [weak self] in
            guard let self else { return }
            self.scheduled = false
            self.apply()
        }
    }

    /// Sizes the window to the last reported size. Call only outside a layout pass, such as when the panel is shown.
    func apply() {
        guard let window, let size else { return }
        let current = window.contentRect(forFrameRect: window.frame).size
        guard Self.differs(size, current) else { return }
        window.setContentSize(size)
    }

    /// Puts `host`'s view in `window` inside a plain container view, never as the window's content view or content
    /// view controller. SwiftUI resizes a window whose content view is its hosting view, from inside layout
    /// (`NSHostingView.updateAnimatedWindowSize`), even with `sizingOptions = []`: that is the call that recursed. In a
    /// container, SwiftUI only lays out inside the frame it is given, and this sizer alone sizes the window.
    func install(_ host: NSViewController, in window: NSWindow) {
        self.host = host
        self.window = window
        let container = NSView(frame: window.contentRect(forFrameRect: window.frame))
        host.view.frame = container.bounds
        host.view.autoresizingMask = [.width, .height]
        container.addSubview(host.view)
        window.contentView = container
    }

    nonisolated static func wholePoints(_ s: CGSize) -> CGSize? {
        guard s.width.isFinite, s.height.isFinite, s.width > 0, s.height > 0 else { return nil }
        return CGSize(width: s.width.rounded(.up), height: s.height.rounded(.up))
    }

    nonisolated static func differs(_ a: CGSize, _ b: CGSize) -> Bool {
        abs(a.width - b.width) >= 1 || abs(a.height - b.height) >= 1
    }
}

extension View {
    /// Reports this view's natural size to `sizer`, which sizes the panel. Its host has `sizingOptions = []` and is
    /// put in the window with `PanelSizer.install`, so SwiftUI does not size the window itself.
    func reportsPanelSize(to sizer: PanelSizer) -> some View {
        fixedSize()
            .background(GeometryReader { proxy in
                Color.clear
                    .onAppear { sizer.report(proxy.size) }
                    .onChange(of: proxy.size) { _, size in sizer.report(size) }
            })
    }
}

/// The words and buttons of the meeting alert and the check-in window, as `WAlertPanelModel`s. Pure.
enum AlertPanelAdapter {
    // MARK: Meeting detected, meeting starting soon, recording as a new meeting

    struct MeetingInput: Equatable {
        var title: String
        /// A meeting found by the call detector, not one on the calendar.
        var isDetected: Bool
        /// Set when the panel reports a split: the earlier meeting's title.
        var earlierTitle: String?
        /// Nil means no countdown (auto-start is off).
        var secondsRemaining: Int?
        var hasBrief: Bool
        /// The provider's name when the meeting has a link that can be joined.
        var joinProvider: String?
        /// The Away Mode skip item's label (the skip or its undo). Nil hides it.
        var awaySkipTitle: String? = nil
    }

    struct MeetingCallbacks {
        var accept: () -> Void
        var acceptAndOpen: () -> Void
        var dismiss: () -> Void
        var openBrief: () -> Void
        var join: () -> Void
        var toggleAwaySkip: () -> Void = {}
    }

    static func meetingTitle(_ input: MeetingInput) -> String {
        if input.earlierTitle != nil { return String(localized: "Recording as a New Meeting") }
        return input.isDetected ? String(localized: "Meeting Detected") : String(localized: "Meeting Starting Soon")
    }

    static func meeting(_ input: MeetingInput, _ cb: MeetingCallbacks) -> WAlertPanelModel {
        var lines: [String] = []
        if let earlier = input.earlierTitle {
            lines.append(String(localized: "Ended “\(earlier)” and saved it separately."))
        }
        // While the countdown runs the way out is one control, in the place of Dismiss. It does what Dismiss does (see
        // `MeetingTriggerService.dismissPrompt`): the alert closes and nothing starts, and Whimbrel does not offer this meeting
        // again, so the label says that and is not a bare "Cancel".
        let countdown = input.secondsRemaining.map {
            WAlertCountdown(text: String(localized: "Recording starts in \($0) s", comment: "Countdown on the meeting alert when auto-start is on. The placeholder is the seconds left."))
        }
        var others: [WAlertAction] = []
        if input.hasBrief { others.append(WAlertAction(id: "brief", title: String(localized: "Open brief"), run: cb.openBrief)) }
        if let provider = input.joinProvider {
            others.append(WAlertAction(id: "join", title: String(localized: "Join"), spokenName: String(localized: "Join on \(provider)"), run: cb.join))
        }
        if let title = input.awaySkipTitle {
            // Like Join, it leaves the alert open: the label turns to its undo.
            others.append(WAlertAction(id: "away-skip", title: title, run: cb.toggleAwaySkip))
        }
        if input.secondsRemaining != nil {
            others.append(WAlertAction(
                id: "dismiss", title: String(localized: "Don\u{2019}t record", comment: "Button on the meeting alert while the auto-start countdown runs. It stops the countdown and closes the alert, and Whimbrel does not offer to record this meeting again."),
                spokenName: String(localized: "Cancel the countdown and don\u{2019}t record this meeting", comment: "Spoken name of the Don\u{2019}t record button on the meeting alert."),
                help: String(localized: "Stops the countdown. Whimbrel will not ask about this meeting again.", comment: "Tooltip of the Don\u{2019}t record button on the meeting alert."),
                run: cb.dismiss))
        } else {
            others.append(WAlertAction(id: "dismiss", title: String(localized: "Dismiss"), run: cb.dismiss))
        }
        let main: WAlertAction
        let alternate: WAlertAction?
        if input.earlierTitle != nil {
            // Not a Return default: it joins two recordings and deletes the split-off meeting (`AppState.keepTogether`).
            main = WAlertAction(
                id: "keep-together", title: String(localized: "Keep together"), help: String(localized: "Undo the split: record this as part of the earlier meeting"), run: cb.accept)
            alternate = nil
        } else {
            // Not a Return default: it starts a recording, so it runs on Return only while it has focus.
            main = WAlertAction(id: "start", title: String(localized: "Start Recording"), run: cb.accept)
            alternate = WAlertAction(id: "start-and-open", title: String(localized: "Start Recording & Open Whimbrel"), run: cb.acceptAndOpen)
        }
        return WAlertPanelModel(
            title: meetingTitle(input), subject: input.title, lines: lines, countdown: countdown, main: main, alternate: alternate, others: others)
    }

    // MARK: Still recording, still in a meeting, still paused

    enum CheckInKind: Equatable { case recording, stillInMeeting, paused }

    struct CheckInCallbacks {
        var keep: () -> Void
        var stop: () -> Void
        var resume: () -> Void
    }

    /// The hourly check-in asks because the recording has run a long time, and says only that. "Still in a meeting?" asks
    /// because no speech arrived for `StillInMeeting.quietSeconds`. A paused recording is never stopped by the app, so its
    /// line says what is true while it is paused.
    static func checkIn(kind: CheckInKind, secondsRemaining: Int?, quietMinutes: Int = StillInMeeting.quietSeconds / 60, _ cb: CheckInCallbacks) -> WAlertPanelModel? {
        switch kind {
        case .paused:
            return WAlertPanelModel(
                title: String(localized: "This recording is still paused.", comment: "Reminder shown when a recording has stayed paused for a while."),
                // Only audio stops: memory keeps running while a recording is paused, so the line says audio.
                lines: [String(localized: "No audio is recorded while it is paused.", comment: "Line on the paused-recording reminder window. Only the recording of audio stops while it is paused; work memory is not affected.")],
                // Not a Return default: Resume restarts the recording, so it runs on Return only while it has focus.
                main: WAlertAction(id: "resume", title: String(localized: "Resume", comment: "Button on the recording bar that resumes a paused recording."), run: cb.resume),
                others: [WAlertAction(id: "stop", title: String(localized: "Stop"), run: cb.stop)])
        case .recording, .stillInMeeting:
            guard let seconds = secondsRemaining else { return nil }
            let asksMeeting = kind == .stillInMeeting
            let reason = asksMeeting
                ? String(localized: "No one has spoken for \(quietMinutes) minutes.", comment: "Line on the Still in a meeting window: why Whimbrel asks. The placeholder is the number of minutes without speech, currently 15.")
                : String(localized: "This recording has been running for a while.", comment: "Line on the hourly check-in window: why Whimbrel asks. It asks because of how long the recording has run, not because of silence.")
            return WAlertPanelModel(
                title: asksMeeting ? String(localized: "Still in a meeting?") : String(localized: "Still recording?"),
                lines: [reason],
                countdown: WAlertCountdown(text: String(localized: "Stopping in \(WRecordingText.clock(seconds: seconds))")),
                // The one Return default: keeping the recording is safe to run by accident.
                main: WAlertAction(id: "keep", title: String(localized: "Keep recording"), isSafeDefault: true, run: cb.keep),
                others: [WAlertAction(id: "stop", title: asksMeeting ? String(localized: "Stop") : String(localized: "Stop now"), run: cb.stop)])
        }
    }
}

/// The meeting alert: the panel state and the actions of `MeetingAlertPanelController`.
struct MeetingAlertRedesignView: View {
    @ObservedObject var controller: MeetingAlertPanelController

    var body: some View {
        if let meeting = controller.meeting {
            let input = AlertPanelAdapter.MeetingInput(
                title: meeting.title, isDetected: meeting.source == .detected, earlierTitle: controller.earlierTitle,
                secondsRemaining: controller.secondsRemaining, hasBrief: controller.prepKey != nil,
                joinProvider: controller.joinTarget?.provider.displayName,
                awaySkipTitle: controller.awaySkipped.map { AwayDevice.skipTitle(skipped: $0) })
            WAlertPanel(
                model: AlertPanelAdapter.meeting(input, AlertPanelAdapter.MeetingCallbacks(
                    accept: { controller.acceptTapped() }, acceptAndOpen: { controller.acceptAndOpenTimelineTapped() },
                    dismiss: { controller.dismissTapped() }, openBrief: { controller.openPrepTapped() }, join: { controller.joinTapped() },
                    toggleAwaySkip: { controller.awaySkipTapped() })),
                width: 440, mark: Image(nsImage: NSApp.applicationIconImage), subjectIcon: Self.appIcon(for: meeting))
                // Room for the card's shadow inside the panel.
                .padding(14)
                .redesignThemed()
        }
    }

    /// The running app's real icon for a detected meeting. A calendar meeting has no running app, so it shows none here;
    /// the header already carries Whimbrel's own mark. The lookup asks Launch Services and reads the icon from disk, so it is
    /// done once per app, not on every countdown tick.
    private static func appIcon(for meeting: QualifyingMeeting) -> Image? {
        guard let bundleID = meeting.appBundleID else { return nil }
        return AppIconCache.shared.icon(forBundleID: bundleID)
    }
}

/// Icons by bundle id, kept for the run. A missing app is remembered too.
@MainActor
final class AppIconCache {
    static let shared = AppIconCache()
    private var icons: [String: Image?] = [:]
    /// How many times the system was asked, for the test.
    private(set) var lookups = 0

    func icon(forBundleID bundleID: String, lookup: (String) -> NSImage? = AppIconCache.systemIcon) -> Image? {
        if let known = icons[bundleID] { return known }
        lookups += 1
        let image = lookup(bundleID).map { Image(nsImage: $0) }
        icons[bundleID] = .some(image)
        return image
    }

    nonisolated static func systemIcon(_ bundleID: String) -> NSImage? {
        guard let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleID) else { return nil }
        return NSWorkspace.shared.icon(forFile: url.path)
    }
}

/// The recording check-in.
struct RecordingCheckInRedesignView: View {
    @ObservedObject var controller: RecordingCheckInPanelController

    var body: some View {
        let kind: AlertPanelAdapter.CheckInKind = controller.isPausedPrompt ? .paused : (controller.asksStillInMeeting ? .stillInMeeting : .recording)
        if let model = AlertPanelAdapter.checkIn(
            kind: kind, secondsRemaining: controller.secondsRemaining,
            AlertPanelAdapter.CheckInCallbacks(
                keep: { controller.keepTapped() }, stop: { controller.stopTapped() }, resume: { controller.resumeTapped() })) {
            WAlertPanel(model: model, width: 380, mark: Image(nsImage: NSApp.applicationIconImage))
                .padding(14)
                .redesignThemed()
        }
    }
}
