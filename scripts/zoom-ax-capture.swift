// Captures Zoom's windows and menu bar as an Accessibility tree, for Away Mode fixtures (#1289).
// Runs outside Whimbrel: `swift scripts/zoom-ax-capture.swift <label> [delay-seconds]`.
// The terminal needs Accessibility permission (System Settings > Privacy & Security > Accessibility).
//
// Every text that isn't one of Zoom's own English UI strings (its en.lproj/Localizable.strings values) is
// replaced with "<text>", so names, meeting titles and chat never reach the output. Read the file before
// committing it as a fixture anyway.
//
// Output: ~/Desktop/zoom-ax-<label>.json, shaped like WhimbrelTests/Fixtures/ZoomAX: an array of window
// snapshots, plus the menu bar as the last element (role AXMenuBar).
import AppKit
import ApplicationServices
import Foundation

struct Node: Codable {
    var role: String?
    var subrole: String?
    var title: String?
    var value: String?
    var description: String?
    var identifier: String?
    var children: [Node]
}

let args = CommandLine.arguments
guard args.count >= 2 else { print("usage: swift zoom-ax-capture.swift <label> [delay-seconds]"); exit(2) }
let label = args[1]
let delay = args.count >= 3 ? Double(args[2]) ?? 0 : 0

guard AXIsProcessTrusted() else {
    print("This terminal has no Accessibility permission. Add it in System Settings > Privacy & Security > Accessibility.")
    exit(1)
}
guard let zoom = NSRunningApplication.runningApplications(withBundleIdentifier: "us.zoom.xos").first else {
    print("Zoom isn't running."); exit(1)
}

// Zoom's own UI strings: the only texts kept as they are.
var allowed = Set<String>()
if let url = zoom.bundleURL?.appendingPathComponent("Contents/Resources/en.lproj/Localizable.strings"),
   let dict = NSDictionary(contentsOf: url) as? [String: String] {
    for v in dict.values { allowed.insert(v.trimmingCharacters(in: .whitespacesAndNewlines)) }
}
// Window and role names Zoom sets in code, not in the strings file.
allowed.formUnion(["Zoom Meeting", "Zoom Webinar", "Zoom Workplace", "zoom.us", "Button"])
print("Loaded \(allowed.count) Zoom UI strings.")

func scrub(_ s: String?) -> String? {
    guard let s else { return nil }
    let t = s.trimmingCharacters(in: .whitespacesAndNewlines)
    if t.isEmpty { return s }
    return allowed.contains(t) ? s : "<text>"
}

func attr(_ e: AXUIElement, _ name: String) -> String? {
    var ref: CFTypeRef?
    guard AXUIElementCopyAttributeValue(e, name as CFString, &ref) == .success, let v = ref else { return nil }
    if CFGetTypeID(v) == CFStringGetTypeID() { return v as? String }
    return nil
}

func capture(_ e: AXUIElement, depth: Int) -> Node {
    var kids: [Node] = []
    var ref: CFTypeRef?
    if depth > 1, AXUIElementCopyAttributeValue(e, kAXChildrenAttribute as CFString, &ref) == .success,
       let children = ref as? [AXUIElement] {
        kids = children.map { capture($0, depth: depth - 1) }
    }
    // Roles, subroles and identifiers are Zoom's code names, never user text, so they stay.
    return Node(role: attr(e, kAXRoleAttribute), subrole: attr(e, kAXSubroleAttribute),
                title: scrub(attr(e, kAXTitleAttribute)), value: scrub(attr(e, kAXValueAttribute)),
                description: scrub(attr(e, kAXDescriptionAttribute)), identifier: attr(e, kAXIdentifierAttribute),
                children: kids)
}

if delay > 0 {
    print("Capturing in \(Int(delay)) s. Leave the mouse still.")
    Thread.sleep(forTimeInterval: delay)
}

let app = AXUIElementCreateApplication(zoom.processIdentifier)
var nodes: [Node] = []
var ref: CFTypeRef?
if AXUIElementCopyAttributeValue(app, kAXWindowsAttribute as CFString, &ref) == .success, let windows = ref as? [AXUIElement] {
    nodes = windows.map { capture($0, depth: 40) }
}
var barRef: CFTypeRef?
if AXUIElementCopyAttributeValue(app, kAXMenuBarAttribute as CFString, &barRef) == .success, let bar = barRef,
   CFGetTypeID(bar) == AXUIElementGetTypeID() {
    nodes.append(capture(bar as! AXUIElement, depth: 6))
}

let out = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Desktop/zoom-ax-\(label).json")
let enc = JSONEncoder()
enc.outputFormatting = [.prettyPrinted, .sortedKeys]
try enc.encode(nodes).write(to: out)
print("Wrote \(nodes.count) nodes (windows + menu bar) to \(out.path)")
