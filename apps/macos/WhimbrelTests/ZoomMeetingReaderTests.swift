import CoreGraphics
import XCTest
@testable import Whimbrel

/// The reader against real Zoom windows recorded on 2026-11-06 (names replaced with Person A/B/C).
final class ZoomMeetingReaderTests: XCTestCase {
    private func fixture(_ name: String) throws -> [AXNodeSnapshot] {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
            .appendingPathComponent("Fixtures/ZoomAX/\(name).json")
        return try JSONDecoder().decode([AXNodeSnapshot].self, from: Data(contentsOf: url))
    }

    func test_waiting_room() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("waiting-room")), .waitingRoom)
    }

    func test_passcode_prompt() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("passcode-prompt")), .passcodePrompt)
    }

    func test_in_meeting_muted_video_off() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("in-meeting-muted-video-off")), .inMeeting(micMuted: true, videoOff: true))
    }

    func test_in_meeting_unmuted() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("in-meeting-unmuted")), .inMeeting(micMuted: false, videoOff: true))
    }

    func test_chat_panel_open_is_still_in_meeting() throws {
        guard case .inMeeting = ZoomMeetingReader.state(from: try fixture("chat-panel-open")) else { return XCTFail("chat panel open is in a meeting") }
    }

    func test_removed() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("removed-by-host")), .removed)
    }

    func test_ended() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("meeting-ended")), .ended)
    }

    func test_no_zoom_windows_is_not_open() {
        XCTAssertEqual(ZoomMeetingReader.state(from: []), .notOpen)
    }

    /// An unreadable mic must never read as muted: Away Mode then leaves.
    func test_unknown_mic_reads_as_not_muted() {
        let window = AXNodeSnapshot(role: "AXWindow", subrole: nil, title: "Zoom Meeting", value: nil, description: nil, identifier: nil, children: [])
        XCTAssertEqual(ZoomMeetingReader.state(from: [window]), .inMeeting(micMuted: false, videoOff: false))
    }


    // MARK: - Log lines (#1290)

    // Zoom 7.2.5, recorded 2026-12-11 with the Participants panel closed and the mouse idle (#1289): the
    // toolbar is in the tree, named by identifier, and the mic says "Unmute my audio". Texts other than
    // Zoom's own were replaced with "<text>". The recorder was the host, so Leave reads "End".
    func test_zoom7_toolbar_muted_video_off() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("zoom7-toolbar-muted-video-off-host")),
                       .inMeeting(micMuted: true, videoOff: true))
    }

    // The same meeting with the mic and camera on: "Mute my audio", "Stop video".
    func test_zoom7_toolbar_mic_on_video_on() throws {
        XCTAssertEqual(ZoomMeetingReader.state(from: try fixture("zoom7-toolbar-mic-on-video-on-host")),
                       .inMeeting(micMuted: false, videoOff: false))
    }

    func test_zoom7_observation_names_the_toolbar_buttons() throws {
        let line = ZoomMeetingReader.observation(from: try fixture("zoom7-toolbar-muted-video-off-host"))
        XCTAssertTrue(line.contains("audio=Unmute my audio video=Start video leave=End"), line)
        XCTAssertFalse(line.contains("<text>"), line)
    }

    func test_toolbar_mic_label() {
        for label in ["Unmute my audio", "Unmute", "unmute me", "Join audio", "Join Audio"] {
            XCTAssertTrue(ZoomMeetingReader.micIsOff(toolbarLabel: label), label)
        }
        // Live, or a label this doesn't know: Away Mode leaves rather than stay with the mic possibly on.
        for label in ["Mute my audio", "Mute", "", "Audio"] {
            XCTAssertFalse(ZoomMeetingReader.micIsOff(toolbarLabel: label), label)
        }
    }

    func test_toolbar_mic_live_reads_not_muted() {
        let button = AXNodeSnapshot(role: "AXButton", description: "Mute my audio", identifier: "audio", children: [])
        let window = AXNodeSnapshot(role: "AXWindow", title: "Zoom Meeting", children: [button])
        XCTAssertEqual(ZoomMeetingReader.state(from: [window]), .inMeeting(micMuted: false, videoOff: false))
    }

    func test_observation_names_the_controls_it_matched() throws {
        let line = ZoomMeetingReader.observation(from: try fixture("in-meeting-muted-video-off"))
        XCTAssertTrue(line.hasPrefix("state=inMeeting(micMuted: true, videoOff: true)"), line)
        XCTAssertTrue(line.contains("controls=[Start video, Unmute, Unmute me]"), line)
        XCTAssertFalse(line.contains("buttons=0"), line)
    }

    func test_observation_never_carries_names_or_titles() throws {
        for name in ["in-meeting-muted-video-off", "in-meeting-unmuted", "chat-panel-open", "waiting-room"] {
            let line = ZoomMeetingReader.observation(from: try fixture(name))
            XCTAssertFalse(line.contains("Person"), "\(name): \(line)")
            XCTAssertFalse(line.lowercased().contains("zoom meeting"), "\(name): \(line)")
        }
    }

    // MARK: - Chat (#1450)

    private func nodes(_ windows: [AXNodeSnapshot]) -> [AXNodeSnapshot] { windows.flatMap { [$0] + nodes($0.children) } }

    private func openChatButtons(_ name: String) throws -> [AXNodeSnapshot] {
        nodes(try fixture(name)).filter {
            ZoomChatMatcher.isOpenChatToolbarButton(role: $0.role, identifier: $0.identifier,
                                                    labels: [$0.title, $0.description, $0.value].compactMap { $0 })
        }
    }

    // Zoom 7.2.5 says "Open chat panel " (with a trailing space), never "Chat".
    func test_zoom7_closed_chat_has_one_button_to_open_it() throws {
        for name in ["zoom7-toolbar-muted-video-off-host", "zoom7-toolbar-mic-on-video-on-host"] {
            XCTAssertEqual(try openChatButtons(name).map(\.description), ["Open chat panel "], name)
        }
    }

    // Recorded 2026-12-22 with the chat open: the same button says "Close chat panel" and must not be pressed.
    func test_zoom7_open_chat_is_never_closed() throws {
        let windows = try fixture("zoom7-chat-panel-open-host")
        XCTAssertTrue(nodes(windows).contains { $0.identifier == "chat" && $0.description == "Close chat panel" })
        XCTAssertTrue(try openChatButtons("zoom7-chat-panel-open-host").isEmpty)
    }

    /// The boxes the poster could use: the message list is left out, as in `ZoomChatPoster`.
    private func messageBoxes(_ windows: [AXNodeSnapshot]) -> [AXNodeSnapshot] {
        windows.filter { !ZoomChatMatcher.isMessageList(role: $0.role) }.flatMap { node in
            (ZoomChatMatcher.isMessageEveryoneBox(role: node.role, description: node.description) ? [node] : [])
                + messageBoxes(node.children)
        }
    }

    func test_only_the_message_everyone_box_is_used() throws {
        XCTAssertEqual(messageBoxes(try fixture("chat-panel-open")).map(\.description), ["Message everyone"])
        // Zoom 7.2.5 adds the shortcut to the label.
        XCTAssertEqual(messageBoxes(try fixture("zoom7-chat-panel-open-host")).map(\.description),
                       ["Message everyone, Shift+Command+E"])
        for label in ["Message everyone, Person A", "Message everyone, Person A+B", "Message everyone, Shift+Command+", "Message everyone,",
                      "Message Person A, Shift+Command+E",
                      "Message Person A", "Message Person A (private message)", "Message everyone in room 1", ""] {
            XCTAssertFalse(ZoomChatMatcher.isMessageEveryoneBox(role: "AXTextArea", description: label), label)
        }
        XCTAssertFalse(ZoomChatMatcher.isMessageEveryoneBox(role: "AXButton", description: "Message everyone"))
    }

    // Zoom 7 shows each message as a text area described by its own text, so a message can say this too.
    func test_a_chat_message_saying_message_everyone_is_not_the_box() {
        let message = AXNodeSnapshot(role: "AXTextArea", description: "Message everyone", children: [])
        let list = AXNodeSnapshot(role: "AXTable", children: [AXNodeSnapshot(role: "AXRow", children: [message])])
        let box = AXNodeSnapshot(role: "AXTextArea", value: "", description: "Message everyone", children: [])
        XCTAssertTrue(messageBoxes([AXNodeSnapshot(role: "AXWindow", children: [list])]).isEmpty)
        XCTAssertEqual(messageBoxes([AXNodeSnapshot(role: "AXWindow", children: [list, box])]), [box])
    }

    func test_menu_labels_keep_only_mic_camera_audio_and_leave() {
        let kept = ZoomMeetingReader.keptLabels(["Meeting", "Unmute Audio", "Start Video", "Person A's Zoom Meeting", "Leave Meeting", "Unmute Audio"])
        XCTAssertEqual(kept, ["Leave Meeting", "Start Video", "Unmute Audio"])
    }
}

/// Screen text capture reads other apps' windows. Each accessibility request is time-limited, so an app
/// that stops answering can't hold a read (Nov 19 2026), the read runs off the main thread so a slow one
/// can't stall the UI (2026-11-27), and another copy of Whimbrel is never read.
@MainActor
final class ScreenTextCaptureServiceTests: XCTestCase {
    private func source(_ path: String) throws -> String {
        let url = URL(fileURLWithPath: #filePath).deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent(path)
        return try String(contentsOf: url, encoding: .utf8)
    }

    func testAnotherCopyOfWhimbrelIsNeverRead() {
        XCTAssertFalse(ScreenTextCaptureService.capturesText(of: "com.example.app", ownBundleId: "com.example.app"))
        XCTAssertTrue(ScreenTextCaptureService.capturesText(of: "com.apple.Safari", ownBundleId: "com.example.app"))
    }

    func testEveryRequestIsTimeLimited() throws {
        XCTAssertEqual(ScreenTextCaptureService.messagingTimeout, 1.0)
        let text = try source("Whimbrel/Capture/ScreenTextCaptureService.swift")
        for element in ["AXUIElementCreateSystemWide()", "appElement", "windowElement"] {
            XCTAssertTrue(text.contains("AXUIElementSetMessagingTimeout(\(element), timeout)"), element)
        }
    }

    /// The limit is the process-wide default from launch, so the meeting detectors' requests have it
    /// before screen capture has ever run.
    func testTheLimitIsSetAtLaunch() throws {
        let text = try source("Whimbrel/AppState.swift")
        XCTAssertTrue(text.contains("AXUIElementSetMessagingTimeout(AXUIElementCreateSystemWide(), ScreenTextCaptureService.messagingTimeout)"))
    }

    /// The window is read on the reader's own queue, never on the main thread.
    func testTheReadRunsOffTheMainThread() {
        let reader = ScreenTextReader()
        let done = expectation(description: "read finished")
        // pid 0 has no windows: the read ends early, which is enough to see where it ran.
        let target = ScreenTextReader.Target(pid: 0, bundleId: "com.example.none", appName: nil, skipWebAreas: false, excludedDomains: [])
        reader.read(target) { reading in
            XCTAssertFalse(Thread.isMainThread)
            XCTAssertNil(reading)
            done.fulfill()
        }
        wait(for: [done], timeout: 5)
    }

    func testAnExcludedSiteIsMatchedAgainstASnapshotOfTheList() {
        XCTAssertTrue(CaptureExclusions.isExcluded(url: "https://mail.example.com/inbox", domains: ["example.com"]))
        XCTAssertFalse(CaptureExclusions.isExcluded(url: "https://example.org/", domains: ["example.com"]))
        XCTAssertFalse(CaptureExclusions.isExcluded(url: "file:///tmp/a", domains: ["example.com"]))
    }
}

/// OCR is skipped for a window whose image has not changed since its last OCR.
final class OCRFingerprintTests: XCTestCase {
    private func image(gray: UInt8, width: Int = 200, height: Int = 100, stripeAt: Int? = nil) -> CGImage {
        var pixels = [UInt8](repeating: gray, count: width * height)
        if let stripeAt {
            for y in 0..<height { for x in stripeAt..<min(width, stripeAt + 40) { pixels[y * width + x] = 255 - gray } }
        }
        let provider = CGDataProvider(data: Data(pixels) as CFData)!
        return CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: width,
                       space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGBitmapInfo(rawValue: 0),
                       provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent)!
    }

    func testTheSameImageHasTheSameFingerprint() {
        XCTAssertEqual(OCRFallback.fingerprint(of: image(gray: 30)), OCRFallback.fingerprint(of: image(gray: 30)))
    }

    func testAVisibleChangeOrANewSizeChangesIt() {
        let base = OCRFallback.fingerprint(of: image(gray: 30))
        XCTAssertNotEqual(base, OCRFallback.fingerprint(of: image(gray: 30, stripeAt: 60)))
        XCTAssertNotEqual(base, OCRFallback.fingerprint(of: image(gray: 30, width: 220)))
    }
}
