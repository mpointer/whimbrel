import Foundation

// Custom routines: core's codes, what core is sent, and every word the custom routine views show, with English defaults that
// are the catalog keys (the app fills each from its string catalog). Kept apart from the views so the user-facing text check
// can exempt this file, as it does the other strings files.

// MARK: Model

/// A source a custom routine may read; the raw values are core's codes (`memory::custom_routine::CustomSource`).
public enum WCustomSource: String, CaseIterable, Sendable {
    case meetings
    case transcripts
    case calendar
    case routineResults = "routine_results"
    case capturedNotes = "captured_notes"
    case gmail
}

/// How far back a run reads; core's codes.
public enum WCustomWindow: String, CaseIterable, Sendable {
    case sinceLastRun = "since_last_run"
    case lastDay = "last_day"
    case lastWeek = "last_week"
}

/// When a custom routine runs; core's cadence kinds.
public enum WCustomCadenceKind: String, CaseIterable, Sendable {
    case daily
    case weekdays
    case weekly
    case afterMeeting = "after_meeting"
}

/// What the sheet edits. Weekdays are ISO numbers: 1 is Monday and 7 is Sunday.
public struct WCustomRoutineDraft: Equatable, Sendable {
    public var name: String
    public var instructions: String
    public var cadence: WCustomCadenceKind
    public var days: Set<Int>
    public var weeklyDay: Int
    /// "HH:MM". Not used after each meeting.
    public var time: String
    public var sources: Set<WCustomSource>
    public var window: WCustomWindow
    public var notify: Bool
    /// May propose an email draft, which waits in Pending Approvals; the person opens it in Gmail and sends it themselves.
    public var proposeGmailDraft: Bool
    public var enabled: Bool

    /// Captured notes and Gmail are off unless chosen (owner decision 5).
    public static let defaultSources: Set<WCustomSource> = [.meetings, .transcripts, .calendar, .routineResults]

    public init(
        name: String = "", instructions: String = "", cadence: WCustomCadenceKind = .daily, days: Set<Int> = [1, 2, 3, 4, 5],
        weeklyDay: Int = 5, time: String = "09:00", sources: Set<WCustomSource> = WCustomRoutineDraft.defaultSources,
        window: WCustomWindow = .sinceLastRun, notify: Bool = true, proposeGmailDraft: Bool = false, enabled: Bool = true
    ) {
        self.name = name
        self.instructions = instructions
        self.cadence = cadence
        self.days = days
        self.weeklyDay = weeklyDay
        self.time = time
        self.sources = sources
        self.window = window
        self.notify = notify
        self.proposeGmailDraft = proposeGmailDraft
        self.enabled = enabled
    }
}

/// What core's `whimbrel_routine_custom_save` reads (`CustomRoutineInput`).
public struct WCustomRoutineInput: Encodable, Equatable, Sendable {
    public struct Cadence: Encodable, Equatable, Sendable {
        public let kind: String
        public var days: [Int]?
        public var day: Int?
    }

    public let name: String
    public let instructions: String
    public let cadence: Cadence
    public let scheduleHhmm: String
    public let sources: [String]
    public let window: String
    public let notify: Bool
    public let proposeGmailDraft: Bool
    public let enabled: Bool

    enum CodingKeys: String, CodingKey {
        case name, instructions, cadence, sources, window, notify, enabled
        case scheduleHhmm = "schedule_hhmm"
        case proposeGmailDraft = "propose_gmail_draft"
    }

    public func json() -> String? {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(self)).flatMap { String(data: $0, encoding: .utf8) }
    }
}

// MARK: Labels

public struct WCustomRoutineLabels: Sendable {
    public var newRoutine = "New routine"
    public var editRoutine = "Edit routine"
    public var name = "Name"
    public var instructions = "Instructions"
    public var instructionsPlaceholder = "For example: list every task I agreed to do this week, with who asked and when it is due."
    public var whenItRuns = "When it runs"
    public var everyDay = "Every day"
    public var onChosenDays = "On chosen days"
    public var onceAWeek = "Once a week"
    public var afterEachMeeting = "After each meeting"
    public var days = "Days"
    public var day = "Day"
    public var at = "At"
    public var timePlaceholder = "HH:MM"
    public var whatItReads = "What it reads"
    public var meetings = "Meetings and their summaries"
    public var transcripts = "Transcripts"
    public var calendar = "Calendar events"
    public var routineResults = "Past routine results"
    public var capturedNotes = "Captured notes (screen activity)"
    public var gmail = "Gmail threads"
    public var howFarBack = "How far back"
    public var sinceLastRun = "Since the last run"
    public var lastDay = "The last day"
    public var lastWeek = "The last 7 days"
    public var readsThatMeetingOnly = "Reads that meeting only."
    public var notify = "Notify me when it runs"
    public var proposeDraft = "Propose an email draft"
    public var proposeDraftNote = "Each draft waits in Pending Approvals. You open it in Gmail and send it yourself. Whimbrel never sends it."
    public var cancel = "Cancel"
    public var save = "Save routine"
    public var pickSource = "Pick at least one thing to read."
    public var nameEmpty = "Give the routine a name."
    public var nameTooLong = "Use a shorter name."
    public var instructionsEmpty = "Say what the routine should do."
    public var instructionsTooLong = "Use shorter instructions."
    public var badTime = "Use a time like 08:30."
    public var badDays = "Pick at least one day."
    /// The lower-case forms the reads line lists.
    public var sourceInList: @Sendable (WCustomSource) -> String = { source in
        switch source {
        case .meetings: "meetings and their summaries"
        case .transcripts: "transcripts"
        case .calendar: "calendar events"
        case .routineResults: "past routine results"
        case .capturedNotes: "captured notes"
        case .gmail: "Gmail threads"
        }
    }
    public var windowInLine: @Sendable (WCustomWindow?) -> String = { window in
        switch window {
        case .sinceLastRun: "since the last run"
        case .lastDay: "from the last day"
        case .lastWeek: "from the last 7 days"
        case nil: "for that meeting only"
        }
    }
    /// "Each run reads meetings and their summaries and transcripts, since the last run."
    public var readsLine: @Sendable (_ sources: String, _ window: String) -> String = { "Each run reads \($0), \($1)." }
    /// Joins the sources in the person's language ("a, b and c").
    public var list: @Sendable ([String]) -> String = { items in
        guard items.count > 1 else { return items.first ?? "" }
        return items.dropLast().joined(separator: ", ") + " and " + (items.last ?? "")
    }
    public var hostedNote: @Sendable (_ provider: String) -> String = { "This routine sends what it reads to \($0) each time it runs." }
    /// The full weekday name for an ISO weekday.
    public var weekdayName: @Sendable (Int) -> String = { ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"][max(1, min(7, $0)) - 1] }
    /// The short weekday name for an ISO weekday.
    public var weekdayShort: @Sendable (Int) -> String = { ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][max(1, min(7, $0)) - 1] }
    /// "HH:MM" as the person reads a time.
    public var time: @Sendable (String) -> String = { $0 }
    public var everyDayAt: @Sendable (_ time: String) -> String = { "Every day at \($0)" }
    public var daysAt: @Sendable (_ days: String, _ time: String) -> String = { "\($0) at \($1)" }
    public var weeklyAt: @Sendable (_ day: String, _ time: String) -> String = { "Every \($0) at \($1)" }
    /// The order weekdays are shown in, ISO numbers. The app passes the locale's first day.
    public var weekOrder: [Int] = [1, 2, 3, 4, 5, 6, 7]

    public init() {}
}

/// The words of the custom routine rows, here and in Settings.
public struct WRoutineActionLabels: Sendable {
    public var runNow = "Run now"
    public var running = "Running"
    public var edit = "Edit"
    public var delete = "Delete"
    public var off = "Off"
    public var cancel = "Cancel"
    public var deleteConfirm = "Delete routine"
    public var deleteBody = "Past results stay in the Routines inbox until you delete them."
    public var deleteTitle: @Sendable (String) -> String = { "Delete \($0)?" }
    public var runNowName: @Sendable (String) -> String = { "Run \($0) now" }
    public var editName: @Sendable (String) -> String = { "Edit \($0)" }
    public var deleteName: @Sendable (String) -> String = { "Delete \($0)" }
    public init() {}
}

// MARK: Email draft (Pending Approvals)

/// A custom routine's proposed email (Mike 2026-11-30: "Draft in Whimbrel, Open in Gmail"). Whimbrel never sends it and
/// never saves it to Gmail: Open in Gmail fills in a new email in the browser and the person sends it themselves.
public enum WEmailDraft {
    /// Gmail's compose page with the fields filled in. Every value is percent-encoded, including `&`, `=`, `+` and `#`.
    public static func gmailComposeURL(to: String, subject: String, body: String) -> URL? {
        var allowed = CharacterSet.alphanumerics.intersection(CharacterSet(charactersIn: Unicode.Scalar(0)..<Unicode.Scalar(128)))
        allowed.insert(charactersIn: "-._~")
        func enc(_ s: String) -> String { s.addingPercentEncoding(withAllowedCharacters: allowed) ?? "" }
        return URL(string: "https://mail.google.com/mail/?view=cm&fs=1&to=\(enc(to))&su=\(enc(subject))&body=\(enc(body))")
    }

    /// "To: ...\nSubject: ...\n\nbody", for Copy. `toLabel` and `subjectLabel` are in the person's language.
    public static func clipboardText(to: String, subject: String, body: String, toLabel: String = "To", subjectLabel: String = "Subject") -> String {
        "\(toLabel): \(to)\n\(subjectLabel): \(subject)\n\n\(body)"
    }
}
