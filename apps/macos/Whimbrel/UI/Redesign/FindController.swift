import AppKit
import Combine
import SwiftUI
import WhimbrelUI

/// Library's Find page: search from this device. Questions are asked in Conversations (P1, one main Ask), so the page has no Ask of
/// its own. It also keeps the model picker that Digest uses and today's spend.
@MainActor
final class FindController: ObservableObject {
    // MARK: Wiring

    private weak var appState: AppState?
    private weak var bridge: FindBridge?
    private var openWindow: (String, Int64) -> Void = { _, _ in }
    private var cancellables = Set<AnyCancellable>()
    private var attached = false

    // MARK: The picker (Digest's model)

    @Published var selectedProvider: RoutingSettings.Provider = .ollama
    @Published var ollamaModel = "gemma4:12b"
    @Published var selectedHostedModel = HostedModelDefaults.resolve(provider: "anthropic", stored: nil)
    /// Distinguishes "the picker still shows the account default" from "the person picked the default's value" (see the old screen).
    var providerPickerTouched = false

    var currentModelLabel: String { selectedProvider == .ollama ? ollamaModel : selectedHostedModel }

    // MARK: What the page shows

    @Published private(set) var stage: WFindStage = .empty
    @Published private(set) var results: [WFindCard] = []
    @Published private(set) var mentions: [WFindCard] = []
    @Published private(set) var page = CoreFindPage()
    @Published var order: WFindOrder = .byDay
    /// The words `order` was last set for: a new search with other words resets it from their shape.
    private var orderChosenFor: String?
    @Published private(set) var loadingMore = false
    @Published private(set) var spendTodayCents: Int64?
    @Published private(set) var namedTopics: [TopicRef] = []

    /// A generation for searches. A result that comes back after its generation moved on lands nowhere.
    private var searchSeq = 0

    // MARK: Strings and cards

    private var f: WFindStrings { WhimbrelUIStrings.make().find }

    private func env() -> FindCardEnv? {
        appState.map { FindCardEnv.live(appState: $0, strings: f) }
    }

    // MARK: Attach

    func attach(appState: AppState, bridge: FindBridge, openWindow: @escaping (String, Int64) -> Void) {
        self.appState = appState
        self.bridge = bridge
        self.openWindow = openWindow
        guard !attached else { return }
        attached = true
        let defaults = appState.routing.defaultSelection()
        selectedProvider = defaults.provider
        ollamaModel = defaults.ollamaModel
        if defaults.provider != .ollama { selectedHostedModel = defaults.hostedModel }
        providerPickerTouched = false

        bridge.filterChanges.removeDuplicates().sink { [weak self] _ in self?.search() }.store(in: &cancellables)
        bridge.$searchRequest.dropFirst().sink { [weak self] _ in self?.search() }.store(in: &cancellables)

        refreshSpendToday()
        if !bridge.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty || !bridge.filter.isEmpty { search() }
    }

    // MARK: The model

    func model() -> WFindModel {
        var m = WFindModel()
        guard let bridge else { return m }
        let all = WhimbrelUIStrings.make()
        m.stage = stage
        m.query = bridge.query
        m.order = order
        m.capped = page.capped
        m.noMeaningSearch = !page.semanticAvailable && !bridge.query.isEmpty && stage == .results
        m.results = results
        m.mentions = mentions
        m.mentionsName = bridge.filter.person
        m.mentionsTotal = page.mentionsTotal
        m.more = page.more
        m.loadingMore = loadingMore
        m.hasFilters = !bridge.filter.isEmpty
        let apps = appNames
        let range = FindAdapter.rangeText(bridge.filter)
        m.filterLines = FindAdapter.filterLines(bridge.filter, appName: apps, range: range)
        m.filterSummary = FindAdapter.filterSummary(bridge.filter, appName: apps, datesTitle: datesTitle(bridge.filter), strings: all.home)
        m.countText = countText()
        return m
    }

    /// "Results: 3". Cheap: the shell asks for it without a whole model.
    func countText() -> String? {
        FindAdapter.countText(total: page.total, mentions: page.mentionsTotal, strings: f)
    }

    private var appNames: (String) -> String { { HomeRedesignAdapter.appName($0) } }

    private func datesTitle(_ filter: WHomeFilter) -> String? {
        guard let dates = filter.dates else { return nil }
        let h = WhimbrelUIStrings.make().home
        switch dates {
        case .today: return h.today
        case .yesterday: return h.yesterday
        case .lastSevenDays: return h.lastSevenDays
        case .exact(_, _, let title): return title
        case .custom(let from, let to):
            let style = Date.FormatStyle().month(.abbreviated).day()
            return "\(from.formatted(style)) - \(to.formatted(style))"
        }
    }

    // MARK: Search

    private func trimmedQuery() -> String { (bridge?.query ?? "").trimmingCharacters(in: .whitespacesAndNewlines) }

    func search() {
        guard let appState, let bridge else { return }
        let query = trimmedQuery()
        let filter = bridge.filter
        refreshNamedTopics(query)
        // New words open on the order their shape suggests (a question on best matches first); the same words again, or a
        // change of order from the picker, keep the order chosen.
        if query != orderChosenFor {
            orderChosenFor = query
            order = .default(for: query)
        }
        searchSeq += 1
        let seq = searchSeq
        guard !query.isEmpty || !filter.isEmpty else {
            results = []; mentions = []; page = CoreFindPage()
            stage = .empty
            bridge.countText = countText()
            return
        }
        guard let store = appState.coreStore else {
            stage = .failed(title: f.searchFailedTitle, help: AskShared.storeUnavailableMessage)
            return
        }
        stage = .searching
        readFirstPage(store: store, query: query, filter: FindAdapter.coreFilter(filter), order: order.coreName, seq: seq, tries: 0, limit: Self.pageSize)
    }

    /// How many times at most a search is read again while its meaning results are catching up: 5 quick reads, then one every 10 s
    /// for about ten minutes. The embedding sweep waits for mains power and an idle Mac, so it can be minutes away; a read is one search.
    nonisolated static let catchUpTries = 65

    /// When to read `page`'s search again after `tries` reads: while core says new rows still wait for their meaning, a bounded
    /// number of times.
    nonisolated static func catchUpDelay(_ page: CoreFindPage, tries: Int) -> TimeInterval? {
        guard page.meaningCatchingUp, tries < catchUpTries else { return nil }
        return tries < 5 ? 2 : 10
    }

    /// Results asked for at a time; Load more asks for the next page.
    nonisolated static let pageSize = 50
    /// The most rows one read returns (core's `FIND_MAX_LIMIT`).
    nonisolated static let findMaxLimit = 200

    /// How many rows a catch-up read asks for when `loaded` rows are shown: all of them, at least a page. Nil past what one read
    /// returns, and then the catch-up reads stop, so the rows Load more added stay as they are.
    nonisolated static func catchUpLimit(loaded: Int) -> Int? {
        let n = max(pageSize, loaded)
        return n > findMaxLimit ? nil : n
    }

    /// The rows to show after a catch-up read that asked for the first `asked` rows: its answer, then the rows loaded past those, each
    /// once.
    nonisolated static func mergeCatchUp(shown: [CoreSourceCard], answer: [CoreSourceCard], asked: Int) -> [CoreSourceCard] {
        var seen = Set(answer.map { "\($0.kind)-\($0.id)" })
        var out = answer
        for card in shown.dropFirst(asked) where seen.insert("\(card.kind)-\(card.id)").inserted {
            out.append(card)
        }
        return out
    }

    /// Reads a search's first `limit` rows and shows them. While its meaning results are still catching up (rows a local Claude added,
    /// synced rows, waiting for their embedding) the rows shown are read again and replace what is shown, so the same words never stay
    /// on an older, shorter answer; rows Load more added are read again with them, never dropped. A newer search (`searchSeq` moved)
    /// ends it.
    private func readFirstPage(store: CoreMemoryStore, query: String, filter core: CoreFindFilter, order orderName: String, seq: Int, tries: Int, limit: Int) {
        CoreMemoryStore.accessQueue.async {
            let page = store.memoryFind(query: query, filter: core.isEmpty ? nil : core, order: orderName, offset: 0, limit: limit)
            DispatchQueue.main.async { [weak self] in
                guard let self, seq == self.searchSeq else { return }
                guard let page, let env = self.env() else {
                    self.stage = .failed(title: self.f.searchFailedTitle, help: String(localized: "Whimbrel's local database didn't answer. Try again.", comment: "Help line under the Library search failure title."))
                    return
                }
                var shown = page
                if tries > 0 {
                    // Rows Load more added past what this read asked for stay, and so does its word on whether there is more.
                    let kept = self.page.results.count > limit || self.page.mentions.count > limit
                    shown.results = Self.mergeCatchUp(shown: self.page.results, answer: page.results, asked: limit)
                    shown.mentions = Self.mergeCatchUp(shown: self.page.mentions, answer: page.mentions, asked: limit)
                    if kept { shown.more = self.page.more }
                }
                self.page = shown
                self.results = shown.results.map { FindAdapter.card($0, env: env) }
                self.mentions = shown.mentions.map { FindAdapter.card($0, env: env) }
                self.stage = (page.results.isEmpty && page.mentions.isEmpty) ? .noResults : .results
                self.bridge?.countText = self.countText()
                if let delay = Self.catchUpDelay(page, tries: tries) {
                    DispatchQueue.main.asyncAfter(deadline: .now() + delay) { [weak self] in
                        guard let self, seq == self.searchSeq, !self.loadingMore,
                              let next = Self.catchUpLimit(loaded: max(self.page.results.count, self.page.mentions.count)) else { return }
                        self.readFirstPage(store: store, query: query, filter: core, order: orderName, seq: seq, tries: tries + 1, limit: next)
                    }
                }
            }
        }
    }

    func loadMore() {
        guard let appState, let store = appState.coreStore, page.more, !loadingMore, let bridge else { return }
        loadingMore = true
        let seq = searchSeq
        let query = trimmedQuery()
        let core = FindAdapter.coreFilter(bridge.filter)
        let offset = results.count
        let orderName = order.coreName
        CoreMemoryStore.accessQueue.async {
            let next = store.memoryFind(query: query, filter: core.isEmpty ? nil : core, order: orderName, offset: offset, limit: Self.pageSize)
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                // A newer search owns the list now: this page of an older one is dropped, and the flag cleared only if it is still ours.
                guard seq == self.searchSeq else { self.loadingMore = false; return }
                self.loadingMore = false
                guard let next, let env = self.env() else { return }
                var merged = self.page
                merged.results += next.results
                merged.mentions += next.mentions
                merged.more = next.more
                self.page = merged
                self.results += next.results.map { FindAdapter.card($0, env: env) }
                self.mentions += next.mentions.map { FindAdapter.card($0, env: env) }
            }
        }
    }

    func setOrder(_ new: WFindOrder) {
        guard new != order else { return }
        order = new
        search()
    }

    func clearFilters() { bridge?.setFilter(WHomeFilter()) }

    private func refreshNamedTopics(_ text: String) {
        guard let store = appState?.coreStore, !text.isEmpty else { namedTopics = []; return }
        CoreMemoryStore.accessQueue.async {
            let found = store.topicsNamedIn(text: text) ?? []
            DispatchQueue.main.async { [weak self] in self?.namedTopics = found }
        }
    }

    // MARK: Open

    func open(_ target: WFindOpen) {
        switch target {
        case .capture(let id): openWindow("capture-detail", id)
        case .meetingAt(let id, let cs): appState?.openMeeting(id: id, at: cs)
        case .meeting(let id): openWindow("meeting-detail", id)
        case .episode(let id): openWindow("episode-detail", id)
        case .thread(let id): openWindow("thread-detail", id)
        }
    }

    func refreshSpendToday() {
        guard let store = appState?.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let result = store.spendToday()
            DispatchQueue.main.async { [weak self] in self?.spendTodayCents = result?.userCents }
        }
    }
}
