import Foundation

// Library's Find page as plain values (docs/ui-redesign/screens/ask.md). A model says what to show; text that belongs
// to the screen arrives in it, already in the person's language. `WFindActions` says what each control does. Nothing
// here knows the app. The pure rules (how results group into days, which order a search opens on, what a finished stream does)
// live here too, so `swift test` covers them. The views are in FindViews.swift. Questions are asked in Conversations, not here.

/// An id built from a kind and a value ("day.undated"): the parts joined by a dot.
func wid(_ kind: String, _ value: Any) -> String { kind + "." + String(describing: value) }

// MARK: Kinds and opening

/// What opening a card does. The app turns each into its own window or tab.
public enum WFindOpen: Equatable, Sendable {
    case capture(Int64)
    /// The meeting's transcript at a line, `startCs` centiseconds into the meeting.
    case meetingAt(id: Int64, startCs: Int64)
    case meeting(Int64)
    case episode(Int64)
    case thread(Int64)
}

extension WSourceKind {
    /// The icon for the kind, beside its words.
    public var glyph: String {
        switch self {
        case .seenOnScreen: return "macwindow"
        case .transcriptMoment: return "waveform"
        case .slide: return "photo"
        case .email: return "envelope"
        case .episode: return "rectangle.stack"
        case .routineRun: return "bolt"
        case .meeting: return "video"
        }
    }

    /// The kind in words on a Find card, per the Find spec ("Email thread", "Automation run"). The
    /// source card elsewhere says "Email" and "Routine run" (`label(using:)`).
    public func findLabel(using strings: WStrings) -> String {
        switch self {
        case .email: return strings.find.kindEmailThread
        case .routineRun: return strings.find.kindAutomationRun
        default: return label(using: strings)
        }
    }
}

// MARK: Cards

/// One result. A card whose row is gone says so and holds no text.
public struct WFindCard: Identifiable, Equatable, Sendable {
    public var id: String
    /// What the card is, "capture-12".
    public var entityKey: String
    public var kind: WSourceKind
    public var appGlyph: String
    /// The app's name for a capture or an episode; for a transcript moment, a slide and a meeting, what they come from.
    public var appName: String?
    public var appDot: WAppKind?
    public var title: String
    public var timeMs: Int64?
    /// "Thu, Nov 12, 4:10 PM".
    public var time: String
    public var device: String?
    /// The stored text, cut to length by the core. Nil when the row is gone.
    public var text: String?
    public var speaker: String?
    /// A transcript line's place in its meeting, "14:32".
    public var lineTime: String?
    /// Why a line matched a person ("Spoken by Sam Okafor"), already in words.
    public var via: String?
    public var isGone: Bool
    /// The database could not be read just now, so what the row holds is not known. Not the same as `isGone`: nothing says the row was
    /// deleted, and the card must not say "no longer on this device".
    public var isUnreadable: Bool
    public var open: WFindOpen?
    /// Under the Open button: "Opens the saved capture".
    public var openHint: String?

    public init(
        id: String, kind: WSourceKind, appGlyph: String? = nil, appName: String? = nil, appDot: WAppKind? = nil,
        title: String, timeMs: Int64? = nil, time: String = "", device: String? = nil, text: String? = nil, speaker: String? = nil,
        lineTime: String? = nil, via: String? = nil, isGone: Bool = false, isUnreadable: Bool = false, open: WFindOpen? = nil, openHint: String? = nil
    ) {
        self.id = id
        self.entityKey = id
        self.kind = kind
        self.appGlyph = appGlyph ?? kind.glyph
        self.appName = appName
        self.appDot = appDot
        self.title = title
        self.timeMs = timeMs
        self.time = time
        self.device = device
        self.text = text
        self.speaker = speaker
        self.lineTime = lineTime
        self.via = via
        self.isGone = isGone
        self.isUnreadable = isUnreadable
        self.open = open
        self.openHint = openHint
    }
}

/// A day on the time line: its heading and the cards in it.
public struct WFindDay: Identifiable, Equatable, Sendable {
    public var id: String
    public var heading: String
    public var cards: [WFindCard]
    public init(id: String, heading: String, cards: [WFindCard]) {
        self.id = id
        self.heading = heading
        self.cards = cards
    }
}

public enum WFindOrder: String, CaseIterable, Sendable {
    case byDay, bestFirst
    /// The order name the core takes.
    public var coreName: String { self == .byDay ? "time" : "rank" }

    /// The order a new search opens on: a question ("Where is the kite festival?", "who owns the budget") opens on best matches
    /// first, since the newest row holding one of its words is rarely the answer; plain words open by day. The picker still changes it.
    public static func `default`(for words: String) -> WFindOrder {
        let w = words.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        if w.isEmpty { return .byDay }
        if w.hasSuffix("?") || w.hasSuffix("\u{FF1F}") { return .bestFirst }
        let trimmed = w.drop(while: { "\u{00BF}\u{00A1}\"'\u{201C}\u{2018}(".contains($0) })
        let first = trimmed.split(whereSeparator: { $0.isWhitespace || $0 == "," }).first.map(String.init) ?? ""
        return WFindQuestionWords.all.contains(first) ? .bestFirst : .byDay
    }
}

// MARK: Days (pure)

public enum WFindDays {
    /// Groups cards under days, in the order they come, so a newest-first list stays newest-first. A card with no time
    /// (its row is gone) goes last under `undated`. A card whose row could not be read just now has no time either, but is not gone: it
    /// goes under `unreadable` after those, so no heading says "no longer on this device" over a row nobody knows is deleted. With no
    /// `unreadable` heading it falls under `undated` as before.
    public static func group(
        _ cards: [WFindCard], today: String, yesterday: String, undated: String, unreadable: String? = nil, now: Date = Date(), calendar: Calendar = .current
    ) -> [WFindDay] {
        var order: [String] = []
        var heading: [String: String] = [:]
        var buckets: [String: [WFindCard]] = [:]
        var undatedCards: [WFindCard] = []
        var unreadableCards: [WFindCard] = []
        for card in cards {
            if card.isUnreadable, unreadable != nil { unreadableCards.append(card); continue }
            guard let ms = card.timeMs else { undatedCards.append(card); continue }
            let date = Date(timeIntervalSince1970: Double(ms) / 1000)
            let start = calendar.startOfDay(for: date)
            let key = String(Int64(start.timeIntervalSince1970))
            if buckets[key] == nil {
                order.append(key)
                heading[key] = dayHeading(date, today: today, yesterday: yesterday, now: now, calendar: calendar)
            }
            buckets[key, default: []].append(card)
        }
        var days = order.map { WFindDay(id: wid("day", $0), heading: heading[$0] ?? "", cards: buckets[$0] ?? []) }
        if !undatedCards.isEmpty { days.append(WFindDay(id: wid("day", "undated"), heading: undated, cards: undatedCards)) }
        if let unreadable, !unreadableCards.isEmpty { days.append(WFindDay(id: wid("day", "unreadable"), heading: unreadable, cards: unreadableCards)) }
        return days
    }

    /// "Today", "Yesterday", else "Tue, Nov 10" (with the year when it is not this one).
    public static func dayHeading(_ date: Date, today: String, yesterday: String, now: Date, calendar: Calendar) -> String {
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: date), to: calendar.startOfDay(for: now)).day ?? 0
        if days == 0 { return today }
        if days == 1 { return yesterday }
        let formatter = DateFormatter()
        formatter.calendar = calendar
        formatter.timeZone = calendar.timeZone
        formatter.locale = calendar.locale ?? Locale.current
        let sameYear = calendar.isDate(date, equalTo: now, toGranularity: .year)
        formatter.setLocalizedDateFormatFromTemplate(sameYear ? WFindStrings.dayTemplate : WFindStrings.dayTemplateWithYear)
        return formatter.string(from: date)
    }
}

// MARK: What a finished stream does (pure)

/// What the app does when a streamed answer ends. The same rules as today's Library, as a table the tests can read.
public enum WAskStreamEnd: Equatable, Sendable {
    /// Finalize the prepared ask with the streamed text and show the answer.
    case finalize
    /// Throw the prepared ask away and put the question back in the field. Nothing is shown.
    case discardAndRestoreQuestion
    /// Throw the prepared ask away, restore the question and show this failure.
    case failWith(WAskFailure)
    /// Nothing was ever emitted: throw the prepared ask away and answer through the blocking call. `requireLocal` is the promise
    /// the button made, and the blocking call keeps it.
    case fallBackToBlocking(requireLocal: Bool)

    public enum WAskFailure: Equatable, Sendable {
        case creditExhausted, exclusionUnreadable, providerFailure
    }

    public enum Phase: Equatable, Sendable {
        case completed, cancelled, failed
    }

    /// - hadOutput: the stream had already emitted text.
    /// - isWhimbrelAI402: the Whimbrel AI stream failed with an HTTP 402 (its credit is used up).
    /// - exclusionUnreadable: the exclusion setting could not be read, so nothing hosted went.
    public static func decide(
        phase: Phase, hadOutput: Bool, isWhimbrelAI402: Bool, exclusionUnreadable: Bool, requireLocal: Bool
    ) -> WAskStreamEnd {
        switch phase {
        case .completed: return .finalize
        case .cancelled: return .discardAndRestoreQuestion
        case .failed:
            if isWhimbrelAI402 { return .failWith(.creditExhausted) }
            if exclusionUnreadable { return .failWith(.exclusionUnreadable) }
            if hadOutput { return .failWith(.providerFailure) }
            return .fallBackToBlocking(requireLocal: requireLocal)
        }
    }

    /// Whether the stream may start at all. A button that said "on this Mac" streams only to the on-device model: a stream route to a
    /// hosted provider is then not used, and the ask goes to the blocking call with `require_local`.
    public static func mayStream(promisesLocal: Bool, streamIsOnDevice: Bool, hasStreamRoute: Bool) -> Bool {
        guard hasStreamRoute else { return false }
        return !promisesLocal || streamIsOnDevice
    }
}

// MARK: The page

public enum WFindStage: Equatable, Sendable {
    /// Nothing typed, nothing asked.
    case empty
    case searching
    case results
    case noResults
    case failed(title: String, help: String)
}

public struct WFindModel: Equatable, Sendable {
    public var stage: WFindStage = .empty
    public var query: String = ""
    /// What the filters say in words ("People: Sam Okafor, Dates: Last week"); nil when none is on.
    public var filterSummary: String?
    /// The filters in words under the field, one line each ("Meetings with Sam Okafor, and captures that mention Sam Okafor.").
    public var filterLines: [String] = []
    /// "Results: 3"; nil when there is nothing to count.
    public var countText: String?
    public var order: WFindOrder = .byDay
    public var capped: Bool = false
    public var noMeaningSearch: Bool = false
    /// Any filter is on: the page then keeps a Clear filters button.
    public var hasFilters: Bool = false
    /// Results of the current search, in the chosen order (by time, newest first, for by day).
    public var results: [WFindCard] = []
    public var mentions: [WFindCard] = []
    public var mentionsName: String?
    public var mentionsTotal: Int = 0
    public var more: Bool = false
    public var loadingMore: Bool = false

    public init() {}
}

/// What each control does. Every closure has an empty default, so a gallery needs none.
public struct WFindActions {
    public var open: (WFindOpen) -> Void = { _ in }
    public var setOrder: (WFindOrder) -> Void = { _ in }
    public var loadMore: () -> Void = {}
    public var clearFilters: () -> Void = {}
    public var retry: () -> Void = {}

    public init() {}
}

// MARK: Library views

public enum WLibraryView: String, CaseIterable, Sendable { case find, recent, episodes, digest }

/// A row of Recent or Episodes: the same card, plus the actions a meeting or an episode row keeps.
public struct WLibraryRow: Identifiable, Equatable, Sendable {
    public var id: String
    public var card: WFindCard
    /// A meeting row: its status word ("Completed") and attendee count.
    public var statusLine: String?
    public var isHidden: Bool
    public var canOpenInNewWindow: Bool
    public var canForget: Bool

    public init(id: String, card: WFindCard, statusLine: String? = nil, isHidden: Bool = false, canOpenInNewWindow: Bool = false, canForget: Bool = false) {
        self.id = id
        self.card = card
        self.statusLine = statusLine
        self.isHidden = isHidden
        self.canOpenInNewWindow = canOpenInNewWindow
        self.canForget = canForget
    }
}

public struct WLibraryListModel: Equatable, Sendable {
    public var rows: [WLibraryRow] = []
    public var isLoading: Bool = false
    public var emptyTitle: String = ""
    public var emptyHelp: String = ""
    public init() {}
}

public struct WLibraryDigestModel: Equatable, Sendable {
    public enum State: Equatable, Sendable {
        case idle(help: String)
        case generating(line: String)
        case failed(message: String)
        case ready(summary: String, openLoops: [String])
    }
    public var state: State = .idle(help: "")
    public var canGenerate: Bool = true
    public init() {}
}

public struct WLibraryActions {
    public var open: (WFindOpen) -> Void = { _ in }
    public var openInNewWindow: (String) -> Void = { _ in }
    public var forget: (String) -> Void = { _ in }
    public var generateDigest: () -> Void = {}
    public init() {}
}
