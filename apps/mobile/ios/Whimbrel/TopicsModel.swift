import Foundation

/// Where a topic page opens in a navigation stack.
struct TopicRoute: Hashable {
    let key: String
}

/// The topic a meeting belongs to, shown as a chip on its row.
struct PhoneTopicChip: Equatable {
    let key: String
    let name: String
}

/// The Topics tab: the topic pages the computer built, the next meeting soonest first, then by name.
/// Once a computer sends summaries, the tab lists clients with their status instead (issue 1403).
@MainActor
final class TopicsModel: ObservableObject {
    @Published private(set) var topics: [PhoneTopicSnapshot] = []
    /// The Clients list, in the core's order. Empty until some row has a status: the tab then shows `topics`.
    @Published private(set) var clients: [PhoneClientThread] = []
    /// With the Clients list showing: the topics it does not list, in `topics`' order, under "Older".
    @Published private(set) var older: [PhoneTopicSnapshot] = []
    /// Notes filed under no topic, newest edit first. Empty while notes are off.
    @Published private(set) var unfiled: [PhoneNoteSummary] = []
    /// The Clients list's heading, for the word the person chose.
    @Published private(set) var heading = ""
    /// False until the first read finished, so the view can tell "loading" from "nothing".
    @Published private(set) var loaded = false
    private let defaults: UserDefaults

    init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    func reload(sync: SyncModel) async {
        let read = await sync.read { ($0.topicSnapshots(), $0.clientThreads(), $0.shownNotes().filter { $0.topicKeys.isEmpty }) }
        unfiled = read?.2 ?? []
        topics = Self.sorted(read?.0 ?? [], now: Date())
        clients = read?.1?.shown ?? []
        older = Self.older(topics, besides: clients)
        heading = PhoneWorkWord(defaults: defaults).heading
        loaded = true
    }

    /// The topics the Clients list leaves out, in the order given. None while the Clients list is not showing.
    nonisolated static func older(_ topics: [PhoneTopicSnapshot], besides clients: [PhoneClientThread]) -> [PhoneTopicSnapshot] {
        guard !clients.isEmpty else { return [] }
        let listed = Set(clients.map(\.topicKey))
        return topics.filter { !listed.contains($0.topicKey) }
    }

    /// The store's order (next meeting soonest, then name), with a next meeting that has
    /// passed since the build counted as none.
    nonisolated static func sorted(_ topics: [PhoneTopicSnapshot], now: Date) -> [PhoneTopicSnapshot] {
        let next = { (t: PhoneTopicSnapshot) in t.upcomingMeeting(now: now)?.startUnixMs ?? Int64.max }
        return topics.sorted { a, b in
            let (na, nb) = (next(a), next(b))
            return na != nb ? na < nb : a.name.lowercased() < b.name.lowercased()
        }
    }

    /// This replica's meeting id for each meeting a page's `recent` names, mapped to the first
    /// topic (in store order) that names it. A ref is the recording device and its id there,
    /// so it goes through the store's sync map rather than being compared with local ids.
    nonisolated static func chipsByMeeting(_ snapshots: [PhoneTopicSnapshot], in store: PhoneReadStore) -> [Int64: PhoneTopicChip] {
        var chips: [Int64: PhoneTopicChip] = [:]
        for snap in snapshots {
            for ref in snap.recent.compactMap(\.meeting) {
                guard let id = store.meetingId(deviceId: ref.deviceId, sourceMeetingId: ref.sourceMeetingId), chips[id] == nil else { continue }
                chips[id] = PhoneTopicChip(key: snap.topicKey, name: snap.name)
            }
        }
        return chips
    }

    /// The chip for a grouped meeting: its own id first, then the other copies of the call.
    static func chip(for meeting: PhoneMeeting, in chips: [Int64: PhoneTopicChip]) -> PhoneTopicChip? {
        if let chip = chips[meeting.id] { return chip }
        return meeting.alsoRecorded?.lazy.compactMap { chips[$0.id] }.first
    }
}

/// One topic page, with its meeting refs resolved to this replica's meeting ids.
@MainActor
final class TopicPageModel: ObservableObject {
    let key: String
    @Published private(set) var snapshot: PhoneTopicSnapshot?
    @Published private(set) var meetingIds: [PhoneMeetingRef: Int64] = [:]
    /// This topic's notes, newest edit first. Empty while notes are off.
    @Published private(set) var notes: [PhoneNoteSummary] = []
    @Published private(set) var loaded = false

    init(key: String) { self.key = key }

    func reload(sync: SyncModel) async {
        let key = key
        // No store open (not yet synced, or wiped) reads as a missing page, not as loading.
        let result = await sync.read { store -> (PhoneTopicSnapshot?, [PhoneMeetingRef: Int64], [PhoneNoteSummary]) in
            guard let snap = store.topicSnapshot(key: key) else { return (nil, [:], []) }
            // From the notes themselves: the page as the computer built it does not carry them.
            return (snap, Self.resolve(snap, in: store), store.shownNotes().filter { $0.topicKeys.contains(key) })
        }
        snapshot = result?.0
        meetingIds = result?.1 ?? [:]
        notes = result?.2 ?? []
        loaded = true
    }

    nonisolated static func resolve(_ snap: PhoneTopicSnapshot, in store: PhoneReadStore) -> [PhoneMeetingRef: Int64] {
        let refs = (snap.youOwe + snap.owedToYou + snap.done).compactMap(\.meeting) + snap.recent.compactMap(\.meeting)
        var ids: [PhoneMeetingRef: Int64] = [:]
        for ref in Set(refs) {
            if let id = store.meetingId(deviceId: ref.deviceId, sourceMeetingId: ref.sourceMeetingId) { ids[ref] = id }
        }
        return ids
    }
}

/// One open note, read again after every pull that changed something.
@MainActor
final class NoteModel: ObservableObject {
    let id: String
    @Published private(set) var note: PhoneNote?
    /// Deleted, or gone with its client, or notes are off: the screen closes.
    @Published private(set) var gone = false

    init(id: String) { self.id = id }

    func reload(sync: SyncModel) async {
        let id = id
        // No store (wiped) is a note that is gone too.
        switch await sync.read({ $0.notesEnabled() ? $0.note(id: id) : .missing }) ?? .missing {
        case .note(let read): note = read
        case .missing:
            note = nil
            gone = true
        case .failed: break
        }
    }
}

/// The words and the shape for a row of the Clients list. A color never stands alone: each status has a word and a shape.
enum ClientThreadText {
    /// "2 overdue", "Due Thu", "Waiting on them", "On track", "Quiet 14 days" or "Quiet on your computer".
    static func status(_ row: PhoneClientThread, status: PhoneClientThread.Status, calendar: Calendar = .current) -> String {
        switch status {
        case .overdue: return String(localized: "\(max(1, row.overdue)) overdue")
        case .dueSoon:
            guard let due = row.dueDate.flatMap({ weekday($0, calendar: calendar) }) else { return String(localized: "Due") }
            return String(localized: "Due \(due)")
        case .waiting: return String(localized: "Waiting on them")
        case .onTrack: return String(localized: "On track")
        case .quiet:
            if row.quietHereOnly { return String(localized: "Quiet on your computer") }
            // The core calls a client quiet after ten days.
            return String(localized: "Quiet \(row.quietDays ?? 10) days")
        }
    }

    /// "Thu" for a "YYYY-MM-DD" day; nil when it is not a date.
    static func weekday(_ iso: String, calendar: Calendar = .current) -> String? {
        let parts = iso.split(separator: "-").compactMap { Int($0) }
        guard parts.count == 3, let day = calendar.date(from: DateComponents(year: parts[0], month: parts[1], day: parts[2])) else { return nil }
        var style = Date.FormatStyle().weekday(.abbreviated)
        style.calendar = calendar
        style.timeZone = calendar.timeZone
        if let locale = calendar.locale { style.locale = locale }
        return day.formatted(style)
    }

    /// "You owe 2, Owed to you 1". Both numbers always show, also when they are 0.
    static func counts(_ row: PhoneClientThread) -> String {
        [String(localized: "You owe \(row.youOwe)"), String(localized: "Owed to you \(row.owedToYou)")].joined(separator: ", ")
    }

    /// "Next: Acme weekly".
    static func next(_ meeting: PhoneClientThread.Meeting) -> String { String(localized: "Next: \(meeting.title)") }

    /// The row as one sentence for VoiceOver: "Acme Co. 2 overdue. You owe 3, owed to you 1. Next meeting Tue, Jan 12, 10:00."
    /// A row with no status is its name.
    static func spoken(_ row: PhoneClientThread, calendar: Calendar = .current, dayTime: (Int64) -> String = TopicText.dayTime(ms:)) -> String {
        guard let status = row.status else { return row.name }
        let sentence = String(localized: "\(row.name). \(Self.status(row, status: status, calendar: calendar)). You owe \(row.youOwe), owed to you \(row.owedToYou).")
        guard let next = row.nextMeeting else { return sentence }
        return sentence + " " + String(localized: "Next meeting \(dayTime(next.startUnixMs)).")
    }

    /// The SF Symbol drawn beside the status word.
    static func symbol(_ status: PhoneClientThread.Status) -> String {
        switch status {
        case .overdue: "exclamationmark.triangle.fill"
        case .dueSoon: "clock.fill"
        case .waiting: "hourglass"
        case .onTrack: "checkmark.circle.fill"
        case .quiet: "moon.fill"
        }
    }

    /// The status color. Quiet is the secondary text color. `plain` is the High Contrast theme or the system's Increase
    /// Contrast: the other four are then the text color, and the shape and the word carry the meaning.
    static func color(_ status: PhoneClientThread.Status, plain: Bool = false) -> ThemeToken {
        if plain { return status == .quiet ? .textSecondary : .textPrimary }
        switch status {
        case .overdue: return .danger
        case .dueSoon: return .warning
        case .waiting: return .waiting
        case .onTrack: return .success
        case .quiet: return .textSecondary
        }
    }
}

/// How a topic page's dates and lines read on the phone (the Mac's `TopicDates`, in short).
enum TopicText {
    private static let iso: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()

    static func date(ms: Int64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    /// "Fri, Nov 14" (en-US), in the user's locale.
    static func day(_ d: Date) -> String { d.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day()) }

    /// "Nov 3" (en-US), in the user's locale.
    static func monthDay(ms: Int64) -> String { date(ms: ms).formatted(.dateTime.month(.abbreviated).day()) }

    /// The day for a "YYYY-MM-DD" string (the string itself if it does not parse).
    static func dayText(_ iso: String) -> String { Self.iso.date(from: iso).map(day) ?? iso }

    static func isOverdue(_ iso: String, now: Date = Date()) -> Bool { iso < Self.iso.string(from: now) }

    /// "due Fri, Nov 14", or "overdue" once the date has passed.
    static func dueText(_ iso: String) -> String {
        isOverdue(iso) ? String(localized: "overdue") : String(localized: "due \(dayText(iso))")
    }

    /// "Tue, Nov 18, 10:00"; the time follows the phone's 12/24-hour setting.
    static func dayTime(ms: Int64) -> String {
        let d = date(ms: ms)
        return "\(day(d)), \(d.formatted(.dateTime.hour().minute()))"
    }

    /// The page's lead: "SOW due Fri, Nov 14", or the next step and when it is due.
    static func lead(_ lead: PhoneTopicSnapshot.Lead) -> String {
        switch lead {
        case .date(let label, let date): "\(label) \(dayText(date))"
        case .step(let text, let due): due.map { "\(text) \(dueText($0))" } ?? text
        }
    }

    /// "1 you · 3 acme.com": the user first, then other attendees by email domain.
    static func attendees(_ next: PhoneTopicSnapshot.NextMeeting) -> String {
        var parts: [String] = []
        if next.me > 0 { parts.append(String(localized: "\(next.me) you")) }
        parts += next.attendeesByOrg.map { "\($0.count) \($0.domain)" }
        return parts.joined(separator: " · ")
    }

    /// "Built on Mike's MacBook · 5 minutes ago".
    static func footer(_ snap: PhoneTopicSnapshot, now: Date) -> String {
        let f = RelativeDateTimeFormatter()
        f.dateTimeStyle = .named
        f.unitsStyle = .full
        let when = f.localizedString(for: min(date(ms: snap.builtAtUnixMs), now), relativeTo: now)
        return String(localized: "Built on \(snap.builtBy) · \(when)")
    }
}
