import AppKit
import Foundation
import SwiftUI

/// The crash report Whimbrel offers after a crash (2026-12-07, Mike's decision: the public promise
/// "no crash reports" stays, so nothing is uploaded and there is no crash SDK). On launch the app
/// looks for a new Whimbrel crash file that macOS wrote to ~/Library/Logs/DiagnosticReports,
/// reduces it to a short redacted text and offers to open an email with it, as Help > Send
/// Feedback does. The person reads it and sends it, or does not. Windows' counterpart:
/// apps/windows/src-tauri/src/crash_report.rs.

// MARK: - The report

/// The few facts kept from a crash file. Nothing else in the file is read into the text: not its
/// application-specific messages (they can quote content), not the other threads, not the image paths.
struct CrashReport: Equatable {
    struct Frame: Equatable {
        var index: Int
        /// The image's file name only (`Whimbrel`, `libsystem_kernel.dylib`), never its path.
        var image: String
        var symbol: String?
        var symbolOffset: Int?
        var imageOffset: Int?
    }

    var appVersion: String
    var macOS: String
    var model: String
    /// When macOS wrote it, as the crash file says it (a local time with an offset).
    var captured: String?
    var exceptionType: String?
    var signal: String?
    var subtype: String?
    var crashedThreadName: String?
    var crashedThread: [Frame]
    /// An uncaught Objective-C exception's own backtrace, when the file has one.
    var exceptionBacktrace: [Frame]
}

// MARK: - Reading the crash file (.ips)

enum CrashReportParser {
    /// The most frames kept per backtrace.
    static let maxFrames = 40

    /// A `.ips` file is one JSON line (the header) then one JSON object (the report). A file
    /// that is a single JSON object is read too. Nil when it is neither.
    static func parse(_ data: Data) -> CrashReport? {
        guard let text = String(data: data, encoding: .utf8) else { return nil }
        let newline = text.firstIndex(of: "\n")
        let header = newline.flatMap { json(String(text[..<$0])) } ?? [:]
        let body = newline.flatMap { json(String(text[text.index(after: $0)...])) } ?? json(text)
        guard let body else { return nil }
        // Some files keep every field in the body; others keep the app version in the header.
        let bundleInfo = body["bundleInfo"] as? [String: Any]
        let version = (bundleInfo?["CFBundleShortVersionString"] as? String) ?? (header["app_version"] as? String) ?? "unknown"
        let os = body["osVersion"] as? [String: Any]
        let train = os?["train"] as? String ?? (header["os_version"] as? String) ?? "unknown"
        let macOS = [train, (os?["build"] as? String).map { "(\($0))" }].compactMap { $0 }.joined(separator: " ")
        let exception = body["exception"] as? [String: Any]
        let images = (body["usedImages"] as? [[String: Any]]) ?? []
        let threads = (body["threads"] as? [[String: Any]]) ?? []
        let crashed = crashedThread(in: threads, faulting: body["faultingThread"] as? Int)
        let exceptionFrames = ((body["lastExceptionBacktrace"] as? [[String: Any]]) ?? [])
        return CrashReport(
            appVersion: version,
            macOS: macOS,
            model: body["modelCode"] as? String ?? "unknown",
            captured: (body["captureTime"] as? String) ?? (header["timestamp"] as? String),
            exceptionType: exception?["type"] as? String,
            signal: exception?["signal"] as? String,
            subtype: exception?["subtype"] as? String,
            crashedThreadName: (crashed?["name"] as? String) ?? (crashed?["queue"] as? String),
            crashedThread: frames(crashed?["frames"] as? [[String: Any]], images: images),
            exceptionBacktrace: frames(exceptionFrames, images: images))
    }

    private static func json(_ text: String) -> [String: Any]? {
        (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
    }

    private static func crashedThread(in threads: [[String: Any]], faulting: Int?) -> [String: Any]? {
        if let triggered = threads.first(where: { ($0["triggered"] as? Bool) == true }) { return triggered }
        if let faulting, threads.indices.contains(faulting) { return threads[faulting] }
        return nil
    }

    private static func frames(_ raw: [[String: Any]]?, images: [[String: Any]]) -> [CrashReport.Frame] {
        (raw ?? []).prefix(maxFrames).enumerated().map { index, frame in
            let imageIndex = frame["imageIndex"] as? Int
            let image = imageIndex.flatMap { images.indices.contains($0) ? images[$0] : nil }
            let name = (image?["name"] as? String)
                ?? (image?["path"] as? String).map { ($0 as NSString).lastPathComponent }
                ?? "?"
            return CrashReport.Frame(
                index: index, image: name,
                symbol: frame["symbol"] as? String,
                symbolOffset: frame["symbolLocation"] as? Int,
                imageOffset: frame["imageOffset"] as? Int)
        }
    }
}

// MARK: - Redaction

/// The same rules as Windows' diagnostics.rs: email addresses, user names in paths and meeting
/// titles come out of every line.
enum CrashReportRedactor {
    static func redact(_ line: String, userName: String? = NSUserName()) -> String {
        redactTitles(redactUserPaths(redactEmails(line), userName: userName))
    }

    /// `name@example.com` -> `<email>`.
    static func redactEmails(_ s: String) -> String {
        replace(#"[A-Za-z0-9._%+\-]+@[A-Za-z0-9\-]+(?:\.[A-Za-z0-9\-]+)+"#, in: s, with: "<email>")
    }

    /// `/Users/mike/...` -> `/Users/<user>/...`. `userName` first, so a name with spaces goes whole.
    static func redactUserPaths(_ s: String, userName: String?) -> String {
        var out = s
        if let userName, userName.contains(where: \.isWhitespace) {
            out = out.replacingOccurrences(of: "/Users/\(userName)", with: "/Users/<user>", options: .caseInsensitive)
        }
        return replace(#"(?i)/Users/(?!<user>)[^/\s"'\\]+"#, in: out, with: "/Users/<user>")
    }

    /// `title="Weekly sync"` (or an older unquoted `title=Weekly sync`, which runs to the next
    /// ` key=`) -> `title=<title>`.
    static func redactTitles(_ s: String) -> String {
        let quoted = replace(#"(^|\s)title="(?:[^"\\]|\\.)*""#, in: s, with: "$1title=<title>")
        return replace(#"(^|\s)title=(?!<title>)[^\n]*?(?=\s[a-z_]+=|$)"#, in: quoted, with: "$1title=<title>")
    }

    private static func replace(_ pattern: String, in s: String, with template: String) -> String {
        guard let regex = try? NSRegularExpression(pattern: pattern) else { return s }
        return regex.stringByReplacingMatches(in: s, range: NSRange(s.startIndex..., in: s), withTemplate: template)
    }
}

// MARK: - The text, and the email

enum CrashReportText {
    /// The report as plain text. Every line is redacted.
    static func text(_ report: CrashReport, userName: String? = NSUserName()) -> String {
        var lines: [String] = []
        lines.append("Whimbrel \(report.appVersion) · \(report.macOS) · \(report.model)")
        if let captured = report.captured { lines.append("Crashed: \(captured)") }
        let kind = [report.exceptionType, report.signal.map { "(\($0))" }].compactMap { $0 }.joined(separator: " ")
        lines.append("Exception: \(kind.isEmpty ? "unknown" : kind)")
        if let subtype = report.subtype { lines.append("Detail: \(subtype)") }
        lines.append("")
        lines.append("Crashing thread" + (report.crashedThreadName.map { " (\($0))" } ?? "") + ":")
        lines += frameLines(report.crashedThread)
        if !report.exceptionBacktrace.isEmpty {
            lines.append("")
            lines.append("Exception backtrace:")
            lines += frameLines(report.exceptionBacktrace)
        }
        return lines.map { CrashReportRedactor.redact($0, userName: userName) }.joined(separator: "\n")
    }

    private static func frameLines(_ frames: [CrashReport.Frame]) -> [String] {
        if frames.isEmpty { return ["(no frames in the crash file)"] }
        return frames.map { frame in
            let place: String
            if let symbol = frame.symbol {
                place = symbol + (frame.symbolOffset.map { " + \($0)" } ?? "")
            } else {
                place = frame.imageOffset.map { "+0x" + String($0, radix: 16) } ?? "?"
            }
            return "\(frame.index)  \(frame.image)  \(place)"
        }
    }

    /// The text opening the email, ahead of the report.
    static let intro = "Whimbrel closed unexpectedly. This report was made on my Mac from the crash file macOS saved. Email addresses, meeting titles and my user name were removed.\n\n---\n"

    /// A new email to the feedback address with the report in the body, the way Send Feedback
    /// builds its own. The query is percent-encoded by hand: URLComponents leaves `&` and `+`,
    /// which a symbol name can hold, as they are.
    static func mailURL(_ report: CrashReport, userName: String? = NSUserName()) -> URL {
        mailURL(subject: "Whimbrel crash report (Mac \(report.appVersion))", body: intro + text(report, userName: userName))
    }

    /// The same email for any text: the summary feedback email is built the same way.
    static func mailURL(subject: String, body: String) -> URL {
        let allowed = CharacterSet(charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")
        func encode(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: allowed) ?? "" }
        let string = "mailto:\(WhimbrelApp.feedbackAddress)?subject=\(encode(subject))&body=\(encode(body))"
        return URL(string: string) ?? URL(string: "mailto:\(WhimbrelApp.feedbackAddress)")!
    }
}

// MARK: - Finding the new crash file

struct CrashReportFinder {
    static let watermarkKey = "crashReportLastSeenAt"
    static let optOutKey = "crashReportDontAsk"
    /// A crash older than this is not offered, however new it is to this Mac's watermark.
    static let maxAge: TimeInterval = 7 * 24 * 3600

    var directory: URL
    var defaults: UserDefaults
    var now: () -> Date = Date.init

    static func live(defaults: UserDefaults) -> CrashReportFinder {
        let logs = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Library/Logs/DiagnosticReports", isDirectory: true)
        return CrashReportFinder(directory: logs, defaults: defaults)
    }

    /// Whimbrel's crash files, as macOS names them (`Whimbrel-2026-12-06-101112.ips`), with their
    /// modification times.
    func files() -> [(url: URL, modified: Date)] {
        let keys: [URLResourceKey] = [.contentModificationDateKey]
        let urls = (try? FileManager.default.contentsOfDirectory(at: directory, includingPropertiesForKeys: keys)) ?? []
        return urls.filter { $0.pathExtension == "ips" && $0.lastPathComponent.hasPrefix("Whimbrel-") }.compactMap { url in
            (try? url.resourceValues(forKeys: Set(keys)).contentModificationDate).map { (url, $0) }
        }
    }

    /// The report for the newest crash file not seen before, or nil. Moves the watermark to the
    /// newest file whether or not it reads, so one crash is offered once: "Not now" is final for it.
    /// Nothing is read when the person chose "Don't ask again".
    func load() -> CrashReport? {
        guard !defaults.bool(forKey: Self.optOutKey) else { return nil }
        guard let newest = files().max(by: { $0.modified < $1.modified }) else { return nil }
        let seen = defaults.object(forKey: Self.watermarkKey) as? Double
        if let seen, newest.modified.timeIntervalSince1970 <= seen { return nil }
        defaults.set(newest.modified.timeIntervalSince1970, forKey: Self.watermarkKey)
        // No watermark yet (a first run of this version): only a recent crash is the previous run's.
        guard now().timeIntervalSince(newest.modified) <= Self.maxAge else { return nil }
        return (try? Data(contentsOf: newest.url)).flatMap(CrashReportParser.parse)
    }
}

// MARK: - The offer

/// Holds the report between the launch and the person's answer. Nothing leaves this Mac
/// unless they press Send and then send the email themselves.
@MainActor
final class CrashReportOffer: ObservableObject {
    @Published private(set) var report: CrashReport?
    private let finder: CrashReportFinder
    private let open: (URL) -> Void
    private var checked = false

    init(finder: CrashReportFinder, open: @escaping (URL) -> Void = { NSWorkspace.shared.open($0) }) {
        self.finder = finder
        self.open = open
    }

    /// Looks once per launch, off the main thread (the folder can hold many files).
    func check() {
        guard !checked else { return }
        checked = true
        let finder = finder
        Task { [weak self] in
            let found = await Task.detached(priority: .utility) { finder.load() }.value
            self?.report = found
        }
    }

    /// Opens the email with the report. The banner closes; sending is up to the person.
    func send() {
        guard let report else { return }
        open(CrashReportText.mailURL(report))
        self.report = nil
    }

    func notNow() { report = nil }

    func dontAskAgain() {
        finder.defaults.set(true, forKey: CrashReportFinder.optOutKey)
        report = nil
    }
}

/// The banner at the top of the main window, in the style of the library-missing notice.
/// Non-blocking; no answer is needed.
struct CrashReportNoticeHost: View {
    @ObservedObject var offer: CrashReportOffer

    var body: some View {
        if offer.report != nil {
            HStack(alignment: .top, spacing: Spacing.md) {
                Image(systemName: "exclamationmark.bubble.fill").foregroundStyle(Color.whimbrelWarning)
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    Text(CrashReportCopy.title).font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelTextPrimary)
                    Text(CrashReportCopy.detail).font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelTextSecondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: Spacing.sm)
                HStack(spacing: Spacing.sm) {
                    Button(CrashReportCopy.dontAskAgain) { offer.dontAskAgain() }.buttonStyle(.whimbrelSecondary)
                    Button(CrashReportCopy.notNow) { offer.notNow() }.buttonStyle(.whimbrelSecondary)
                    Button(CrashReportCopy.send) { offer.send() }.buttonStyle(.whimbrelPrimary)
                }
            }
            .padding(.horizontal, Spacing.lg)
            .padding(.vertical, Spacing.sm)
            .background(Color.whimbrelWarning.opacity(0.12))
        }
    }
}

enum CrashReportCopy {
    static let title = String(localized: "Whimbrel closed unexpectedly last time.", comment: "Banner at the top of the main window after the app crashed. Two sentences, then three buttons.")
    static let detail = String(localized: "You can email a short report about it. It names the error and where the app stopped, with the Whimbrel, macOS and Mac model. Email addresses, meeting titles and your user name are removed. Nothing is sent unless you send the email yourself.", comment: "Second line of the crash banner. Says what the report holds and that nothing is sent automatically.")
    static let send = String(localized: "Send…", comment: "Button on the crash banner. Opens a new email with the report in it. The person reads it and sends it themselves.")
    static let notNow = String(localized: "Not now")
    static let dontAskAgain = String(localized: "Don't ask again", comment: "Button on the crash banner. Turns the crash report offer off for good.")
}
