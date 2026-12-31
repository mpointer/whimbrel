import Foundation

// The Clients tab of Home as plain values (docs/superpowers/specs/2026-12-26-home-client-threads-design.md). As with
// `WHomeModel`, every word arrives in the model, already in the person's language: the app builds it from the core's
// read and wires `WClientThreadsActions` to its own functions. The views are in ClientThreadsViews.swift.

/// The two tabs of Home.
public enum WHomeTab: String, CaseIterable, Sendable { case clients, today }

/// Why a row is where it is in the list. The core decides it; the order here is the order of the list.
public enum WThreadStatus: String, CaseIterable, Sendable { case overdue, dueSoon, waiting, onTrack, quiet }

/// What a mark stands for. Each kind has its own shape.
public enum WThreadMarkKind: String, CaseIterable, Sendable { case meeting, screenWork, email, note, nextMeeting, due }

/// How close a due mark is.
public enum WThreadTone: String, Sendable { case overdue, dueSoon, later }

/// One mark on a row's lane: the things of one kind on one day.
public struct WThreadMark: Identifiable, Equatable, Sendable {
    public let id: String
    /// Days from today: negative is the past.
    public var dayOffset: Int
    public var kind: WThreadMarkKind
    /// How many things the mark stands for. From two, the number is drawn beside the shape.
    public var count: Int
    /// Due marks only.
    public var tone: WThreadTone?
    /// "Meeting: Weekly call, Wed, Jan 6": the hover help and the spoken name.
    public var spoken: String
    /// Whether choosing the mark opens something. A calendar event or an email has no page; its mark only names it.
    public var opens: Bool

    public init(id: String, dayOffset: Int, kind: WThreadMarkKind, count: Int = 1, tone: WThreadTone? = nil, spoken: String, opens: Bool = true) {
        self.id = id
        self.dayOffset = dayOffset
        self.kind = kind
        self.count = count
        self.tone = tone
        self.spoken = spoken
        self.opens = opens
    }
}

/// One client or topic: a name, a lane of marks over two weeks, and the words that say where it stands.
public struct WThreadRow: Identifiable, Equatable, Sendable {
    /// The topic's key.
    public let id: String
    public var name: String
    /// "Client", "Project": under the name. Nil draws nothing.
    public var kindLabel: String?
    public var status: WThreadStatus
    /// "1 overdue", "Due Fri", "Waiting on them", "On track", "Quiet 12 days".
    public var statusText: String
    /// Oldest first.
    public var marks: [WThreadMark]
    /// The row as one sentence, for a screen reader.
    public var spoken: String
    public var isPinned: Bool
    /// "Pin to top" or "Unpin": the row's menu entry.
    public var pinTitle: String
    /// "Not sent to hosted AI", beside the name of a client that is excluded. Nil draws nothing.
    public var badge: String?

    public init(
        id: String, name: String, kindLabel: String? = nil, status: WThreadStatus, statusText: String, marks: [WThreadMark] = [],
        spoken: String, isPinned: Bool = false, pinTitle: String, badge: String? = nil
    ) {
        self.badge = badge
        self.id = id
        self.name = name
        self.kindLabel = kindLabel
        self.status = status
        self.statusText = statusText
        self.marks = marks
        self.spoken = spoken
        self.isPinned = isPinned
        self.pinTitle = pinTitle
    }

    /// The marks a narrow window keeps: the last contact (the newest meeting or email before today), today's, and the
    /// next date ahead. Oldest first.
    public var narrowMarks: [WThreadMark] {
        let lastContact = marks.filter { $0.dayOffset < 0 && ($0.kind == .meeting || $0.kind == .email) }.max { $0.dayOffset < $1.dayOffset }
        let today = marks.filter { $0.dayOffset == 0 }
        let next = marks.filter { $0.dayOffset > 0 }.min { $0.dayOffset < $1.dayOffset }
        return ([lastContact].compactMap { $0 } + today + [next].compactMap { $0 })
    }
}

/// One thing owed, in an opened row.
public struct WThreadItem: Identifiable, Equatable, Sendable {
    /// The step's key, as the step actions take it.
    public let id: String
    public var text: String
    /// "Overdue, was due Mon, Jan 11", "Due Fri, Jan 15", "Expected Fri, Jan 15" or "No date".
    public var dateText: String
    /// Colors the date. Only overdue and due soon are colored; the words say the same.
    public var tone: WThreadTone?
    /// "Check date": the date was read from the screen and nobody confirmed it. Then Confirm is offered.
    public var checkDate: String?
    /// The meeting, email or screen it came from.
    public var sourceTitle: String
    /// Whether the source can still be opened on this Mac.
    public var sourceOpens: Bool
    /// The date the date picker starts on.
    public var due: Date?

    public init(id: String, text: String, dateText: String, tone: WThreadTone? = nil, checkDate: String? = nil, sourceTitle: String, sourceOpens: Bool = false, due: Date? = nil) {
        self.id = id
        self.text = text
        self.dateText = dateText
        self.tone = tone
        self.checkDate = checkDate
        self.sourceTitle = sourceTitle
        self.sourceOpens = sourceOpens
        self.due = due
    }
}

/// A follow-up from a meeting of this client, in an opened row.
public struct WThreadFollowup: Identifiable, Equatable, Sendable {
    public let id: String
    public var text: String
    /// "Done, Send the notes": the spoken name of its Done button.
    public var doneName: String

    public init(id: String, text: String, doneName: String) {
        self.id = id
        self.text = text
        self.doneName = doneName
    }
}

/// A reason to dismiss an item: the code the core takes and its words.
public struct WThreadReason: Identifiable, Equatable, Sendable {
    public let id: String
    public var title: String
    public init(id: String, title: String) {
        self.id = id
        self.title = title
    }
}

/// One client, opened below its row.
public struct WThreadDetail: Equatable, Sendable {
    /// The row it belongs to.
    public let id: String
    /// While `.loading` the items read last stay. `.failed` names what could not be loaded.
    public var load: WHomeLoad = .ready
    /// "Could not update that step.": the last action failed and nothing changed.
    public var actionError: String?
    public var youOweTitle = ""
    public var owedTitle = ""
    public var youOwe: [WThreadItem] = []
    public var owedToYou: [WThreadItem] = []
    /// "Nothing open.", in a column with no items.
    public var emptyText = ""
    public var followupsTitle = ""
    public var followups: [WThreadFollowup] = []
    /// "Next: Weekly call" and "Wed, Jan 13 at 2:00 PM".
    public var nextMeeting: String?
    public var nextWhen: String?
    /// "Open brief", when the next meeting has one.
    public var briefTitle: String?
    /// "Last contact Jan 12", or "Last activity Jan 12" when there was no meeting or email.
    public var lastContact: String?
    /// "4 more to review."
    public var toReview: String?
    public var openPageTitle = ""
    /// "Show only this client".
    public var showOnlyTitle = ""
    public var doneTitle = ""
    public var changeDateTitle = ""
    public var noDateTitle = ""
    public var confirmTitle = ""
    public var dismissTitle = ""
    public var cancelTitle = ""
    public var reasons: [WThreadReason] = []

    public init(id: String) { self.id = id }
}

/// Where things sit on a lane. Seven days back, seven ahead, today in the middle.
public enum WThreadLane {
    /// Days shown on each side of today.
    public static let span = 7
    /// The part of the lane's width one day takes.
    public static let dayStep = 0.066
    /// The width of the band that marks today, as a part of the lane.
    public static let todayBand = 0.07
    /// Below this width (in points, before the text scale) the lane keeps only the last contact, today and the next date.
    public static let narrowBelow: CGFloat = 700

    /// A day's place along the lane, 0 at the leading edge and 1 at the trailing edge. Days outside the window sit at its ends.
    public static func position(dayOffset: Int) -> Double {
        0.5 + Double(max(-span, min(span, dayOffset))) * dayStep
    }

    /// The same place in points from the left, mirrored for a right-to-left language so time still runs the reading way.
    public static func x(dayOffset: Int, width: CGFloat, rightToLeft: Bool) -> CGFloat {
        let p = position(dayOffset: dayOffset)
        return width * CGFloat(rightToLeft ? 1 - p : p)
    }
}

/// Moving between a row's marks with the arrow keys.
public enum WThreadKeys {
    /// The mark the keyboard is on after one press. `step` is +1 for later in time and -1 for earlier. With nothing chosen
    /// yet, later starts at the oldest mark and earlier at the newest. It stops at the ends. Nil when the row has no marks.
    public static func move(selection: Int?, step: Int, count: Int) -> Int? {
        guard count > 0 else { return nil }
        guard let selection else { return step >= 0 ? 0 : count - 1 }
        return max(0, min(count - 1, selection + step))
    }

    /// The step an arrow key means: Right is later in time, except in a right-to-left language where the lane is mirrored.
    public static func step(rightArrow: Bool, rightToLeft: Bool) -> Int {
        rightArrow != rightToLeft ? 1 : -1
    }
}

/// What a click on a row does. The marks take their own clicks.
public enum WThreadClick: Equatable, Sendable {
    /// Opens the row in place, or closes it.
    case toggle
    /// Goes to the full page.
    case page
    case nothing

    /// `count` is the system's click count: 2 on the second click of a double-click, whose first click already opened or
    /// closed the row. So a double-click goes to the page and does not also undo the first click.
    public static func meaning(count: Int) -> WThreadClick {
        switch count {
        case ...1: .toggle
        case 2: .page
        default: .nothing
        }
    }
}

/// The next meeting, at the top of the Clients tab. Not drawn when no meeting is left today.
public struct WThreadsNext: Equatable, Sendable {
    /// The meeting's id, as Home's actions take it.
    public let id: String
    /// "Next: Acme Co weekly call".
    public var title: String
    /// "2:00 PM" and "in 25 minutes", already written by the app.
    public var when: String?
    /// "with Dana, Lee +2".
    public var people: String?
    /// "You owe 2, Owed to you 1": the client's counts, when the meeting belongs to one.
    public var counts: String?
    /// "1 overdue", drawn in the danger color after the counts.
    public var overdue: String?
    public var startTitle: String?
    public var briefTitle: String?

    public init(id: String, title: String, when: String? = nil, people: String? = nil, counts: String? = nil, overdue: String? = nil, startTitle: String? = nil, briefTitle: String? = nil) {
        self.id = id
        self.title = title
        self.when = when
        self.people = people
        self.counts = counts
        self.overdue = overdue
        self.startTitle = startTitle
        self.briefTitle = briefTitle
    }
}

/// One entry of the key under the list: a shape and its name.
public struct WThreadKeyEntry: Identifiable, Equatable, Sendable {
    public var id: String { kind.rawValue }
    public var kind: WThreadMarkKind
    public var title: String
    public init(kind: WThreadMarkKind, title: String) {
        self.kind = kind
        self.title = title
    }
}

/// The tabs and the two buttons at the top of Home, on both tabs.
public struct WHomeTopBarModel: Equatable, Sendable {
    public var selection: WHomeTab
    /// The chosen word, "Clients" by default.
    public var clientsTitle: String
    public var todayTitle: String
    public var startRecordingTitle: String
    public var askWindowTitle: String
    /// "New note". Nil draws no button: notes are off.
    public var newNoteTitle: String?

    public init(
        selection: WHomeTab, clientsTitle: String, todayTitle: String, startRecordingTitle: String, askWindowTitle: String,
        newNoteTitle: String? = nil
    ) {
        self.newNoteTitle = newNoteTitle
        self.selection = selection
        self.clientsTitle = clientsTitle
        self.todayTitle = todayTitle
        self.startRecordingTitle = startRecordingTitle
        self.askWindowTitle = askWindowTitle
    }
}

/// A topic the app suggests naming, before there are named topics.
public struct WThreadSuggestion: Identifiable, Equatable, Sendable {
    public let id: String
    public let name: String

    public init(id: String, name: String) {
        self.id = id
        self.name = name
    }
}

/// The Clients tab before the person has named a topic: what they worked on today, and up to five topics to name.
/// With nothing saved yet it is one line and Start recording.
public struct WThreadsFirstUse: Equatable, Sendable {
    /// "Name what you work on and it shows here."
    public var intro: String = ""
    /// "Today", over `todayWork`.
    public var todayTitle: String = ""
    public var todayWork: [String] = []
    /// "Suggested", over `suggestions`.
    public var suggestedTitle: String = ""
    public var suggestions: [WThreadSuggestion] = []
    public var nameItTitle: String = ""
    public var notThisTitle: String = ""
    /// "Nothing saved yet.", when there is no work today and nothing to suggest. Then only this line and Start recording show.
    public var nothingSaved: String?
    public var startRecordingTitle: String = ""
    /// The last Name it or Not this failed.
    public var actionError: String?

    public init() {}
}

extension WThreadRow {
    /// The row without its marks of one kind.
    public func without(_ kind: WThreadMarkKind) -> WThreadRow {
        var row = self
        row.marks.removeAll { $0.kind == kind }
        return row
    }
}

/// One of the notes edited last, under the threads.
public struct WRecentNote: Identifiable, Equatable, Sendable {
    /// The note's id.
    public let id: String
    public let title: String
    /// "Today", or "Wed, Jan 6": when it was last edited.
    public let dayText: String

    public init(id: String, title: String, dayText: String) {
        self.id = id
        self.title = title
        self.dayText = dayText
    }
}

public struct WClientThreadsModel: Equatable, Sendable {
    /// `.failed` names what could not be loaded. While `.loading`, the rows read last stay.
    public var load: WHomeLoad = .ready
    public var next: WThreadsNext?
    /// "Clients and topics".
    public var heading: String = ""
    /// "5 open", beside the heading.
    public var openCount: String?
    /// "1 overdue", in the danger color after the count.
    public var overdueCount: String?
    public var columnName: String = ""
    public var columnLastWeek: String = ""
    public var columnToday: String = ""
    public var columnNextWeek: String = ""
    public var columnStatus: String = ""
    /// Every row, in the core's order with pinned rows moved to the top by the app.
    public var rows: [WThreadRow] = []
    public var key: [WThreadKeyEntry] = []
    public var showAllTitle: String = ""
    public var showLessTitle: String = ""
    /// The row that is open, and what it shows. One row at a time.
    public var detail: WThreadDetail?
    /// "Only Acme Co. Show everyone": the chip that clears "Show only this client". Nil when everyone is shown.
    public var filterChip: String?
    /// "Recent notes", over `recentNotes`. The section is drawn only when there are some.
    public var recentNotesTitle: String = ""
    public var recentNotes: [WRecentNote] = []
    /// The sections the person closed, by id (`threadsSection`, `notesSection`). A closed one shows only its header.
    public var closed: Set<String> = []
    /// Set while the person has no named topics: it takes the place of the list.
    public var firstUse: WThreadsFirstUse?
    /// "5": how many notes a closed Recent notes holds.
    public var recentNotesCount: String?

    public static let threadsSection = "clients.threads"
    public static let notesSection = "notes.recent"

    public init() {}

    /// How many rows the list shows before "Show all".
    public static let visibleRows = 8

    /// The rows as drawn: the first `visibleRows` until `showAll`.
    public func shownRows(showAll: Bool) -> [WThreadRow] {
        showAll ? rows : Array(rows.prefix(Self.visibleRows))
    }

    /// Whether the list has more rows than it shows at first, so "Show all" is offered.
    public var hasMoreRows: Bool { rows.count > Self.visibleRows }

    /// Pinned rows first, each group in the order it came in.
    public static func pinnedFirst(_ rows: [WThreadRow]) -> [WThreadRow] {
        rows.filter(\.isPinned) + rows.filter { !$0.isPinned }
    }
}

/// What each control of the Clients tab and of the top bar does. The app wires these to its state.
public struct WClientThreadsActions {
    public var selectTab: (WHomeTab) -> Void = { _ in }
    public var startRecording: () -> Void = {}
    public var askAboutWindow: () -> Void = {}
    public var newNote: () -> Void = {}
    /// A section's header was chosen: closes the section, or opens it again. The section's id.
    public var toggleSection: (String) -> Void = { _ in }
    /// Name it and Not this on a suggested topic: the suggestion's id.
    public var nameSuggestion: (String) -> Void = { _ in }
    public var dismissSuggestion: (String) -> Void = { _ in }
    /// One of the recent notes was chosen: the note's id.
    public var openNote: (String) -> Void = { _ in }
    /// The next meeting's Start and Open brief, by the meeting's id.
    public var startMeeting: (String) -> Void = { _ in }
    public var openBrief: (String) -> Void = { _ in }
    /// A mark was chosen: the row's id, then the mark's.
    public var openMark: (String, String) -> Void = { _, _ in }
    public var togglePin: (String) -> Void = { _ in }
    public var retry: () -> Void = {}
    /// A row was clicked, or Return was pressed on it: opens the row in place, or closes it. The row's id.
    public var toggleOpen: (String) -> Void = { _ in }
    /// Item actions, by the item's id. Dismiss also takes the reason's code; the date is nil for "No date".
    public var itemDone: (String) -> Void = { _ in }
    public var itemDismiss: (String, String) -> Void = { _, _ in }
    public var itemChangeDate: (String, Date?) -> Void = { _, _ in }
    public var itemConfirm: (String) -> Void = { _ in }
    public var openItemSource: (String) -> Void = { _ in }
    public var followupDone: (String) -> Void = { _ in }
    /// The open row's next meeting brief, a row's full page (also a double-click on the row), and the filter. Each takes
    /// the row's id.
    public var openRowBrief: (String) -> Void = { _ in }
    public var openPage: (String) -> Void = { _ in }
    public var showOnly: (String) -> Void = { _ in }
    public var clearFilter: () -> Void = {}

    public init() {}
}
