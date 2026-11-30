#if DEBUG
import AppKit
import Foundation
import OSLog
import SwiftUI

// The Mac proof run (.github/workflows/mac-proof.yml; an internal runbook covers it). A DEBUG build started with
// `-WhimbrelProof <out-dir>` takes its own window pictures and logs its own memory, so nobody has to grant
// Screen Recording or sit at the Mac. The whole file is inside `#if DEBUG`: a Release build has none of it
// (scripts/check-proof-debug-only.py checks that, and every other mention of `ProofMode` is guarded too).
//
// What a proof run changes, all of it only when the argument is present:
// - the data folder is the one named by `-WhimbrelProofData`, never the account's Application Support;
// - the Keychain is the in-memory one the tests use, so no item is read or written and no prompt can appear;
// - the library is a plain (unencrypted) one the seed program made, so the launch has no screen to answer;
// - the first-run sheet, model downloads, the engine benchmark and the update check are skipped.

enum ProofMode {
    struct Options: Equatable {
        var outDir: URL
        var dataDir: URL
        /// "light" or "dark".
        var appearance: String
        /// A built-in skin id, `proof-test` for the generated test skin with a header image, or "" for the default.
        var skin: String
        /// How long the memory phase runs after the pictures, in minutes.
        var minutes: Int
        /// Seconds between screen visits in the memory phase.
        var cycleSeconds: Int
    }

    enum Parsed: Equatable {
        case off
        case on(Options)
        case invalid(String)
    }

    static let testSkinId = "user-proof-test-1"
    static let flag = "-WhimbrelProof"

    /// Pure: `arguments` is `CommandLine.arguments`. Without the flag the proof is off, whatever else is present.
    static func parse(_ arguments: [String], isTestHost: Bool) -> Parsed {
        guard !isTestHost, let out = value(of: flag, in: arguments) else { return .off }
        guard let data = value(of: "-WhimbrelProofData", in: arguments) else {
            return .invalid("-WhimbrelProofData <folder> is required with -WhimbrelProof, so a proof run never touches the real data folder")
        }
        let appearance = (value(of: "-WhimbrelProofAppearance", in: arguments) ?? "light").lowercased()
        guard appearance == "light" || appearance == "dark" else { return .invalid("-WhimbrelProofAppearance must be light or dark") }
        guard let minutes = Int(value(of: "-WhimbrelProofMinutes", in: arguments) ?? "30"), (0...240).contains(minutes) else {
            return .invalid("-WhimbrelProofMinutes must be a whole number from 0 to 240")
        }
        guard let cycle = Int(value(of: "-WhimbrelProofCycleSeconds", in: arguments) ?? "90"), (5...3600).contains(cycle) else {
            return .invalid("-WhimbrelProofCycleSeconds must be a whole number from 5 to 3600")
        }
        return .on(Options(outDir: URL(fileURLWithPath: out, isDirectory: true), dataDir: URL(fileURLWithPath: data, isDirectory: true),
                           appearance: appearance, skin: value(of: "-WhimbrelProofSkin", in: arguments) ?? "", minutes: minutes, cycleSeconds: cycle))
    }

    private static func value(of key: String, in arguments: [String]) -> String? {
        guard let i = arguments.firstIndex(of: key), i + 1 < arguments.count else { return nil }
        let v = arguments[i + 1]
        return v.isEmpty ? nil : v
    }

    static let parsed: Parsed = parse(CommandLine.arguments, isTestHost: KeychainAccess.isTestHost)
    static var options: Options? { if case let .on(o) = parsed { return o } else { return nil } }
    static var isActive: Bool { options != nil }
    /// The folder `SpikePaths` uses as Application Support while a proof run is on.
    static var dataDirectory: URL? { options?.dataDir }

    private static var activity: NSObjectProtocol?
    private static var driver: ProofDriver?
    static let log = Logger(subsystem: "com.mpointer.kestrel", category: "proof")

    // MARK: Launch

    /// First thing in `WhimbrelMain.main`, before the single-instance check and the launch. Returns false when the
    /// arguments are wrong, and the caller exits.
    static func prepare() -> Bool {
        if case let .invalid(message) = parsed {
            FileHandle.standardError.write(Data(("Whimbrel proof: " + message + "\n").utf8))
            return false
        }
        guard let o = options else { return true }
        let fm = FileManager.default
        try? fm.createDirectory(at: o.outDir, withIntermediateDirectories: true)
        try? fm.createDirectory(at: o.dataDir, withIntermediateDirectories: true)
        write("proof.pid", "\(ProcessInfo.processInfo.processIdentifier)\n")
        status("starting")
        // No App Nap, no idle sleep: the run is long and nobody is at the Mac to wake it.
        activity = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .idleSystemSleepDisabled], reason: "Whimbrel proof run")

        let d = UserDefaults.standard
        // Not restoring windows, so no old frame wins over the one the run sets.
        d.set(true, forKey: "ApplePersistenceIgnoreState")
        d.set(false, forKey: "NSQuitAlwaysKeepsWindows")
        // The first-run sheet needs a person.
        d.set(true, forKey: FirstRun.doneKey)
        d.set(o.appearance, forKey: AppearanceSettings.key)
        if o.skin == "proof-test" {
            installTestSkin()
            d.set(testSkinId, forKey: SkinStore.skinKey)
            d.removeObject(forKey: SkinStore.paletteKey)
            d.set(true, forKey: ThreadMove.doneKey)
        } else if !o.skin.isEmpty {
            d.set(o.skin, forKey: SkinStore.skinKey)
            d.removeObject(forKey: SkinStore.paletteKey)
            d.set(true, forKey: ThreadMove.doneKey)
        }
        return true
    }

    /// When the app's state exists: starts the picture and memory run.
    @MainActor
    static func begin(appState: AppState) {
        guard let o = options, driver == nil else { return }
        let d = ProofDriver(options: o, appState: appState)
        driver = d
        Task { @MainActor in await d.run() }
    }

    // MARK: Files

    static func write(_ name: String, _ text: String) {
        guard let o = options else { return }
        try? Data(text.utf8).write(to: o.outDir.appendingPathComponent(name), options: .atomic)
    }

    static func status(_ stage: String, errors: [String] = []) {
        let body: [String: Any] = ["stage": stage, "at": ISO8601DateFormatter().string(from: Date()), "errors": errors]
        if let data = try? JSONSerialization.data(withJSONObject: body, options: [.prettyPrinted, .sortedKeys]), let o = options {
            try? data.write(to: o.outDir.appendingPathComponent("proof-status.json"), options: .atomic)
        }
    }

    // MARK: Test skin

    /// A made-up user skin with a plain generated header image and the "rule" header band, so the band rule shows
    /// under the picture. No logo, no real artwork. Written before the app reads its skins.
    private static func installTestSkin() {
        let store = UserSkinStore.shared
        let id = testSkinId
        do {
            let png = headerImagePNG()
            let asset = try store.addImage(png, preferredName: "proof-header.png", to: id)
            let paletteId = "\(id)-p1"
            guard let base = Bundle.main.url(forResource: "skins", withExtension: nil)?.appendingPathComponent("palettes/paper.json"),
                  var palette = (try? JSONSerialization.jsonObject(with: Data(contentsOf: base))) as? [String: Any] else {
                log.error("Proof: the paper palette is missing from the app")
                return
            }
            palette["id"] = paletteId
            palette["name"] = "Proof test"
            let manifest: [String: Any] = [
                "id": id, "name": "Proof test", "author": "proof run",
                "palettes": [paletteId],
                "decoration": [
                    "headerBand": "rule", "dividers": "hairline", "texture": "none",
                    "imagery": [["asset": asset, "placement": "header", "textFree": true]],
                ],
            ]
            _ = try store.save(manifest: JSONSerialization.data(withJSONObject: manifest, options: [.sortedKeys]),
                               palettes: [(id: paletteId, data: JSONSerialization.data(withJSONObject: palette, options: [.sortedKeys]))],
                               for: id)
        } catch {
            log.error("Proof: the test skin could not be written: \(String(describing: error), privacy: .public)")
        }
    }

    /// 1600 x 240 pixels: a soft blue to green gradient with a few plain circles. Nothing a person could mistake for a logo.
    private static func headerImagePNG() -> Data {
        let w = 1600, h = 240
        guard let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: w, pixelsHigh: h, bitsPerSample: 8, samplesPerPixel: 4,
                                         hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0),
              let ctx = NSGraphicsContext(bitmapImageRep: rep) else { return Data() }
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = ctx
        NSGradient(starting: NSColor(calibratedRed: 0.36, green: 0.55, blue: 0.80, alpha: 1),
                   ending: NSColor(calibratedRed: 0.42, green: 0.74, blue: 0.62, alpha: 1))?
            .draw(in: NSRect(x: 0, y: 0, width: w, height: h), angle: 0)
        for (i, x) in [220.0, 620.0, 1010.0, 1380.0].enumerated() {
            NSColor(calibratedWhite: 1, alpha: 0.18).setFill()
            let r = 40.0 + Double(i) * 18
            NSBezierPath(ovalIn: NSRect(x: x - r, y: 120 - r, width: r * 2, height: r * 2)).fill()
        }
        NSGraphicsContext.restoreGraphicsState()
        return rep.representation(using: .png, properties: [:]) ?? Data()
    }

    // MARK: Memory

    struct Footprint {
        var physFootprint: UInt64
        var resident: UInt64
        var virtual: UInt64
    }

    /// The same number Force Quit and Activity Monitor show (`phys_footprint`), from the process itself: no permission needed.
    static func footprint() -> Footprint? {
        var info = task_vm_info_data_t()
        var count = mach_msg_type_number_t(MemoryLayout<task_vm_info_data_t>.size / MemoryLayout<integer_t>.size)
        let kr = withUnsafeMutablePointer(to: &info) { pointer in
            pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
                task_info(mach_task_self_, task_flavor_t(TASK_VM_INFO), $0, &count)
            }
        }
        guard kr == KERN_SUCCESS else { return nil }
        return Footprint(physFootprint: info.phys_footprint, resident: UInt64(info.resident_size), virtual: UInt64(info.virtual_size))
    }
}

// MARK: - The driver

@MainActor
final class ProofDriver {
    private let o: ProofMode.Options
    private let appState: AppState
    private var manifest: [[String: Any]] = []
    private var errors: [String] = []
    private var seed: [String: Any] = [:]
    private var effectiveSkin = ""
    private var memoryRows: [String] = ["elapsed_s,time_utc,phys_footprint_bytes,resident_bytes,virtual_bytes,screen"]
    private let started = Date()

    init(options: ProofMode.Options, appState: AppState) {
        o = options
        self.appState = appState
    }

    private func sleep(_ seconds: Double) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000)) }
    private var quitRequested: Bool { FileManager.default.fileExists(atPath: o.outDir.appendingPathComponent("proof.quit").path) }

    func run() async {
        ProofMode.status("waiting for the window")
        if let data = try? Data(contentsOf: SpikePaths.root.appendingPathComponent("proof-seed.json")),
           let json = (try? JSONSerialization.jsonObject(with: data)) as? [String: Any] { seed = json } else {
            errors.append("proof-seed.json is missing from the data folder: no meeting or conversation to open")
        }
        guard let main = await waitForWindow(timeout: 90, { self.isMain($0) }) else {
            errors.append("the main window never appeared")
            finish()
            return
        }
        // The launch has opened the store; give the first screens a moment to load their data.
        await sleep(4)
        appState.appearanceSettings.choice = o.appearance == "dark" ? .dark : .light
        if !o.skin.isEmpty {
            SkinStore.shared.select(skinId: o.skin == "proof-test" ? ProofMode.testSkinId : o.skin, paletteId: nil)
        }
        effectiveSkin = SkinStore.shared.selected.id
        size(main)
        ProofMode.write("proof.ready", "ready\n")
        ProofMode.status("taking pictures")

        await takePictures(main: main)

        writeManifest()
        ProofMode.write("proof.pictures", "done\n")
        ProofMode.status("memory run")
        await memoryPhase()
        // The sampler takes its end snapshots (vmmap, heap, leaks) while the app is still alive, then says so.
        ProofMode.write("proof.memory-end", "done\n")
        ProofMode.status("waiting for the end snapshots")
        let wait = Date().addingTimeInterval(25 * 60)
        while Date() < wait, !quitRequested, !FileManager.default.fileExists(atPath: o.outDir.appendingPathComponent("proof.sampled").path) {
            await sleep(2)
        }
        finish()
    }

    // MARK: Pictures

    private func takePictures(main: NSWindow) async {
        // Library first: it is the screen that gives the app its "open a meeting window" action.
        await show(.library, name: "whimbrel_06_library", in: main)
        await show(.today, name: "whimbrel_01_home_today", in: main)
        await show(.meetings, name: "whimbrel_02_meetings_list", in: main)

        appState.selectedTab = .conversations
        appState.showConversationList()
        await show(.conversations, name: "whimbrel_04_chat_conversations", in: main)
        if let id = (seed["featured_conversation_id"] as? NSNumber)?.int64Value, id > 0 {
            appState.openConversation(id: id)
            await show(.conversations, name: "whimbrel_04b_conversation_open", in: main)
        }
        await show(.automations, name: "whimbrel_05_automations", in: main)
        await show(.integrations, name: "whimbrel_05b_integrations", in: main)
        await show(.settings, name: "whimbrel_07b_settings_overview_in_main_window", in: main)

        // Settings is its own window, not a tab of the main one.
        appState.selectedTab = .today
        if let win = await open(window: { self.appState.openSettingsWindow?() }, matching: { self.isSettings($0) }) {
            size(win)
            await settle(win)
            snap(win, name: "whimbrel_07_settings", screen: "settings window")
            win.close()
        } else {
            record(name: "whimbrel_07_settings", ok: false, note: "the Settings window did not open")
        }

        // The meeting note is a separate window as well.
        if let id = (seed["featured_meeting_id"] as? NSNumber)?.int64Value, id > 0 {
            await meetingPictures(id: id, top: "whimbrel_03a_meeting_detail_top", summary: "whimbrel_03b_meeting_detail_summary")
        } else {
            record(name: "whimbrel_03a_meeting_detail_top", ok: false, note: "no seeded meeting")
        }
        if let id = (seed["summary_only_meeting_id"] as? NSNumber)?.int64Value, id > 0 {
            await meetingPictures(id: id, top: "whimbrel_03c_meeting_detail_no_transcript", summary: nil)
        }
        appState.selectedTab = .today
    }

    private func meetingPictures(id: Int64, top: String, summary: String?) async {
        let win = await open(window: { self.openNote(id) }, matching: { self.isMeeting($0) })
        guard let win else {
            record(name: top, ok: false, note: "the meeting window did not open")
            return
        }
        size(win)
        await settle(win)
        snap(win, name: top, screen: "meeting \(id), top")
        if let summary {
            let how = scroll(win, toLabel: "Summary")
            await settle(win)
            snap(win, name: summary, screen: "meeting \(id), scrolled", note: "scroll: \(how)")
        }
        win.close()
        await sleep(1)
    }

    /// Opens a meeting's window without the seek `openMeeting` leaves behind: a seek would put the note on a transcript line.
    private func openNote(_ id: Int64) {
        appState.openMeeting(id: id, at: 0)
        appState.pendingMeetingSeek = nil
    }

    private func show(_ tab: WhimbrelTab, name: String, in window: NSWindow) async {
        appState.selectedTab = tab
        window.makeKeyAndOrderFront(nil)
        await settle(window)
        snap(window, name: name, screen: tab.rawValue)
    }

    // MARK: Windows

    private func isMain(_ w: NSWindow) -> Bool {
        guard w.isVisible, !(w is NSPanel), w.styleMask.contains(.titled) else { return false }
        let id = w.identifier?.rawValue ?? ""
        return id.contains("timeline") || w.title == "Whimbrel"
    }

    private func isSettings(_ w: NSWindow) -> Bool {
        let id = w.identifier?.rawValue ?? ""
        return w.isVisible && !(w is NSPanel) && (id.localizedCaseInsensitiveContains("settings") || w.title == "Settings")
    }

    private func isMeeting(_ w: NSWindow) -> Bool {
        let id = w.identifier?.rawValue ?? ""
        return w.isVisible && !(w is NSPanel) && id.contains("meeting-detail")
    }

    private func waitForWindow(timeout: Double, _ match: (NSWindow) -> Bool) async -> NSWindow? {
        let deadline = Date().addingTimeInterval(timeout)
        while Date() < deadline {
            if let w = NSApp.windows.first(where: match) { return w }
            await sleep(0.5)
        }
        return nil
    }

    private func open(window action: () -> Void, matching match: @escaping (NSWindow) -> Bool) async -> NSWindow? {
        let before = Set(NSApp.windows.map { ObjectIdentifier($0) })
        action()
        let found = await waitForWindow(timeout: 20) { match($0) }
        if let found { return found }
        // The identifier may differ from the guess: take the one new titled window.
        return NSApp.windows.first { !before.contains(ObjectIdentifier($0)) && $0.isVisible && !($0 is NSPanel) && $0.styleMask.contains(.titled) }
    }

    /// The window's frame (title bar included) becomes 900 x 652 points, keeping its top left corner on screen.
    private func size(_ window: NSWindow) {
        NSApp.activate(ignoringOtherApps: true)
        var frame = window.frame
        let top = frame.maxY
        frame.size = NSSize(width: 900, height: 652)
        frame.origin.y = top - frame.size.height
        if let visible = (window.screen ?? NSScreen.main)?.visibleFrame {
            frame.origin.x = max(visible.minX, min(frame.origin.x, visible.maxX - frame.width))
            frame.origin.y = max(visible.minY, frame.origin.y)
        }
        window.setFrame(frame, display: true, animate: false)
        window.makeKeyAndOrderFront(nil)
    }

    // MARK: Capture

    /// Waits until two bitmaps in a row match (or 8 seconds), so a screen that is still loading is not the picture.
    private func settle(_ window: NSWindow) async {
        await sleep(1.5)
        var previous = pixels(window)
        for _ in 0..<12 {
            await sleep(0.6)
            let now = pixels(window)
            if let now, let previous, now == previous { return }
            previous = now
        }
    }

    private func pixels(_ window: NSWindow) -> Data? {
        guard let rep = bitmap(window, scale: 1), let bytes = rep.bitmapData else { return nil }
        return Data(bytes: bytes, count: rep.bytesPerRow * rep.pixelsHigh)
    }

    private func bitmap(_ window: NSWindow, scale: Int) -> NSBitmapImageRep? {
        let view: NSView? = window.contentView?.superview ?? window.contentView
        guard let view else { return nil }
        let size = view.bounds.size
        guard size.width > 1, size.height > 1,
              let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: Int(size.width) * scale, pixelsHigh: Int(size.height) * scale,
                                         bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                                         colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0) else { return nil }
        rep.size = size
        view.effectiveAppearance.performAsCurrentDrawingAppearance { view.cacheDisplay(in: view.bounds, to: rep) }
        return rep
    }

    private func snap(_ window: NSWindow, name: String, screen: String, note: String = "") {
        let hasTitleBar = window.contentView?.superview != nil
        var written: [String] = []
        for (scale, suffix) in [(1, ""), (2, "@2x")] {
            guard let rep = bitmap(window, scale: scale), let png = rep.representation(using: .png, properties: [:]) else {
                errors.append("\(name): no bitmap at \(scale)x")
                continue
            }
            let file = name + suffix + ".png"
            do {
                try png.write(to: o.outDir.appendingPathComponent(file), options: .atomic)
                written.append("\(file) \(rep.pixelsWide)x\(rep.pixelsHigh)")
            } catch {
                errors.append("\(name): \(error.localizedDescription)")
            }
        }
        record(name: name, ok: !written.isEmpty, note: note, extra: [
            "files": written, "screen": screen, "window_title": window.title, "window_id": window.identifier?.rawValue ?? "",
            "frame_points": "\(Int(window.frame.width))x\(Int(window.frame.height))",
            "content_points": "\(Int(window.contentLayoutRect.width))x\(Int(window.contentLayoutRect.height))",
            "backing_scale": window.backingScaleFactor, "title_bar_drawn": hasTitleBar,
            "appearance": o.appearance, "skin": effectiveSkin,
        ])
    }

    private func record(name: String, ok: Bool, note: String = "", extra: [String: Any] = [:]) {
        var row: [String: Any] = ["name": name, "ok": ok, "note": note]
        for (k, v) in extra { row[k] = v }
        if !ok { errors.append("\(name): \(note)") }
        manifest.append(row)
    }

    private func writeManifest() {
        let body: [String: Any] = [
            "appearance": o.appearance, "skin": effectiveSkin, "pictures": manifest, "errors": errors,
            "os": ProcessInfo.processInfo.operatingSystemVersionString,
            "note": "Drawn by the app itself with cacheDisplay: no materials or blur, no window shadow, square corners. Memory capture is off.",
        ]
        if let data = try? JSONSerialization.data(withJSONObject: body, options: [.prettyPrinted, .sortedKeys]) {
            try? data.write(to: o.outDir.appendingPathComponent("manifest.json"), options: .atomic)
        }
    }

    // MARK: Scrolling

    /// Scrolls the biggest scroll view in `window` so the element labelled `label` is near the top. Falls back to a
    /// fixed step when the accessibility tree does not show it. Returns which one happened, for the manifest.
    private func scroll(_ window: NSWindow, toLabel label: String) -> String {
        guard let content = window.contentView else { return "no content view" }
        var best: NSScrollView?
        func walk(_ view: NSView) {
            if let s = view as? NSScrollView, s.frame.width > 400, s.frame.height * s.frame.width > (best.map { $0.frame.height * $0.frame.width } ?? 0) { best = s }
            view.subviews.forEach(walk)
        }
        walk(content)
        guard let scrollView = best, let doc = scrollView.documentView else { return "no scroll view" }
        let clip = scrollView.contentView
        let maxY = max(0, doc.bounds.height - clip.bounds.height)
        var target = clip.bounds.origin.y
        var how = "fixed step"
        // A heading Whimbrel wrote is spoken as "Whimbrel wrote" plus its words, so either label finds it.
        let labels: Set<String> = [label, WhimbrelUIStrings.make().whimbrelWrote(label)]
        if let screenRect = axFrame(content, labels: labels, depth: 0) {
            let inWindow = window.convertFromScreen(screenRect)
            let inClip = clip.convert(inWindow, from: nil)
            let delta = clip.isFlipped ? inClip.minY - clip.bounds.minY : -(clip.bounds.maxY - inClip.maxY)
            target = clip.bounds.origin.y + delta - (clip.isFlipped ? 12 : -12)
            how = "accessibility label \(label)"
        } else {
            // The note's summary heading sits a little under half the visible height below the top (checked on the
            // 900 x 652 pictures): this step brings it just under the top edge instead of past it.
            target = clip.bounds.origin.y + (clip.isFlipped ? 1 : -1) * clip.bounds.height * 0.46
        }
        target = max(0, min(target, maxY))
        clip.scroll(to: NSPoint(x: clip.bounds.origin.x, y: target))
        scrollView.reflectScrolledClipView(clip)
        return how
    }

    private func axFrame(_ element: Any, labels: Set<String>, depth: Int) -> NSRect? {
        guard depth < 24, let node = element as? NSAccessibilityProtocol else { return nil }
        if let text = node.accessibilityLabel(), labels.contains(text) {
            let frame = node.accessibilityFrame()
            if frame.height > 0 { return frame }
        }
        for child in node.accessibilityChildren() ?? [] {
            if let found = axFrame(child, labels: labels, depth: depth + 1) { return found }
        }
        return nil
    }

    // MARK: Memory phase

    private var screenIndex = 0
    private var meetingWindow: NSWindow?

    private func memoryPhase() async {
        let total = Double(o.minutes) * 60
        let begin = Date()
        var nextSample = 0.0
        var nextVisit = 0.0
        var screen = "start"
        while !quitRequested {
            let elapsed = Date().timeIntervalSince(begin)
            if elapsed >= nextVisit, o.minutes > 0 {
                screen = await visitNextScreen()
                nextVisit += Double(o.cycleSeconds)
            }
            if elapsed >= nextSample {
                sample(elapsed: elapsed, screen: screen)
                nextSample += 60
            }
            if elapsed >= total { break }
            await sleep(1)
        }
        sample(elapsed: Date().timeIntervalSince(begin), screen: "end")
    }

    private func visitNextScreen() async -> String {
        if let w = meetingWindow { w.close(); meetingWindow = nil }
        let tabs: [WhimbrelTab] = [.today, .meetings, .library, .conversations, .automations, .integrations, .settings, .today]
        let i = screenIndex % (tabs.count + 1)
        screenIndex += 1
        if i == tabs.count, let id = (seed["featured_meeting_id"] as? NSNumber)?.int64Value, id > 0 {
            meetingWindow = await open(window: { self.openNote(id) }, matching: { self.isMeeting($0) })
            return "meeting window"
        }
        appState.selectedTab = tabs[min(i, tabs.count - 1)]
        return tabs[min(i, tabs.count - 1)].rawValue
    }

    private func sample(elapsed: Double, screen: String) {
        guard let f = ProofMode.footprint() else { return }
        let now = ISO8601DateFormatter().string(from: Date())
        memoryRows.append("\(Int(elapsed)),\(now),\(f.physFootprint),\(f.resident),\(f.virtual),\(screen)")
        ProofMode.write("memory-app.csv", memoryRows.joined(separator: "\n") + "\n")
    }

    // MARK: End

    private func finish() {
        writeManifest()
        ProofMode.status("done", errors: errors)
        ProofMode.write("proof.done", "done\n")
        // A normal quit from inside, through the same path as Command-Q.
        NSApp.terminate(nil)
    }
}
#endif
