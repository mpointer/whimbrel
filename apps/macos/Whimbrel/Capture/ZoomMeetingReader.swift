import AppKit
import ApplicationServices
import Foundation
import os

/// Reads what Zoom's windows show, matched on the labels in the recorded fixtures
/// (WhimbrelTests/Fixtures/ZoomAX, Zoom Workplace 6.x, English UI).
enum ZoomMeetingReader {
    static let bundleId = "us.zoom.xos"

    /// Pure: every Zoom window → the state. Notices win over the meeting window behind them (a removal
    /// notice can sit over the last frame of the meeting). An unknown mic or camera reads as on, so Away
    /// Mode leaves rather than stay with the mic possibly live.
    static func state(from windows: [AXNodeSnapshot]) -> ZoomWindowState {
        let texts = windows.flatMap(labels)
        func shows(_ phrase: String) -> Bool { texts.contains { $0.localizedCaseInsensitiveContains(phrase) } }
        if shows("removed you from this meeting") { return .removed }
        if shows("host ended this meeting") || shows("meeting has been ended") { return .ended }
        if shows("Enter meeting passcode") { return .passcodePrompt }
        if shows("host will admit you") || shows("Waiting for the host") { return .waitingRoom }
        if shows("Sign in to join") { return .signInRequired }
        let meeting = windows.filter { ZoomLeaver.isMeetingWindowTitle($0.title) }
        guard !meeting.isEmpty else { return .notOpen }
        // Zoom 7 names its toolbar buttons by identifier ("audio", "video"), whatever their label says and
        // whether or not the toolbar is showing. Read those first (#1289): Zoom 7 labels the mic "Unmute my
        // audio", which the older exact labels below never matched, so a muted join read as "not muted".
        let audio = meeting.compactMap { toolbarLabel($0, identifier: "audio") }.first
        let video = meeting.compactMap { toolbarLabel($0, identifier: "video") }.first
        let buttons = meeting.flatMap { buttonLabels($0) }
        let micMuted: Bool
        if let audio {
            micMuted = micIsOff(toolbarLabel: audio)
        } else {
            // Older Zoom, matched on the Participants panel's labels (the fixtures recorded with it open).
            micMuted = buttons.contains { ["Unmute", "Unmute me"].contains($0) } && !buttons.contains { ["Mute", "Mute me"].contains($0) }
        }
        let videoOff = video.map { $0.lowercased().hasPrefix("start video") }
            ?? (buttons.contains("Start video") || meeting.flatMap(labels).contains { $0.contains("currently off") && $0.hasPrefix("Video") })
        return .inMeeting(micMuted: micMuted, videoOff: videoOff)
    }

    /// Pure: whether the toolbar's audio button says the mic is off. "Unmute…" means muted. "Join audio"
    /// means no audio is connected, so the mic can't be heard either. Anything else ("Mute my audio", or a
    /// label this doesn't know) reads as live, so Away Mode leaves rather than stay with the mic possibly on.
    static func micIsOff(toolbarLabel: String) -> Bool {
        let l = toolbarLabel.trimmingCharacters(in: .whitespaces).lowercased()
        return l.hasPrefix("unmute") || l.hasPrefix("join audio")
    }

    /// The label of the first button with this accessibility identifier: its description, else its title.
    static func toolbarLabel(_ node: AXNodeSnapshot, identifier: String) -> String? {
        if node.role == "AXButton", node.identifier == identifier { return node.description ?? node.title ?? "" }
        for child in node.children { if let hit = toolbarLabel(child, identifier: identifier) { return hit } }
        return nil
    }

    /// The live state of Zoom's windows; `.notOpen` when Zoom isn't running or can't be read.
    static func currentState() -> ZoomWindowState {
        state(from: zoomWindows().map { AXNodeSnapshot.capture($0) })
    }

    // MARK: - Logging (#1290)

    /// The only labels a log line may carry: what Zoom's mic, camera, audio and leave controls say, in the
    /// toolbar and in the menu bar. Everything else is dropped, so a line never holds a meeting title (the
    /// Window menu lists them), a name or chat text.
    static let loggedLabels: Set<String> = [
        "mute", "unmute", "mute me", "unmute me", "start video", "stop video", "join audio", "leave", "end",
        "mute audio", "unmute audio", "leave meeting", "end meeting",
        "mute my audio", "unmute my audio",
    ]

    static func keptLabels(_ labels: [String]) -> [String] {
        Set(labels.filter { loggedLabels.contains($0.lowercased()) }).sorted()
    }

    /// Pure: one log line for what the reader saw. Counts, the state it decided, and `loggedLabels` only.
    /// `buttons` is the meeting windows' button count: zero with a meeting window open means Zoom's
    /// toolbar was not in the accessibility tree.
    static func observation(from windows: [AXNodeSnapshot]) -> String {
        let meeting = windows.filter { ZoomLeaver.isMeetingWindowTitle($0.title) }
        let buttons = meeting.flatMap { buttonLabels($0) }
        // The toolbar buttons Away Mode reads, by identifier: "-" when Zoom has none.
        let toolbar = ["audio", "video", "leave"].map { id in
            "\(id)=\(meeting.compactMap { toolbarLabel($0, identifier: id) }.first.map { keptLabels([$0]).first ?? "other" } ?? "-")"
        }.joined(separator: " ")
        return "state=\(state(from: windows)) windows=\(windows.count) meetingWindows=\(meeting.count) "
            + "buttons=\(buttons.count) controls=[\(keptLabels(buttons).joined(separator: ", "))] \(toolbar)"
    }

    /// Titles of Zoom's menu bar items, a few levels deep. Read only when a log line is written.
    static func menuItemTitles() -> [String] {
        guard let zoom = NSRunningApplication.runningApplications(withBundleIdentifier: bundleId).first else { return [] }
        var ref: CFTypeRef?
        guard AXUIElementCopyAttributeValue(AXUIElementCreateApplication(zoom.processIdentifier), kAXMenuBarAttribute as CFString, &ref) == .success,
              let bar = ref, CFGetTypeID(bar) == AXUIElementGetTypeID() else { return [] }
        var titles: [String] = []
        func walk(_ e: AXUIElement, depth: Int) {
            if let t = AXTextWalker.stringAttribute(e, kAXTitleAttribute) { titles.append(t) }
            guard depth > 0 else { return }
            var kids: CFTypeRef?
            guard AXUIElementCopyAttributeValue(e, kAXChildrenAttribute as CFString, &kids) == .success,
                  let children = kids as? [AXUIElement] else { return }
            for child in children { walk(child, depth: depth - 1) }
        }
        walk(bar as! AXUIElement, depth: 4)
        return titles
    }

    // MARK: - Tree helpers

    static func labels(_ node: AXNodeSnapshot) -> [String] {
        [node.title, node.value, node.description].compactMap { $0 } + node.children.flatMap(labels)
    }

    private static func buttonLabels(_ node: AXNodeSnapshot) -> [String] {
        let own = node.role == "AXButton" ? [node.title, node.description].compactMap { $0 } : []
        return own + node.children.flatMap(buttonLabels)
    }

    static func zoomWindows() -> [AXUIElement] {
        guard let zoom = NSRunningApplication.runningApplications(withBundleIdentifier: bundleId).first else { return [] }
        var ref: CFTypeRef?
        guard AXUIElementCopyAttributeValue(AXUIElementCreateApplication(zoom.processIdentifier), kAXWindowsAttribute as CFString, &ref) == .success,
              let windows = ref as? [AXUIElement] else { return [] }
        return windows
    }

    static func meetingWindow() -> AXUIElement? {
        zoomWindows().first { ZoomLeaver.isMeetingWindowTitle(AXTextWalker.stringAttribute($0, kAXTitleAttribute)) }
    }

    /// Depth-first search of a live element for the first node that matches, leaving out any part `skip` names.
    static func find(in element: AXUIElement, depth: Int = 40, skipping skip: (AXUIElement) -> Bool = { _ in false },
                     where match: (AXUIElement) -> Bool) -> AXUIElement? {
        if skip(element) { return nil }
        if match(element) { return element }
        guard depth > 0 else { return nil }
        var ref: CFTypeRef?
        guard AXUIElementCopyAttributeValue(element, kAXChildrenAttribute as CFString, &ref) == .success,
              let children = ref as? [AXUIElement] else { return nil }
        for child in children {
            if let hit = find(in: child, depth: depth - 1, skipping: skip, where: match) { return hit }
        }
        return nil
    }

    static func role(_ e: AXUIElement) -> String? { AXTextWalker.stringAttribute(e, kAXRoleAttribute) }

    static func label(_ e: AXUIElement) -> [String] {
        [kAXTitleAttribute, kAXDescriptionAttribute, kAXValueAttribute].compactMap { AXTextWalker.stringAttribute(e, $0) }
    }
}

/// Decides which Zoom controls Whimbrel may use to post in the meeting chat (#1450).
enum ZoomChatMatcher {
    /// Zoom 7's toolbar button (identifier "chat"), only while it says the panel is closed: "Open chat
    /// panel ". It says "Close chat panel" when the panel is open, and pressing that would hide the chat.
    static func isOpenChatToolbarButton(role: String?, identifier: String?, labels: [String]) -> Bool {
        role == "AXButton" && identifier == "chat" && labels.contains {
            $0.trimmingCharacters(in: .whitespacesAndNewlines).lowercased().hasPrefix("open chat")
        }
    }

    /// Older Zoom's control, labelled exactly "Chat".
    static func isOlderChatControl(labels: [String]) -> Bool { labels.contains("Chat") }

    /// The box that posts to the whole meeting: "Message everyone", which Zoom 7 follows with its shortcut
    /// ("Message everyone, Shift+Command+E"). Nothing else may follow, so a private message's box ("Message
    /// <name>") never matches. On Zoom's label only, never on what is typed in it.
    static func isMessageEveryoneBox(role: String?, description: String?) -> Bool {
        let phrase = "Message everyone"
        guard role == "AXTextArea", let description, description.hasPrefix(phrase) else { return false }
        let rest = description.dropFirst(phrase.count)
        return rest.isEmpty || (rest.hasPrefix(", ") && isShortcut(String(rest.dropFirst(2))))
    }

    /// A keyboard shortcut as Zoom writes it: one or more modifiers, then a single key.
    static func isShortcut(_ text: String) -> Bool {
        let keys = text.components(separatedBy: "+")
        return keys.count >= 2 && keys.last?.count == 1
            && keys.dropLast().allSatisfy { ["Shift", "Command", "Control", "Option"].contains($0) }
    }

    /// The list of messages. Its rows hold text areas and buttons labelled with what people wrote and their
    /// names, so the message box and Send are never looked for inside it.
    static func isMessageList(role: String?) -> Bool { role == "AXTable" }
}

/// Posts to the meeting chat ("Message everyone"), never to Zoom's AI chat: it only searches the meeting
/// window. Opens the chat panel first if needed, and confirms the message shows in the chat within 5 s.
final class ZoomChatPoster: ZoomChatPosting {
    func post(_ text: String) async -> Bool {
        guard let window = ZoomMeetingReader.meetingWindow() else { return false }
        let isMessageList: (AXUIElement) -> Bool = { ZoomChatMatcher.isMessageList(role: ZoomMeetingReader.role($0)) }
        let isCompose: (AXUIElement) -> Bool = { e in
            ZoomChatMatcher.isMessageEveryoneBox(role: ZoomMeetingReader.role(e),
                                                 description: AXTextWalker.stringAttribute(e, kAXDescriptionAttribute))
        }
        var compose = ZoomMeetingReader.find(in: window, skipping: isMessageList, where: isCompose)
        if compose == nil {
            let toolbar = ZoomMeetingReader.find(in: window, where: { e in
                ZoomChatMatcher.isOpenChatToolbarButton(role: ZoomMeetingReader.role(e),
                                                        identifier: AXTextWalker.stringAttribute(e, kAXIdentifierAttribute),
                                                        labels: ZoomMeetingReader.label(e))
            })
            guard let chat = toolbar ?? ZoomMeetingReader.find(in: window, where: {
                ZoomChatMatcher.isOlderChatControl(labels: ZoomMeetingReader.label($0))
            }) else { return false }
            AXUIElementPerformAction(chat, kAXPressAction as CFString)
            // The panel can take a moment to appear.
            for _ in 0..<10 where compose == nil {
                try? await Task.sleep(nanoseconds: 500_000_000)
                compose = ZoomMeetingReader.find(in: window, skipping: isMessageList, where: isCompose)
            }
        }
        guard let field = compose else { return false }
        AXUIElementSetAttributeValue(field, kAXFocusedAttribute as CFString, kCFBooleanTrue)
        guard AXUIElementSetAttributeValue(field, kAXValueAttribute as CFString, text as CFString) == .success else { return false }
        guard let send = ZoomMeetingReader.find(in: window, skipping: isMessageList, where: {
            ZoomMeetingReader.role($0) == "AXButton" && ZoomMeetingReader.label($0).contains("Send")
        }) else { return false }
        AXUIElementPerformAction(send, kAXPressAction as CFString)
        for _ in 0..<10 {
            try? await Task.sleep(nanoseconds: 500_000_000)
            let shown = ZoomMeetingReader.find(in: window, where: { e in
                ZoomMeetingReader.role(e) != "AXTextArea" && ZoomMeetingReader.label(e).contains { $0.contains(text) }
            })
            if shown != nil { return true }
        }
        return false
    }
}

/// The live reader the Away Mode coordinator polls. Logs what it saw each time that changes (#1290), so a
/// failed join can be explained from the log: labels from `ZoomMeetingReader.loggedLabels` only.
final class LiveZoomStateReader: ZoomStateReading, @unchecked Sendable {
    private static let log = Logger(subsystem: Bundle.main.bundleIdentifier ?? "Whimbrel", category: "away-mode")
    private let lock = NSLock()
    private var last: String?

    func currentState() -> ZoomWindowState {
        let windows = ZoomMeetingReader.zoomWindows().map { AXNodeSnapshot.capture($0) }
        let line = ZoomMeetingReader.observation(from: windows)
        lock.lock()
        let changed = line != last
        last = line
        lock.unlock()
        if changed {
            let menu = ZoomMeetingReader.keptLabels(ZoomMeetingReader.menuItemTitles()).joined(separator: ", ")
            Self.log.notice("zoom: \(line, privacy: .public) menu=[\(menu, privacy: .public)]")
        }
        return ZoomMeetingReader.state(from: windows)
    }
}
