import Foundation

/// A routine result's full content, read from the run's `output_json`, for the Routines list when a row is open (#1184).
/// The shapes come from core: the Daily Brief writes `digest_summary`, `open_loops` and `today_events`; EOD Recap and the
/// Weekly Digest write `summary` and `open_loops`; a custom routine writes `result`. Anything else (Reply Priorities,
/// Meeting Prep, a shape a later core adds) has no detail here and the row shows its summary line only.
public struct WRoutineRunDetail: Equatable, Sendable {
    public struct Event: Equatable, Sendable {
        public let title: String
        public let startUnixMs: Int64

        public init(title: String, startUnixMs: Int64) {
            self.title = title
            self.startUnixMs = startUnixMs
        }
    }

    /// The whole text: the summary or a custom routine's result. Empty when the run has none.
    public let text: String
    public let openLoops: [String]
    public let events: [Event]

    public init(text: String, openLoops: [String] = [], events: [Event] = []) {
        self.text = text
        self.openLoops = openLoops
        self.events = events
    }

    /// Whether there is anything past `summaryLine` to show when the row opens.
    public func addsTo(summaryLine: String) -> Bool {
        !openLoops.isEmpty || !events.isEmpty || (!text.isEmpty && text != summaryLine)
    }

    /// The detail in `outputJson`, or nil when it does not read or has no known part.
    public static func from(outputJson: String) -> WRoutineRunDetail? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(outputJson.utf8)) as? [String: Any] else { return nil }
        let text = (object["digest_summary"] as? String) ?? (object["summary"] as? String) ?? (object["result"] as? String) ?? ""
        let loops = (object["open_loops"] as? [Any] ?? []).compactMap { $0 as? String }
            .map { $0.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
        let events: [Event] = (object["today_events"] as? [Any] ?? []).compactMap { item in
            guard let e = item as? [String: Any], let title = e["title"] as? String,
                  let start = (e["start_unix_ms"] as? NSNumber)?.int64Value else { return nil }
            return Event(title: title, startUnixMs: start)
        }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty || !loops.isEmpty || !events.isEmpty else { return nil }
        return WRoutineRunDetail(text: trimmed, openLoops: loops, events: events)
    }
}
