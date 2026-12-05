import SwiftUI

/// What Today shows, read from the replica off the main thread.
@MainActor
final class TodayModel: ObservableObject {
    @Published private(set) var brief: PhoneRoutineRun?
    @Published private(set) var upNext: PhoneCalendarEvent?
    @Published private(set) var prep: PhoneMeetingPrep?
    @Published private(set) var recent: [PhoneMeeting] = []
    /// The topic each recent meeting belongs to, by this replica's meeting id.
    @Published private(set) var topicChips: [Int64: PhoneTopicChip] = [:]
    /// False until the first read finished, so the view can tell "loading" from "nothing".
    @Published private(set) var loaded = false
    /// The selected view. Held here so opening a meeting and coming back keeps it. Never saved, and
    /// leaving the app returns it to Today (`onScenePhase`).
    @Published var look = TodayModel.demoLook
    /// The last look-ahead read; shown only while its view and day are still the ones wanted.
    @Published private(set) var ahead: Ahead?
    /// The prep sheet opened from a look-ahead card.
    @Published var aheadPrep: PhoneMeetingPrep?

    /// How long an event that has started still counts as next (like the Mac).
    static let graceMs: Int64 = 15 * 60_000
    /// How many of today's events are kept, so the next one can take over without reading the store again.
    static let candidateLimit = 50
    /// Rows read for one look-ahead day, counted before two computers' copies of a meeting become one.
    nonisolated static let lookLimit = 200
    /// Today's events from 15 minutes ago to midnight, each with its prep, as of the last read.
    private var candidates: [(event: PhoneCalendarEvent, prep: PhoneMeetingPrep?)] = []

    private struct Snapshot {
        let runs: [PhoneRoutineRun]
        let candidates: [(event: PhoneCalendarEvent, prep: PhoneMeetingPrep?)]
        let meetings: [PhoneMeeting]
        let chips: [Int64: PhoneTopicChip]
    }

    /// The newest successful Daily Brief run dated today, from any device.
    static func briefRun(from runs: [PhoneRoutineRun], now: Date, calendar: Calendar) -> PhoneRoutineRun? {
        let start = calendar.startOfDay(for: now)
        guard let end = calendar.date(byAdding: .day, value: 1, to: start) else { return nil }
        let startMs = Int64(start.timeIntervalSince1970 * 1000)
        let endMs = Int64(end.timeIntervalSince1970 * 1000)
        return runs
            .filter { $0.routineName == "Daily Brief" && $0.status == "success" && $0.ranAtUnixMs >= startMs && $0.ranAtUnixMs < endMs }
            .max { $0.ranAtUnixMs < $1.ranAtUnixMs }
    }

    /// The event's brief under core's per-occurrence key (`<event id>@<start unix ms>`; a
    /// recurring meeting's occurrences share their id), else under the bare id (older briefs).
    nonisolated static func prep(for event: PhoneCalendarEvent, in store: PhoneReadStore) -> PhoneMeetingPrep? {
        store.prep(eventId: "\(event.externalId)@\(event.startUnixMs)") ?? store.prep(eventId: event.externalId)
    }

    func reload(sync: SyncModel, now: Date, calendar: Calendar) async {
        func ms(_ date: Date) -> Int64 { Int64(date.timeIntervalSince1970 * 1000) }
        // Like the Mac: an event that started up to 15 minutes ago still counts as next.
        let from = ms(now.addingTimeInterval(-15 * 60))
        let endOfToday = calendar.date(byAdding: .day, value: 1, to: calendar.startOfDay(for: now)) ?? now.addingTimeInterval(86_400)
        let snapshot = await sync.read { store -> Snapshot in
            let events = store.upcomingEvents(fromUnixMs: from, untilUnixMs: ms(endOfToday), limit: Self.candidateLimit)
            return Snapshot(
                runs: store.routineRuns(limit: 50),
                candidates: events.map { ($0, Self.prep(for: $0, in: store)) },
                meetings: store.recentMeetings(limit: 10),
                chips: TopicsModel.chipsByMeeting(store.topicSnapshots(), in: store)
            )
        }
        if let snapshot {
            brief = Self.briefRun(from: snapshot.runs, now: now, calendar: calendar)
            candidates = snapshot.candidates
            advance(now: now)
            recent = snapshot.meetings
            topicChips = snapshot.chips
        } else {
            brief = nil; candidates = []; upNext = nil; prep = nil; recent = []; topicChips = [:]
        }
        loaded = true
    }

    /// Reads a look-ahead view, one query per day so a busy stretch cuts no day short, each meeting with its
    /// prep and "Last time". Publishes nothing while the store cannot be read, or when any day's read fails.
    func reloadAhead(sync: SyncModel, look: Look, today: Date, calendar: Calendar) async {
        let start = calendar.startOfDay(for: today)
        let days = LookAhead.days(look, today: start, calendar: calendar)
        let read = await sync.read { store -> [Date: [LookMeeting]]? in
            var byDay: [Date: [LookMeeting]] = [:]
            for day in days {
                let bounds = LookAhead.bounds(day, calendar: calendar)
                guard let events = store.readUpcomingEvents(fromUnixMs: bounds.from, untilUnixMs: bounds.until, limit: Self.lookLimit) else { return nil }
                byDay[day] = Self.lookMeetings(events, in: store)
            }
            return byDay
        }
        guard let read = read ?? nil else {
            ahead = nil
            return
        }
        let shown = LookAhead.shown(days, byDay: read.mapValues { $0.map(\.event) }, calendar: calendar)
        ahead = Ahead(look: look, today: start, days: shown.map { LookDay(date: $0, meetings: read[$0] ?? []) })
    }

    /// One card per meeting, soonest first as given. Rows with the same start (to the second) and title
    /// (trimmed, ignoring case) are one meeting sent by more than one computer.
    private nonisolated static func lookMeetings(_ events: [PhoneCalendarEvent], in store: PhoneReadStore) -> [LookMeeting] {
        var order: [String] = []
        var groups: [String: [PhoneCalendarEvent]] = [:]
        for event in events {
            let key = "\(event.startUnixMs / 1000)|\(event.title.trimmingCharacters(in: .whitespacesAndNewlines).lowercased())"
            if groups[key] == nil { order.append(key) }
            groups[key, default: []].append(event)
        }
        return order.map { key in
            let rows = (groups[key] ?? []).sorted { ($0.rowId ?? 0) > ($1.rowId ?? 0) }
            let event = rows[0]
            // The brief is stored under the id of the computer that wrote it, which may be another row's.
            let preps = rows.lazy.compactMap { prep(for: $0, in: store) }
            return LookMeeting(id: key, event: event, prep: preps.first { $0.brief != nil },
                               last: store.lastRecording(title: event.title, beforeMs: event.startUnixMs, attendees: event.attendees))
        }
    }

    /// Leaving the app ends a look ahead. Inactive (the notification shade, the app switcher, a system
    /// sheet) is not leaving; the background is.
    func onScenePhase(_ phase: ScenePhase) {
        guard phase == .background else { return }
        look = .today
        aheadPrep = nil
    }

    /// Demo screenshots only: `-WhimbrelDemoLook tomorrow|thisWeek|nextWeek` starts on that view.
    nonisolated static var demoLook: Look {
        #if DEBUG
        let args = ProcessInfo.processInfo.arguments
        if let flag = args.firstIndex(of: "-WhimbrelDemoLook"), args.indices.contains(flag + 1), let look = Look(rawValue: args[flag + 1]) {
            return look
        }
        #endif
        return .today
    }

    /// Re-picks the next meeting from what is already loaded (no store read): the first event that has not
    /// started more than 15 minutes ago. Driven by the clock, never by a sync.
    func advance(now: Date) {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        let pick = candidates.first { $0.event.startUnixMs >= nowMs - Self.graceMs }
        if pick?.event.externalId != upNext?.externalId || pick?.event.startUnixMs != upNext?.startUnixMs {
            upNext = pick?.event
            prep = pick?.prep
        }
    }

    /// Seconds until Today next needs to look at the clock: a minute at most (relative times), sooner when the
    /// shown meeting stops counting as next before then.
    nonisolated static func tickSeconds(upNextStartMs: Int64?, now: Date) -> Double {
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        var wait: Double = 60
        if let start = upNextStartMs { wait = min(wait, Double(start + graceMs - nowMs) / 1000) }
        return max(1, wait)
    }
}
