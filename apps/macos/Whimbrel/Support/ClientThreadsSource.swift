import Foundation

// Where the Clients tab of Home (issue 1403) gets its rows: the core's `whimbrel_client_threads_json`, in the JSON shape
// the build plan fixes (docs/superpowers/plans/2026-12-27-home-client-threads.md). The switch is `ClientThreadsSwitch`
// (CoreBridge.swift), the one place the Mac asks whether the feature is on.

// MARK: The read, as the core returns it (decoded with `.convertFromSnakeCase`)

struct CoreClientThreads: Decodable, Equatable {
    /// 0 is the first-use state.
    let namedTopics: Int64
    /// Every qualifying topic, already in order.
    let rows: [CoreThreadRow]
}

struct CoreThreadRow: Decodable, Equatable {
    let topic: TopicRef
    /// customer, product, project or subject.
    let kind: String?
    /// overdue, due_soon, waiting, on_track or quiet.
    let status: String
    let overdue: Int64
    /// The earliest counted date from today on, YYYY-MM-DD.
    let dueDate: String?
    let quietDays: Int64?
    let quietHereOnly: Bool
    let youOwe: Int64
    let owedToYou: Int64
    let toReview: Int64
    let excluded: Bool
    let nextMeeting: CoreThreadMeeting?
    let lastContactUnixMs: Int64?
    let lastActivityUnixMs: Int64?
    /// Oldest first.
    let marks: [CoreThreadMark]
}

struct CoreThreadMeeting: Decodable, Equatable {
    let title: String
    let startUnixMs: Int64
    let eventId: String?
}

struct CoreThreadMark: Decodable, Equatable {
    /// The local date, YYYY-MM-DD.
    let day: String
    /// meeting, screen_work, email, note, next_meeting or due.
    let kind: String
    let count: Int64
    let atUnixMs: Int64
    /// The newest of them.
    let title: String
    let open: TopicOpenTarget?
    let noteId: String?
    /// Due marks only: overdue, due_soon or later.
    let tone: String?
}

/// One client opened: its row, and the counted items each way.
struct CoreClientThreadDetail: Decodable, Equatable {
    let row: CoreThreadRow
    let youOwe: [CoreThreadItem]
    let owedToYou: [CoreThreadItem]
}

struct CoreThreadItem: Decodable, Equatable {
    /// For the step actions.
    let key: String
    let text: String
    /// mine or owed.
    let direction: String
    /// YYYY-MM-DD.
    let dueDate: String?
    /// overdue, due_soon, later, check or none.
    let dueState: String
    let sourceKind: String
    let sourceTitle: String
    let open: TopicOpenTarget?
    let askedAtUnixMs: Int64
}

/// An open follow-up and the topic its meeting belongs to, if any.
struct ClientFollowup: Equatable {
    let id: Int64
    let text: String
    let topicKey: String?
}

// MARK: The source

enum ClientThreadsSource {
    /// What Home draws from: the rows, and the moment they are true for.
    struct Read: Equatable {
        var threads: CoreClientThreads
        var now: Date
    }

    static func decode(_ json: String) -> CoreClientThreads? {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try? decoder.decode(CoreClientThreads.self, from: Data(json.utf8))
    }

    static func decodeDetail(_ json: String) -> CoreClientThreadDetail? {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try? decoder.decode(CoreClientThreadDetail.self, from: Data(json.utf8))
    }

    /// The rows for Home, from the core. Nil when they could not be read. Call it on the store's queue, never the main thread.
    static func load(store: CoreMemoryStore, calendar: Calendar = .current) -> Read? {
        let now = now(calendar: calendar)
        let (start, end) = window(now: now, calendar: calendar)
        guard let threads = store.clientThreads(startUnixMs: start, endUnixMs: end) else { return nil }
        return Read(threads: threads, now: now)
    }

    /// What the read covers: from local midnight seven days ago to the local end of the day seven days ahead.
    static func window(now: Date, calendar: Calendar) -> (startUnixMs: Int64, endUnixMs: Int64) {
        let today = calendar.startOfDay(for: now)
        let start = calendar.date(byAdding: .day, value: -7, to: today) ?? today
        let end = calendar.date(byAdding: .day, value: 8, to: today) ?? today
        return (Int64(start.timeIntervalSince1970 * 1000), Int64(end.timeIntervalSince1970 * 1000) - 1)
    }

    /// The moment the rows are true for. With WHIMBREL_CLIENT_THREADS set to "fixture" the core returns made-up rows
    /// written around Wednesday, January 13, 2027, so that day stands in for today while they are shown.
    static func now(calendar: Calendar = .current, variable: String? = ProcessInfo.processInfo.environment["WHIMBREL_CLIENT_THREADS"]) -> Date {
        guard ClientThreadsSwitch.enabled, variable == "fixture" else { return Date() }
        return madeUpNow(calendar: calendar)
    }

    static func madeUpNow(calendar: Calendar = .current) -> Date {
        ClientThreadsAdapter.gregorian(calendar).date(from: DateComponents(year: 2027, month: 1, day: 13, hour: 13, minute: 35)) ?? Date()
    }
}

// MARK: What the Clients tab holds

/// The store calls the Clients tab makes. `CoreMemoryStore` is the real one; the tests use one in memory.
protocol ClientThreadsBackend: AnyObject {
    func clientThreadsRead() -> ClientThreadsSource.Read?
    func clientThreadDetail(topicId: Int64) -> CoreClientThreadDetail??
    func topicStepAction(key: String, action: TopicStepAction) -> Bool
    func clientFollowups() -> [ClientFollowup]
    func completeFollowup(id: Int64) -> Bool
    /// The notes, for "Recent notes". Nil when they could not be read.
    func noteList(query: String?) -> [StoredNoteSummary]?
    /// Topics the app suggests naming, and the two answers to one (the calls Settings, Topics makes).
    func topicSuggestions(limit: Int) -> [TopicSuggestion]?
    func topicSuggestionAccept(topicId: Int64, name: String) -> Bool
    func topicSuggestionDismiss(topicId: Int64) -> Bool
}

extension CoreMemoryStore: ClientThreadsBackend {
    func clientThreadsRead() -> ClientThreadsSource.Read? { ClientThreadsSource.load(store: self) }

    func clientFollowups() -> [ClientFollowup] {
        var topics: [Int64: String?] = [:]
        return openFollowups().map { followup in
            let key = topics[followup.meetingId] ?? topicForMeeting(meetingId: followup.meetingId)?.key
            topics[followup.meetingId] = key
            return ClientFollowup(id: followup.id, text: followup.text, topicKey: key)
        }
    }
}

/// The Clients tab's state: the rows, the open row and its items, the filter, and the follow-ups that belong to
/// clients. Every read and action runs on the store's queue, never the main thread, and what was read last stays on
/// screen until a newer read lands.
@MainActor
final class ClientThreadsController: ObservableObject {
    /// The rows read last.
    @Published private(set) var threads: ClientThreadsSource.Read?
    /// The last read of the rows failed. The rows read before stay.
    @Published private(set) var failed = false
    /// The open row's topic key. One row at a time.
    @Published private(set) var openKey: String?
    @Published private(set) var detail: CoreClientThreadDetail?
    @Published private(set) var detailFailed = false
    /// The last item action failed, and nothing changed.
    @Published private(set) var actionFailed = false
    /// "Show only this client": the topic key both tabs are filtered to.
    @Published private(set) var only: String?
    @Published private(set) var followups: [ClientFollowup] = []
    /// Every note, for "Recent notes". Empty while notes are off, and kept when a later read fails.
    @Published private(set) var notes: [StoredNoteSummary] = []
    /// Whether notes show at all. The app passes the core's switch.
    private var notesOn = false
    /// Up to five topics to name, read only while the person has no named topics.
    @Published private(set) var suggestions: [TopicSuggestion] = []
    /// The last Name it or Not this failed.
    @Published private(set) var suggestionFailed = false

    /// How many topics first use suggests.
    nonisolated static let suggestionsShown = 5

    private var backend: (any ClientThreadsBackend)?
    private var queue = CoreMemoryStore.accessQueue

    /// Nil backend: the store is not open, which reads as a failed load.
    func attach(_ backend: (any ClientThreadsBackend)?, queue: DispatchQueue = CoreMemoryStore.accessQueue, notesOn: Bool = false) {
        self.backend = backend
        self.notesOn = notesOn
        self.queue = queue
    }

    private func run<T: Sendable>(_ body: @escaping @Sendable (any ClientThreadsBackend) -> T) async -> T? {
        guard let backend else { return nil }
        nonisolated(unsafe) let unsafeBackend = backend
        return await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: body(unsafeBackend)) }
        }
    }

    private func row(_ key: String) -> CoreThreadRow? { threads?.threads.rows.first { $0.topic.key == key } }

    /// Reads the rows, the follow-ups and the open row again. Nothing on screen is cleared while it reads.
    func reload() async {
        let wantsNotes = notesOn
        let result = await run { ($0.clientThreadsRead(), $0.clientFollowups(), wantsNotes ? $0.noteList(query: nil) : []) }
        // The notes come from their own call, so they show even when the rows could not be read.
        if let read = result?.2, read != notes { notes = read }
        guard let read = result?.0 else {
            failed = true
            return
        }
        if read != threads { threads = read }
        failed = false
        // Before there are named topics the tab offers some to name.
        if read.threads.namedTopics == 0 {
            let found = await run { $0.topicSuggestions(limit: Self.suggestionsShown) } ?? nil
            if let found, found != suggestions { suggestions = Array(found.prefix(Self.suggestionsShown)) }
        } else if !suggestions.isEmpty {
            suggestions = []
        }
        followups = result?.1 ?? []
        // A client that left the list takes its filter and its open row with it.
        if let only, row(only) == nil { self.only = nil }
        if let openKey {
            if row(openKey) == nil { close() } else { await loadDetail(openKey) }
        }
    }

    /// Opens a row in place, or closes it when it is the open one.
    func toggleOpen(_ key: String) async {
        if openKey == key {
            close()
            return
        }
        openKey = key
        detail = nil
        detailFailed = false
        actionFailed = false
        await loadDetail(key)
    }

    private func close() {
        openKey = nil
        detail = nil
        detailFailed = false
        actionFailed = false
    }

    private func loadDetail(_ key: String) async {
        guard let topicId = row(key)?.topic.topicId else { return }
        // `run` adds its own optional (no store), which counts as a failed read like the store's own nil.
        let result: CoreClientThreadDetail?? = await run { $0.clientThreadDetail(topicId: topicId) } ?? nil
        guard openKey == key else { return }
        switch result {
        case .some(.some(let read)):
            detail = read
            detailFailed = false
        // No longer a named topic.
        case .some(.none): close()
        case .none: detailFailed = true
        }
    }

    /// Name it: the suggested topic becomes a named one, under the name it was suggested with. A failure says so.
    func nameSuggestion(_ id: Int64) async {
        guard let suggestion = suggestions.first(where: { $0.topicId == id }) else { return }
        let ok = await run { $0.topicSuggestionAccept(topicId: id, name: suggestion.name) } ?? false
        suggestionFailed = !ok
        if ok { await reload() }
    }

    /// Not this: the suggestion is not offered again.
    func dismissSuggestion(_ id: Int64) async {
        let ok = await run { $0.topicSuggestionDismiss(topicId: id) } ?? false
        suggestionFailed = !ok
        if ok { await reload() }
    }

    /// Done, dismiss, another date or confirm on an item of the open row. A failed action says so and changes nothing;
    /// after one that worked, the rows are read again, so the row's counts, words and color follow.
    func act(itemKey: String, _ action: TopicStepAction) async {
        let ok = await run { $0.topicStepAction(key: itemKey, action: action) } ?? false
        guard ok else {
            actionFailed = true
            return
        }
        actionFailed = false
        await reload()
    }

    func completeFollowup(_ id: Int64) async {
        let ok = await run { $0.completeFollowup(id: id) } ?? false
        guard ok else {
            actionFailed = true
            return
        }
        actionFailed = false
        await reload()
    }

    func showOnly(_ key: String) { only = row(key) == nil ? nil : key }
    func clearFilter() { only = nil }
}
