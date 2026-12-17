import Foundation

/// "This device is attending this meeting" marker, shared between devices.
struct AwayMark: Codable, Equatable {
    let title: String
    let startMs: Int64
    let atMs: Int64
}

/// "Skip this meeting" (or un-skip) decision. The newest `setAtMs` wins.
struct AwaySkip: Codable, Equatable {
    let title: String
    let startMs: Int64
    let setAtMs: Int64
    let skip: Bool
}

enum AwayStandAside: String {
    case attendingElsewhere = "attending_elsewhere"
    case skipped
}

/// Pure logic for Away Mode presence across devices. No meeting titles are logged.
enum AwayPresence {
    static let attendingPrefix = "away.attending."
    static let skipPrefix = "away.skip."
    static let matchToleranceMs: Int64 = 60_000
    static let expiryMs: Int64 = 12 * 3_600_000

    static func marks(_ json: String) -> [AwayMark] { decode(json) }
    static func skips(_ json: String) -> [AwaySkip] { decode(json) }

    private static func decode<T: Decodable>(_ json: String) -> [T] {
        guard let data = json.data(using: .utf8),
              let list = try? JSONDecoder().decode([T].self, from: data) else { return [] }
        return list
    }

    static func json<T: Encodable>(_ list: [T]) -> String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys, .withoutEscapingSlashes]
        guard let data = try? encoder.encode(list), let s = String(data: data, encoding: .utf8) else { return "[]" }
        return s
    }

    static func sameMeeting(_ aTitle: String, _ aStartMs: Int64, _ bTitle: String, _ bStartMs: Int64) -> Bool {
        guard aTitle == bTitle else { return false }
        // A synced value can hold any Int64: a difference that overflows is far apart, never a trap.
        let (diff, overflow) = aStartMs.subtractingReportingOverflow(bStartMs)
        return !overflow && diff.magnitude <= UInt64(matchToleranceMs)
    }

    static func adding(_ mark: AwayMark, to json: String, nowMs: Int64) -> String {
        var list = marks(json).filter {
            $0.atMs >= nowMs - expiryMs && !sameMeeting($0.title, $0.startMs, mark.title, mark.startMs)
        }
        list.append(mark)
        return Self.json(list)
    }

    static func adding(_ skip: AwaySkip, to json: String, nowMs: Int64) -> String {
        var list = skips(json).filter {
            $0.startMs >= nowMs - expiryMs && !sameMeeting($0.title, $0.startMs, skip.title, skip.startMs)
        }
        list.append(skip)
        return Self.json(list)
    }

    static func standAside(title: String, startMs: Int64, attending: [String], skips skipLists: [String],
                           nowMs: Int64) -> AwayStandAside? {
        let deciding = skipLists.flatMap { skips($0) }
            .filter { sameMeeting($0.title, $0.startMs, title, startMs) && $0.startMs >= nowMs - expiryMs }
            .max { a, b in a.setAtMs != b.setAtMs ? a.setAtMs < b.setAtMs : (!a.skip && b.skip) }
        if deciding?.skip == true { return .skipped }
        let attendingElsewhere = attending.flatMap { marks($0) }.contains {
            $0.atMs >= nowMs - expiryMs && sameMeeting($0.title, $0.startMs, title, startMs)
        }
        return attendingElsewhere ? .attendingElsewhere : nil
    }
}
