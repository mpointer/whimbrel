import AppKit
import SwiftUI
import WhimbrelUI

/// What Home reads besides `TodayContent`: today's memory blocks. Loaded by `TodayView`.
struct HomeRedesignData: Equatable {
    var blocks: [CoreDayBlock] = []

    static func == (a: HomeRedesignData, b: HomeRedesignData) -> Bool {
        a.blocks.map(\.startUnixMs) == b.blocks.map(\.startUnixMs) && a.blocks.map(\.endUnixMs) == b.blocks.map(\.endUnixMs)
    }
}

/// The shell talks to the Home view through this: Home says which parts of the line exist (the sidebar's Thread list), and
/// the sidebar says which one to scroll to.
@MainActor
final class HomeRedesignBridge: ObservableObject {
    @Published private(set) var thread: [WHomeThreadEntry] = []
    @Published private(set) var scroll: WHomeScroll?
    /// Names from the attendees of recent meetings, for the People chip.
    @Published private(set) var people: [String] = []

    func setPeople(_ names: [String]) { if names != people { people = names } }

    func setThread(_ entries: [WHomeThreadEntry]) { if entries != thread { thread = entries } }
    func scrollTo(_ id: String) { scroll = WHomeScroll(id: id, count: (scroll?.count ?? 0) + 1) }
}

private struct HomeBridgeKey: EnvironmentKey { static let defaultValue: HomeRedesignBridge? = nil }
private struct HomeScrollKey: EnvironmentKey { static let defaultValue: WHomeScroll? = nil }

extension EnvironmentValues {
    var homeBridge: HomeRedesignBridge? {
        get { self[HomeBridgeKey.self] }
        set { self[HomeBridgeKey.self] = newValue }
    }
    var homeScroll: WHomeScroll? {
        get { self[HomeScrollKey.self] }
        set { self[HomeScrollKey.self] = newValue }
    }
}

/// `TodayContent` (and the new reads) to the `WHomeModel` the WhimbrelUI Home draws. Pure apart from app
/// names, which come from the system. Home draws only what `TodayContent` already holds; nothing is fetched here.
enum HomeRedesignAdapter {
    // MARK: Ids

    static func eventId(_ id: String) -> String { "e:" + id }
    static func heldId(_ id: Int64) -> String { "h:" + String(id) }

    static func parseHeld(_ id: String) -> Int64? { id.hasPrefix("h:") ? Int64(id.dropFirst(2)) : nil }
    static func parseEvent(_ id: String) -> String? { id.hasPrefix("e:") ? String(id.dropFirst(2)) : nil }

    /// `AppState.awaySkipResolver`'s answer as the row's menu state: nil hides the item.
    static func awaySkip(_ skipped: Bool?) -> WAwaySkip? { skipped.map { $0 ? .skipped : .canSkip } }

    // MARK: Apps

    private static var names: [String: String] = [:]

    /// The name a person knows an app by: the system's, else the last part of the bundle id.
    static func appName(_ bundleId: String) -> String {
        if let cached = names[bundleId] { return cached }
        var name = bundleId.split(separator: ".").last.map(String.init) ?? bundleId
        if let url = NSWorkspace.shared.urlForApplication(withBundleIdentifier: bundleId) {
            name = FileManager.default.displayName(atPath: url.path)
            if name.hasSuffix(".app") { name = String(name.dropLast(4)) }
        }
        names[bundleId] = name
        return name
    }

    static func glyph(_ bundleId: String) -> String {
        let id = bundleId.lowercased()
        let table: [(String, String)] = [
            ("mail", "envelope"), ("outlook", "envelope"), ("slack", "number"), ("excel", "tablecells"), ("numbers", "tablecells"),
            ("safari", "globe"), ("chrome", "globe"), ("firefox", "globe"), ("arc", "globe"), ("edge", "globe"),
            ("xcode", "chevron.left.forwardslash.chevron.right"), ("vscode", "chevron.left.forwardslash.chevron.right"),
            ("terminal", "terminal"), ("word", "doc.text"), ("pages", "doc.text"), ("notes", "note.text"), ("textedit", "doc.text"),
            ("zoom", "video"), ("teams", "video"), ("calendar", "calendar"), ("finder", "folder"), ("preview", "doc.richtext"),
        ]
        return table.first { id.contains($0.0) }?.1 ?? "app"
    }

    /// A steady dot color for an app, so one app always looks the same.
    static func kind(_ bundleId: String) -> WAppKind {
        let sum = bundleId.unicodeScalars.reduce(0) { ($0 &* 31 &+ Int($1.value)) & 0xFFFF }
        return WAppKind.allCases[sum % WAppKind.allCases.count]
    }

    // MARK: Blocks

    static func block(_ b: CoreDayBlock) -> WHomeBlock {
        var items: [WMemoryItem] = []
        for app in b.apps {
            let name = appName(app.appBundleId)
            if app.items.isEmpty {
                items.append(WMemoryItem(app: kind(app.appBundleId), glyph: glyph(app.appBundleId), name: name))
            }
            for title in app.items {
                items.append(WMemoryItem(
                    app: kind(app.appBundleId), glyph: glyph(app.appBundleId),
                    name: String(localized: "\(title) in \(name)", comment: "One thing Whimbrel saw on screen: a window title, then the app. For example: Pricing v3.xlsx in Excel.")))
            }
        }
        let minutes = max(1, Int(((Double(b.endUnixMs - b.startUnixMs)) / 60000).rounded()))
        let start = Date(timeIntervalSince1970: Double(b.startUnixMs) / 1000), end = Date(timeIntervalSince1970: Double(b.endUnixMs) / 1000)
        return WHomeBlock(
            id: String(b.startUnixMs), timeRange: MeetingCardModel.timeRange(start: start, end: end),
            duration: String(localized: "\(minutes) min"), items: items,
            more: b.moreApps > 0 ? String(localized: "More apps: \(b.moreApps)", comment: "Under a memory block that lists only some of the apps seen. The number is how many more.") : nil,
            openTitle: String(localized: "Open"))
    }

    /// Today's meeting intervals in ms, merged where they overlap, for cutting memory blocks around meetings.
    static func meetingIntervals(content: TodayContent, startOfDay: Date, endOfDay: Date) -> [(start: Int64, end: Int64)] {
        func ms(_ d: Date) -> Int64 { Int64(d.timeIntervalSince1970 * 1000) }
        var spans: [(Int64, Int64)] = content.events.filter { $0.startDate < endOfDay && $0.endDate > startOfDay }.map { (ms($0.startDate), ms($0.endDate)) }
        for m in content.recentMeetings where m.startUnixMs >= ms(startOfDay) && m.startUnixMs < ms(endOfDay) {
            spans.append((m.startUnixMs, max(m.startUnixMs, m.endUnixMs ?? m.startUnixMs)))
        }
        var merged: [(start: Int64, end: Int64)] = []
        for s in spans.sorted(by: { $0.0 < $1.0 }) where s.1 > s.0 {
            if let last = merged.last, s.0 <= last.end { merged[merged.count - 1].end = max(last.end, s.1) } else { merged.append((s.0, s.1)) }
        }
        return merged
    }

    // MARK: Capture state

    /// `capturing` is whether screen text is actually being saved (`ScreenTextCaptureService.isRunning`). Memory that is switched
    /// on while that is not true (the Accessibility permission is off, or capture did not start) is never called "Memory on":
    /// the old status line said "waiting for permissions" for the same facts. The menu and the shell both read this one rule.
    /// `since` is when memory was last switched on (`AppState.memoryOnSince`): a state that has not held for a few seconds is
    /// not yet called a problem (`WMemoryHold`). Nil holds nothing back.
    static func memoryState(enabled: Bool, resumeAt: Date?, now: Date, capturing: Bool = true, since: Date? = nil) -> WMemoryState {
        switch CapturePauseModel.state(captureOn: enabled, resumeAt: resumeAt) {
        case .on: return capturing ? .on : WMemoryHold.state(.onNotCapturing, since: since, now: now)
        case .paused: return .pausedUntil(CapturePauseModel.untilText(resumeAt ?? now, now: now))
        case .off: return .off
        }
    }

    static func nowLabel(_ memory: WMemoryState) -> String {
        switch memory {
        case .on: return String(localized: "Memory on", comment: "Work memory state in the sidebar footer: Whimbrel is saving context.")
        case .onNotCapturing: return String(localized: "Memory on, but not capturing", comment: "Work memory state: memory is switched on but Whimbrel is not saving text from the screen, for example because a permission is off.")
        case .off: return String(localized: "Memory off", comment: "Work memory state in the sidebar footer: Whimbrel is not saving context.")
        case .pausedUntil(let time): return String(localized: "Memory paused until \(time)", comment: "Work memory paused, as written on the memory control and the time line and as spoken. It says Memory because a recording can be paused too. The placeholder is a clock time, for example 3:10 PM.")
        }
    }

    /// The one line where blocks would be when memory is not saving, so an empty stretch is not read as nothing happening.
    static func notice(_ memory: WMemoryState) -> String? {
        switch memory {
        case .on: return nil
        case .onNotCapturing: return String(localized: "Memory is on, but screen text is not being saved.", comment: "One line on the time line of Today when memory is switched on but Whimbrel is not saving text from the screen, for example because a permission is off.")
        case .off: return String(localized: "Memory is off.", comment: "One line on the time line of Today when Whimbrel is not saving context.")
        case .pausedUntil(let time): return String(localized: "Memory is paused until \(time).", comment: "One line on the time line of Today during a timed pause. The placeholder is a clock time, for example 3:10 PM.")
        }
    }

    // MARK: Model

    /// The header search: a field when Ask can run, else a button into setup (the rule in `AskAvailability`).
    @MainActor
    static func ask(_ appState: AppState) -> WHomeAsk {
        let routing = appState.routing
        let provider = routing.defaultSelection().provider
        let hasKey = routing.hasKey(for: provider) && (provider != .openrouter || !routing.openrouterDefaultModel.isEmpty)
        if AskAvailability.askAvailable(provider: provider, localOnly: routing.localOnlyMode, hasKey: hasKey) {
            return .available(placeholder: SkinStore.shared.selected.voice.text(.askPlaceholder, name: ""))
        }
        return .needsSetup(title: String(localized: "Set up an AI provider"))
    }

    /// People from the attendees of the meetings Home already loaded (recent and today's calendar), most often met first.
    static func people(content: TodayContent, limit: Int = 30) -> [String] {
        var counts: [String: Int] = [:]
        for name in content.recentMeetings.flatMap(\.attendees) + content.events.flatMap(\.attendees) + content.upcomingWeek.flatMap(\.attendees) {
            let trimmed = name.trimmingCharacters(in: .whitespacesAndNewlines)
            if !trimmed.isEmpty, !trimmed.contains("@") { counts[trimmed, default: 0] += 1 }
        }
        return counts.sorted { ($1.value, $0.key) < ($0.value, $1.key) }.prefix(limit).map(\.key)
    }

    /// The date under "Today" in the header row.
    static func dateLine(_ now: Date) -> String { now.formatted(.dateTime.weekday(.wide).month(.wide).day()) }

    /// One row of "Yesterday" or "Last week": the meetings of that stretch, newest first; nil when it has none.
    static func history(
        id: String, title: String, from: Date, to: Date, content: TodayContent
    ) -> WHomeHistory? {
        func ms(_ d: Date) -> Int64 { Int64(d.timeIntervalSince1970 * 1000) }
        let meetings = content.recentMeetings.filter { $0.startUnixMs >= ms(from) && $0.startUnixMs < ms(to) }.sorted { $0.startUnixMs > $1.startUnixMs }
        guard let newest = meetings.first else { return nil }
        let day = Date(timeIntervalSince1970: Double(newest.startUnixMs) / 1000)
        return WHomeHistory(
            id: id, title: title, dateText: day.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day()),
            meetings: meetings.map {
                WHomeMeeting(
                    id: heldId($0.id), kind: .past, time: MeetingRowText.time($0.startUnixMs), title: $0.title, attendees: $0.attendees,
                    gist: $0.summaryTldr.map { WNoteMarkdown.firstLine($0) }.flatMap { $0.isEmpty ? nil : $0 }, openTitle: String(localized: "Open"))
            })
    }

    /// The empty state for a day with no live call and no next meeting: what is happening in one line, with its one action. The same
    /// four cases, in the same words, as the Windows app (`quietOf` in homeModel.ts). `.none` when a call is live or a meeting is next.
    static func quietHero(_ content: TodayContent, now: Date, calendar: Calendar = .current) -> WHomeHero {
        let heldToday = content.recentMeetings.contains {
            calendar.isDate(Date(timeIntervalSince1970: Double($0.startUnixMs) / 1000), inSameDayAs: now)
        }
        guard let quiet = TodayLogic.quiet(hero: content.hero, calendarGranted: content.calendarGranted, heldToday: heldToday) else { return .none }
        // Coming up is drawn right below, so the line only points at it when it has something.
        let comingUpHelp = comingUpRows(content, now: now, calendar: calendar).isEmpty ? ""
            : String(localized: "Your next meetings are under Coming up.", comment: "Today's quiet line, under 'No meetings today.' or 'Nothing else on your calendar today.', when the Coming up section below has meetings.")
        let startNote = String(localized: "Start recording")
        switch quiet {
        case .noCalendar:
            return .noCalendar(
                title: String(localized: "Nothing on today yet."), help: String(localized: "Connect a calendar to see upcoming meetings here."),
                actionTitle: String(localized: "Connect a calendar"))
        case .nothingRecorded:
            return .noMeetings(title: String(localized: "Nothing on today yet."), help: String(localized: "Start a recording to begin."), actionTitle: startNote)
        case .noMeetingsToday:
            return .noMeetings(title: String(localized: "No meetings today."), help: comingUpHelp, actionTitle: startNote)
        case .restOfDay:
            return .noMeetings(title: String(localized: "Nothing else on your calendar today."), help: comingUpHelp, actionTitle: startNote)
        }
    }

    static func model(
        content: TodayContent, data: HomeRedesignData, memory: WMemoryState, elapsedSeconds: Int?,
        now: Date, voice: SkinVoice, elements: WHomeElements,
        awaySkip: (QualifyingMeeting) -> Bool? = { _ in nil }
    ) -> WHomeModel {
        var m = WHomeModel()
        m.elements = elements
        m.load = content.recentLoaded ? .ready : .loading
        m.emptyTitle = String(localized: "Nothing on today yet.", comment: "Title of Today when there are no meetings and nothing saved yet.")

        // Hero: the next meeting (drawn in the line at its time), or the live call, or an empty state.
        var heroEventId: String?
        // The meeting the live hero shows. The ruled time line skips it, so it is not listed twice (richer skins row 6).
        var heroHeldId: Int64?
        // The live meeting, when the line still lists it (every skin but ruled): it is counted once, not as the hero too.
        var liveId: Int64?
        switch content.hero {
        case .live(let id):
            liveId = id
            if elements.timeline == .ruled { heroHeldId = id }
            m.hero = .live(title: content.recentMeetings.first { $0.id == id }?.title ?? "", elapsedSeconds: elapsedSeconds)
        case .upcoming:
            if let row = TodayRows.upNext(content) {
                heroEventId = row.event.id
                let source = content.events.first { $0.id == row.event.id }
                var facts = [WHomeFact(label: String(localized: "Time", comment: "Row label in the next meeting box on Today."), value: source.map { MeetingCardModel.timeRange(start: $0.startDate, end: $0.endDate) } ?? row.timeText)]
                if let names = source?.attendees, !names.isEmpty {
                    facts.append(WHomeFact(label: String(localized: "With", comment: "Row label in the next meeting box on Today. The people in the meeting follow."), value: names.joined(separator: ", "), people: names))
                }
                var hasBrief = false
                if case .ready = row.prep { hasBrief = true }
                m.hero = .next(WHomeMeeting(
                    id: eventId(row.event.id), kind: .upcoming, time: row.timeText,
                    timeRange: source.map { MeetingCardModel.timeRange(start: $0.startDate, end: $0.endDate) },
                    title: row.title, attendees: source?.attendees ?? [], eyebrow: row.relative,
                    startTitle: row.showsStart ? String(localized: "Start") : nil,
                    briefTitle: hasBrief ? String(localized: "Open brief") : nil, facts: facts,
                    awaySkip: source.flatMap { Self.awaySkip(awaySkip($0)) }))
            }
        case .noCalendar, .noMeetings, .none:
            m.hero = quietHero(content, now: now)
        }

        // The line, newest at the top. Later meetings above the hero, furthest ahead first; memory blocks and past meetings
        // below the now marker, newest first.
        struct Item { let start: Date; let stop: WHomeStop }
        var later: [Item] = [], earlier: [Item] = []
        var liveOnLine = false
        for entry in TodayRows.timeline(content, now: now) {
            switch entry.kind {
            case .event(let event):
                if event.id == heroEventId { continue }
                let source = content.events.first { $0.id == event.id }
                later.append(Item(start: entry.start, stop: .meeting(WHomeMeeting(
                    id: eventId(event.id), kind: entry.model.isRunning ? .running : .upcoming, time: entry.model.startText,
                    timeRange: entry.model.timeRange, title: entry.model.title, attendees: source?.attendees ?? [],
                    eyebrow: entry.model.hint ?? (entry.model.isRunning ? String(localized: "In progress") : nil),
                    startTitle: content.activeMeetingId == nil ? String(localized: "Start") : nil,
                    awaySkip: source.flatMap { Self.awaySkip(awaySkip($0)) }))))
            case .held(let id):
                if id == heroHeldId { continue }
                if id == liveId { liveOnLine = true }
                let meeting = content.recentMeetings.first { $0.id == id }
                let gist = content.processingMeetingId == id ? String(localized: "Transcribing…") : meeting?.summaryTldr.map { WNoteMarkdown.firstLine($0) }.flatMap { $0.isEmpty ? nil : $0 }
                let resumable = meeting.flatMap {
                    MeetingContinuation.resumable(meeting: $0, events: content.events, activeMeetingId: content.activeMeetingId, deviceId: content.deviceId, now: now)
                }
                let resumeTitle = resumable == nil ? nil : String(localized: "Resume recording")
                earlier.append(Item(start: entry.start, stop: .meeting(WHomeMeeting(
                    id: heldId(id), kind: .past, time: entry.model.startText, timeRange: entry.model.timeRange, title: entry.model.title,
                    attendees: meeting?.attendees ?? [], gist: gist, startTitle: resumeTitle, openTitle: String(localized: "Open")))))
            }
        }
        for b in data.blocks {
            earlier.append(Item(start: Date(timeIntervalSince1970: Double(b.startUnixMs) / 1000), stop: .memory(block(b))))
        }
        later.sort { $0.start > $1.start }
        earlier.sort { $0.start > $1.start }
        var stops = later.map(\.stop)
        stops.append(.now(time: MeetingRowText.time(now), label: nowLabel(memory)))
        if let notice = notice(memory) { stops.append(.notice(notice)) }
        stops += earlier.map(\.stop)
        m.timeline = stops

        // Below the line: Coming up first, so the next days are never pushed out of view; Recent, by day, last.
        let comingUp = comingUpRows(content, now: now)
        if !comingUp.isEmpty {
            // Owner decision: on a busy day Coming up is one line that opens, so Today's own meetings keep the space.
            let summary = todayMeetingCount(m, liveOnLine: liveOnLine) >= busyDayMeetings
                ? String(localized: "\(comingUp.count) meetings in the next 4 days", comment: "One line on a busy Today for the collapsed Coming up section. The placeholder is the number of meetings.")
                : nil
            m.sections.append(WHomeSection(kind: .week, title: String(localized: "Coming up", comment: "Section on Today: the meetings of the next few days."), rows: comingUp, summary: summary))
        }
        if content.pendingApprovalCount > 0 {
            m.sections.append(WHomeSection(kind: .approvals, title: String(localized: "Needs your decision"), rows: [
                WHomeRow(id: "approvals", title: String(localized: "\(content.pendingApprovalCount) pending approvals"), actionTitle: String(localized: "Review"))]))
        }
        if !content.followups.isEmpty {
            m.sections.append(WHomeSection(kind: .followups, title: String(localized: "Follow-ups"), rows: content.followups.map {
                WHomeRow(id: String($0.id), title: $0.text, actionTitle: String(localized: "Done"),
                         actionName: ClientThreadsAdapter.followupDoneName($0.text))
            }))
        }
        if !content.attentionThreads.isEmpty {
            m.sections.append(WHomeSection(kind: .threads, title: String(localized: "Open loops"), rows: content.attentionThreads.map {
                WHomeRow(id: String($0.id), title: $0.subject ?? $0.lastMessageFrom, actionTitle: String(localized: "Open"))
            }))
        }
        switch TodayRows.recap(content) {
        case .brief(let text, _), .digest(let text):
            m.sections.append(WHomeSection(kind: .recap, title: voice.text(.recapHeader, name: ""), rows: [WHomeRow(id: "recap", title: text)]))
        case .failed(let message, let retry):
            m.sections.append(WHomeSection(kind: .recap, title: voice.text(.recapHeader, name: ""), rows: [
                WHomeRow(id: "recap", title: message, actionTitle: retry ? String(localized: "Try again") : nil)]))
        case .none: break
        }
        let recent = recentRows(content, now: now)
        if !recent.isEmpty {
            m.sections.append(WHomeSection(kind: .recent, title: String(localized: "Recent"), rows: recent))
        }
        return m
    }

    /// How many days "Coming up" covers, today included: today's meetings are in the line, the next four here.
    static let comingUpDays = 5

    /// From this many meetings today, Coming up starts collapsed to one line.
    static let busyDayMeetings = 4

    /// Today's meetings on the page: the hero and the meetings on the line, each once. `liveOnLine`: the live hero's
    /// meeting is also a stop on the line (skins other than ruled keep it there), so the hero adds nothing more.
    static func todayMeetingCount(_ m: WHomeModel, liveOnLine: Bool = false) -> Int {
        let onLine = m.timeline.filter { if case .meeting = $0 { return true } else { return false } }.count
        switch m.hero {
        case .next: return onLine + 1
        case .live: return liveOnLine ? onLine : onLine + 1
        default: return onLine
        }
    }

    /// "Coming up": the meetings of the days after today within `comingUpDays`, each day under its heading.
    static func comingUpRows(_ content: TodayContent, now: Date, calendar: Calendar = .current) -> [WHomeRow] {
        let today = calendar.startOfDay(for: now)
        guard let end = calendar.date(byAdding: .day, value: comingUpDays, to: today) else { return [] }
        var rows: [WHomeRow] = []
        for day in TodayRows.upcomingDays(content, expanded: true, calendar: calendar) where day.id > today && day.id < end {
            for (i, row) in day.rows.enumerated() {
                rows.append(WHomeRow(id: row.id, time: row.timeText, title: row.title, detail: row.invited.isEmpty ? nil : row.invited, heading: i == 0 ? day.heading : nil))
            }
        }
        return rows
    }

    /// "Recent": the meetings before today, newest first, each day under its heading ("Yesterday", "Tue, Nov 24"), each with
    /// its first summary line and Open. The first row of a day carries the anchor the sidebar's Thread list scrolls to.
    static func recentRows(_ content: TodayContent, now: Date, calendar: Calendar = .current) -> [WHomeRow] {
        let today = calendar.startOfDay(for: now)
        let todayMs = Int64(today.timeIntervalSince1970 * 1000)
        let yesterday = calendar.date(byAdding: .day, value: -1, to: today) ?? today
        let past = content.recentMeetings.filter { $0.startUnixMs < todayMs }.sorted { $0.startUnixMs > $1.startUnixMs }
        var rows: [WHomeRow] = []
        var lastDay: Date?
        for meeting in past {
            let start = Date(timeIntervalSince1970: Double(meeting.startUnixMs) / 1000)
            let day = calendar.startOfDay(for: start)
            let first = day != lastDay
            lastDay = day
            let heading = day == yesterday ? String(localized: "Yesterday") : day.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
            let gist = meeting.summaryTldr.map { WNoteMarkdown.firstLine($0) }.flatMap { $0.isEmpty ? nil : $0 }
            rows.append(WHomeRow(
                id: heldId(meeting.id), time: MeetingRowText.time(meeting.startUnixMs), title: meeting.title, detail: gist,
                actionTitle: String(localized: "Open"),
                actionName: String(localized: "Open \(meeting.title)"),
                heading: first ? heading : nil, anchor: first ? "day-\(Int64(day.timeIntervalSince1970))" : nil))
        }
        return rows
    }

    // MARK: Filter

    static func libraryFilter(_ f: WHomeFilter, apps: [WHomeAppChoice], strings: WHomeStrings, now: Date = Date()) -> LibraryCaptureFilter {
        var out = LibraryCaptureFilter(appId: f.appId, person: f.person)
        out.appName = apps.first { $0.id == f.appId }?.name ?? f.appId.map(appName)
        if let dates = f.dates {
            let b = dates.bounds(now: now)
            out.startUnixMs = Int64(b.start.timeIntervalSince1970 * 1000)
            out.endUnixMs = Int64(b.end.timeIntervalSince1970 * 1000)
            switch dates {
            case .today: out.dateLabel = strings.today
            case .yesterday: out.dateLabel = strings.yesterday
            case .lastSevenDays: out.dateLabel = strings.lastSevenDays
            case .custom(let from, let to):
                let style = Date.FormatStyle().month(.abbreviated).day()
                out.dateLabel = "\(from.formatted(style)) - \(to.formatted(style))"
            case .exact(_, _, let title): out.dateLabel = title
            }
        }
        return out
    }
}

/// Home in the redesign: `TodayView` still owns all loading; this draws what it loaded. The header row (title, search,
/// capture state) and the filter chips are the shell's.
struct TodayHomeRedesignView: View {
    @EnvironmentObject var appState: AppState
    @Environment(\.homeBridge) private var bridge
    @Environment(\.homeScroll) private var scroll
    @Environment(\.findBridge) private var findBridge
    @Environment(\.openWindow) private var openWindow
    let content: TodayContent
    let actions: TodayActions
    let live: AnyView?
    let data: HomeRedesignData
    /// A block's Open (the Library range).
    let openBlock: (CoreDayBlock) -> Void

    /// The 30 s clock's anchor, kept so the schedule is the same value between draws.
    @State private var tickAnchor = Date()

    // Client threads (issue 1403). All of it is behind `ClientThreadsSwitch.enabled`, on since 0.9.103.
    /// The tab Home is on. Kept on this Mac.
    @State private var tab = ClientThreadsAdapter.lastTab()
    /// The rows, the open row, the filter and the clients' follow-ups. What was read last stays on screen while a newer
    /// read loads.
    @StateObject private var clients = ClientThreadsController()
    /// Counts changes to the profile, so the tab is drawn again with the word the person chose.
    @State private var wordStamp = 0
    @State private var pinned = ClientThreadsAdapter.pinned()
    /// The sections of both tabs the person closed, kept on this computer.
    @State private var closedSections = ClientThreadsAdapter.closedSections()

    private var showsClients: Bool { ClientThreadsSwitch.enabled && live == nil && tab == .clients }

    /// The end of the memory hold while it is holding (see `WMemoryHold.holdEnds`): Home redraws then, not at the next tick.
    private var memoryHoldEnd: Date? {
        guard appState.activityCaptureEnabled else { return nil }
        return WMemoryHold.holdEnds(capturing: appState.screenText.isRunning, since: appState.memoryOnSince, now: Date())
    }

    var body: some View {
        // Read so that a change of the chosen word draws the tab again.
        let _ = wordStamp
        // The clock ticks so the now marker moves and a finished meeting goes behind it.
        SwiftUI.TimelineView(WRedrawSchedule(anchor: tickAnchor, interval: 30, extra: memoryHoldEnd)) { context in
            let skin = SkinStore.shared.selected
            let content = todayContent
            let data = todayData
            let built = HomeRedesignAdapter.model(
                content: content, data: data,
                memory: HomeRedesignAdapter.memoryState(enabled: appState.activityCaptureEnabled, resumeAt: appState.captureResumeAt, now: context.date, capturing: appState.screenText.isRunning, since: appState.memoryOnSince),
                elapsedSeconds: appState.activeMeetingStartedAt.map { max(0, Int(context.date.timeIntervalSince($0))) },
                now: context.date, voice: skin.voice, elements: WHomeElements.resolve(options: skin.archetypeOptions, archetype: skin.archetype.rawValue),
                awaySkip: appState.awaySkipResolver(now: context.date))
            // With client threads, every section below the line collapses, and stays as the person left it.
            let model = ClientThreadsSwitch.enabled ? ClientThreadsAdapter.collapsing(built, closed: closedSections) : built
            let thread = model.thread(todayTitle: String(localized: "Today"), nowTime: MeetingRowText.time(context.date))
            // While a meeting records, the live meeting screen takes Home's place.
            VStack(spacing: 0) {
                // The skin's header image and badge (not while a meeting records: the live screen takes Home's place).
                if live == nil { SkinHomeImagesView() }
                // Ask on Today is the shell's one Ask bar, pinned at the foot of every main screen.
                if let live {
                    live
                } else if ClientThreadsSwitch.enabled {
                    WHomeTopBar(model: ClientThreadsAdapter.topBar(selection: tab, notesOn: NotesSwitch.enabled), actions: threadActions())
                    if tab == .clients {
                        WClientThreadsView(model: threadsModel(), actions: threadActions())
                    } else {
                        // "Show only this client" filters Today too; its chip shows everyone again.
                        if let name = onlyRow?.topic.name {
                            WThreadFilterChip(title: ClientThreadsAdapter.filterChip(name: name)) { clients.clearFilter() }
                                .frame(maxWidth: .infinity, alignment: .leading)
                                .padding(.horizontal, 28)
                                .padding(.bottom, 6)
                        }
                        WHomeView(model: model, actions: wiring(), scroll: scroll) { EmptyView() }
                    }
                } else {
                    WHomeView(model: model, actions: wiring(), scroll: scroll) { EmptyView() }
                }
            }
                .redesignThemed()
                .onAppear {
                    // The sidebar's Thread list belongs to the Today tab: the Clients tab has no time line to scroll.
                    bridge?.setThread(showsClients ? [] : thread)
                    bridge?.setPeople(HomeRedesignAdapter.people(content: content))
                    clients.attach(appState.coreStore, notesOn: NotesSwitch.enabled)
                    loadThreads()
                }
                .onChange(of: thread) { _, new in bridge?.setThread(showsClients ? [] : new) }
                .onChange(of: showsClients) { _, clients in
                    bridge?.setThread(clients ? [] : thread)
                    if clients { loadThreads() }
                }
                // The Clients tab reads again when Today does: a meeting was added, changed or deleted, a sync round
                // ended, or the day changed at midnight (the two weeks shown move with it).
                .onReceive(NotificationCenter.default.publisher(for: MeetingLifecycle.meetingsDidChange)) { _ in loadThreads() }
                .onChange(of: appState.contentSyncCoordinator.lastSyncedAt) { _, _ in loadThreads() }
                .onReceive(NotificationCenter.default.publisher(for: .NSCalendarDayChanged).receive(on: DispatchQueue.main)) { _ in loadThreads() }
                // The word for the work the person tracks changed, here or on another device: the tab's words follow.
                .onReceive(appState.profile.objectWillChange.receive(on: DispatchQueue.main)) { _ in wordStamp += 1 }
                // A note was saved, filed, unfiled or deleted: its mark and Recent notes follow.
                .onReceive(NotificationCenter.default.publisher(for: NotesSwitch.notesDidChange)) { _ in loadThreads() }
                // An entry of the Thread list chosen while Clients is showing goes to Today, where the line is.
                .onChange(of: scroll) { _, request in
                    if request != nil, ClientThreadsSwitch.enabled, tab != .today { selectTab(.today) }
                }
        }
    }

    // MARK: Client threads

    private func selectTab(_ new: WHomeTab) {
        tab = new
        UserDefaults.standard.set(new.rawValue, forKey: ClientThreadsAdapter.lastTabKey)
    }

    /// Reads the rows again on the store's queue, never the main thread. What was read last stays until this lands.
    private func loadThreads() {
        guard ClientThreadsSwitch.enabled else { return }
        Task { await clients.reload() }
    }

    /// The client both tabs are filtered to, when "Show only this client" is on.
    private var onlyRow: CoreThreadRow? {
        guard ClientThreadsSwitch.enabled, let key = clients.only else { return nil }
        return clients.threads?.threads.rows.first { $0.topic.key == key }
    }

    /// What Today draws. With the switch on, a follow-up whose meeting belongs to a client in the list shows under
    /// that client and leaves Today, and "Show only this client" keeps that client's meetings.
    private var todayContent: TodayContent {
        guard ClientThreadsSwitch.enabled, let read = clients.threads else { return content }
        var c = content
        let moved = ClientThreadsAdapter.followupsUnderClients(clients.followups, rows: read.threads.rows)
        c.followups = content.followups.filter { !moved.contains($0.id) }
        if let row = onlyRow { c = ClientThreadsAdapter.today(c, only: row.topic.key) }
        return c
    }

    private var todayData: HomeRedesignData {
        guard let row = onlyRow, let read = clients.threads else { return data }
        var d = data
        d.blocks = ClientThreadsAdapter.blocks(data.blocks, row: row, now: read.now)
        return d
    }

    private func threadsModel() -> WClientThreadsModel {
        var detail: WThreadDetail?
        if let read = clients.threads, let key = clients.openKey, let row = read.threads.rows.first(where: { $0.topic.key == key }) {
            let next = clients.detail?.row.nextMeeting ?? row.nextMeeting
            let hasBrief = next.flatMap { meeting in
                meeting.eventId.flatMap { content.prep(eventId: $0, start: Date(timeIntervalSince1970: Double(meeting.startUnixMs) / 1000)) }
            } != nil
            detail = ClientThreadsAdapter.detail(
                key: key, row: row, read: clients.detail, failed: clients.detailFailed, actionFailed: clients.actionFailed,
                followups: clients.followups, hasBrief: hasBrief, now: read.now)
        }
        var model = ClientThreadsAdapter.model(
            read: clients.threads, failed: clients.failed, pinned: pinned, next: nextLine(), only: clients.only, detail: detail,
            notes: clients.notes, notesOn: NotesSwitch.enabled, closed: closedSections)
        // Before there are named topics: today's work and some topics to name.
        let now = Date()
        let today = Calendar.current.startOfDay(for: now)
        let meetings = content.events.filter { $0.startDate >= today && $0.startDate <= now }.map(\.title)
        model.firstUse = ClientThreadsAdapter.firstUse(
            read: clients.threads, suggestions: clients.suggestions,
            todayWork: ClientThreadsAdapter.todayWork(meetings: meetings, blocks: data.blocks), failed: clients.suggestionFailed)
        return model
    }

    /// The next meeting's line on the Clients tab: the meeting Today shows as next, with its client's counts when the
    /// read knows which client it belongs to. Nil when no meeting is left today.
    private func nextLine() -> WThreadsNext? {
        guard case .upcoming = content.hero, let row = TodayRows.upNext(content) else { return nil }
        let source = content.events.first { $0.id == row.event.id }
        var hasBrief = false
        if case .ready = row.prep { hasBrief = true }
        return ClientThreadsAdapter.next(
            id: HomeRedesignAdapter.eventId(row.event.id), title: row.title, timeText: row.timeText, relative: row.relative,
            attendees: source?.attendees ?? [],
            startTitle: row.showsStart ? String(localized: "Start") : nil,
            briefTitle: hasBrief ? String(localized: "Open brief") : nil,
            eventRow: clients.threads?.threads.rows.first { $0.nextMeeting?.eventId == row.event.id })
    }

    private func threadActions() -> WClientThreadsActions {
        var a = WClientThreadsActions()
        let home = wiring()
        a.selectTab = { selectTab($0) }
        a.startRecording = actions.startNote
        a.askAboutWindow = { appState.openHotkeyPanelFromHome() }
        a.newNote = { appState.newNote() }
        a.openNote = { appState.openNote(id: $0) }
        a.startMeeting = home.startMeeting
        a.openBrief = home.openBrief
        a.openMark = { rowId, markId in
            guard let read = clients.threads else { return }
            // A note mark has no window of its own: it opens on the Notes page, by the note's id.
            if let note = ClientThreadsAdapter.noteToOpen(rowId: rowId, markId: markId, in: read.threads) {
                appState.openNote(id: note)
                return
            }
            guard let target = ClientThreadsAdapter.openTarget(rowId: rowId, markId: markId, in: read.threads) else { return }
            openWindow(id: target.window, value: target.id)
        }
        a.togglePin = { pinned = ClientThreadsAdapter.togglePin($0) }
        a.toggleSection = { closedSections = ClientThreadsAdapter.toggleSection($0) }
        a.retry = { loadThreads() }
        a.nameSuggestion = { id in if let topicId = Int64(id) { Task { await clients.nameSuggestion(topicId) } } }
        a.dismissSuggestion = { id in if let topicId = Int64(id) { Task { await clients.dismissSuggestion(topicId) } } }
        a.toggleOpen = { key in Task { await clients.toggleOpen(key) } }
        a.itemDone = { key in Task { await clients.act(itemKey: key, .done) } }
        a.itemDismiss = { key, reason in Task { await clients.act(itemKey: key, .dismiss(reason: reason)) } }
        a.itemConfirm = { key in Task { await clients.act(itemKey: key, .confirm) } }
        a.itemChangeDate = { key, date in
            guard let action = ClientThreadsAdapter.changeDate(itemKey: key, to: date, in: clients.detail) else { return }
            Task { await clients.act(itemKey: key, action) }
        }
        a.openItemSource = { key in
            guard let target = ClientThreadsAdapter.itemOpenTarget(itemKey: key, in: clients.detail) else { return }
            openWindow(id: target.window, value: target.id)
        }
        a.followupDone = { id in
            guard let id = Int64(id) else { return }
            Task { await clients.completeFollowup(id) }
        }
        a.openRowBrief = { key in
            let row = clients.detail?.row ?? clients.threads?.threads.rows.first { $0.topic.key == key }
            guard let meeting = row?.nextMeeting, let eventId = meeting.eventId,
                  let prep = content.prep(eventId: eventId, start: Date(timeIntervalSince1970: Double(meeting.startUnixMs) / 1000)) else { return }
            actions.showPrepBrief(prep.eventId)
        }
        a.openPage = { key in
            guard let id = clients.threads?.threads.rows.first(where: { $0.topic.key == key })?.topic.topicId else { return }
            appState.openTopic(id)
        }
        a.showOnly = { clients.showOnly($0) }
        a.clearFilter = { clients.clearFilter() }
        return a
    }

    private func wiring() -> WHomeActions {
        var a = WHomeActions()
        a.toggleSection = { closedSections = ClientThreadsAdapter.toggleSection($0) }
        a.startMeeting = { id in
            if let held = HomeRedesignAdapter.parseHeld(id) { actions.resumeMeeting(held) }
            if let eventId = HomeRedesignAdapter.parseEvent(id), let event = content.upcoming.first(where: { $0.id == eventId }) { actions.startMeeting(event) }
        }
        a.toggleAwaySkip = { id in
            if let eventId = HomeRedesignAdapter.parseEvent(id), let event = content.events.first(where: { $0.id == eventId }) { appState.toggleAwaySkip(for: event) }
        }
        a.openMeeting = { id in if let held = HomeRedesignAdapter.parseHeld(id) { actions.openMeeting(held) } }
        a.openBrief = { _ in
            if let row = TodayRows.upNext(content), case .ready(let prep) = row.prep { actions.showPrepBrief(prep.eventId) }
        }
        a.openLive = { if let id = content.liveMeetingId { actions.openMeeting(id) } }
        a.startNote = actions.startNote
        a.connectCalendar = actions.requestCalendar
        a.openBlock = { id in if let block = data.blocks.first(where: { String($0.startUnixMs) == id }) { openBlock(block) } }
        a.rowAction = { kind, id in
            switch kind {
            case .approvals: actions.reviewApprovals()
            case .followups: if let n = Int64(id) { actions.completeFollowup(n) }
            case .threads: if let n = Int64(id) { actions.openThread(n) }
            case .recap: actions.generateDigest()
            case .week: break
            case .recent: if let held = HomeRedesignAdapter.parseHeld(id) { actions.openMeeting(held) }
            }
        }
        a.retry = {}
        return a
    }
}
