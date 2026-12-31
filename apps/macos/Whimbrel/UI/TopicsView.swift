import SwiftUI

/// The Topics tab: named topics grouped by kind on the left, the chosen topic's page on the
/// right. Reads run on `CoreMemoryStore.accessQueue`; reloads on appear, when the selection
/// changes and every 30 s while visible.
struct TopicsView: View {
    @EnvironmentObject var appState: AppState
    @State private var topics: [TopicListEntry] = []
    @State private var page: TopicPage?
    /// The shown topic's conversations, newest first; nil until they are read.
    @State private var conversations: [CoreMemoryStore.ConversationSummary]?
    /// The shown topic's notes (issue 1402); nil while notes are switched off or not read yet.
    @State private var topicNotes: StoredTopicNotes?
    @State private var hasLoaded = false
    /// The topic the last finished load was for (nil: the first topic), so a page that came back empty stops the spinner.
    @State private var answeredFor: Int64??
    @State private var errorText: String?
    @State private var suggestionCount = 0
    /// The delete or export review. Owned here, not by the page: a receipt stays when the deleted topic leaves the list.
    @State private var clientReview: ClientReviewModel?
    @State private var retentionReview: ClientRetentionReviewModel?
    /// The weekly "items ready to review" flag (keep for N months); nil when it is not up.
    @State private var reviewFlag: ClientReviewFlag?
    @Environment(\.openSettings) private var openSettings

    private static var groups: [(kind: String, title: String)] { [
        ("customer", WorkWord.current.customerKindLabel), ("product", String(localized: "Product")), ("project", String(localized: "Project")),
        ("subject", String(localized: "Subject")), ("other", String(localized: "Other")),
    ] }

    var body: some View {
        Group {
            if hasLoaded && topics.isEmpty {
                // No list to show, so the empty state takes the whole tab rather than the page column.
                WhimbrelEmptyState(
                    systemImage: "square.stack.3d.up",
                    title: String(localized: "No topics yet"),
                    message: suggestionCount > 0
                        ? String(localized: "Suggested topics waiting: \(suggestionCount). Add the ones you care about in Settings.")
                        : String(localized: "Name the customers, products and projects you care about in Settings."),
                    actionTitle: String(localized: "Open Topics settings"),
                    action: {
                        // Set first: SettingsView takes it on appear, or on change when already open.
                        appState.pendingSettingsSection = .topics
                        openSettings()
                    }
                )
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                VStack(spacing: 0) {
                    if let reviewFlag {
                        ClientReviewBanner(flag: reviewFlag, review: openRetentionReview, later: dismissReviewFlag)
                        Divider().overlay(Color.whimbrelBorder)
                    }
                    split
                }
            }
        }
        .background(Color.whimbrelBackgroundPage)
        .sheet(item: $clientReview, onDismiss: reload) { ClientDeleteReviewView(model: $0) }
        .sheet(item: $retentionReview, onDismiss: reload) { ClientRetentionReviewView(model: $0) }
        .task(id: appState.selectedTopicId) {
            while !Task.isCancelled {
                reload()
                try? await Task.sleep(for: .seconds(30))
            }
        }
        .restyledScreen()
    }

    private var split: some View {
        HStack(spacing: 0) {
            list.frame(width: 240)
            Divider().overlay(Color.whimbrelBorder)
            Group {
                switch Self.pane(selected: appState.selectedTopicId, shown: page?.topic.topicId, answered: answeredFor) {
                case .page:
                    if let page {
                        // A new identity per topic resets the page's expanded sections and drafts.
                        TopicPageView(page: page, errorText: errorText, run: run, clientBridge: appState.clientControlsBridge(),
                                      openClientReview: { openClientReview(page.topic, $0) }, conversations: conversations, notes: topicNotes)
                            .id(page.topic.topicId)
                    }
                case .loading:
                    // The page waits its turn on the store queue (it can take seconds while sync runs): say so
                    // instead of leaving the last topic, or nothing, on screen.
                    HStack(spacing: Spacing.sm) {
                        ProgressView().controlSize(.small)
                        Text(loadingText)
                            .restyledFont(.callout)
                            .foregroundStyle(Color.whimbrelTextSecondary)
                    }
                    .padding(Spacing.xl)
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                case .choose:
                    Text(String(localized: "Choose a topic."))
                        .restyledFont(.callout)
                        .foregroundStyle(Color.whimbrelTextSecondary)
                        .padding(Spacing.xl)
                        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private var list: some View {
        List(selection: $appState.selectedTopicId) {
            ForEach(Self.groups, id: \.kind) { group in
                let entries = topics.filter { kindGroup($0.kind) == group.kind }
                if !entries.isEmpty {
                    RestyledSection(title: group.title) {
                        ForEach(entries) { entry in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(entry.topic.name)
                                    .restyledFont(.body)
                                    .foregroundStyle(Color.whimbrelTextPrimary)
                                    .lineLimit(1)
                                if let hint = hint(entry) {
                                    Text(hint)
                                        .restyledFont(.caption)
                                        .foregroundStyle(Color.whimbrelTextSecondary)
                                }
                            }
                            .tag(entry.topic.topicId as Int64?)
                            .restyledListRow(selected: appState.selectedTopicId == entry.topic.topicId)
                        }
                    }
                }
            }
        }
        .listStyle(.sidebar)
        .restyledList()
    }

    enum Pane: Equatable { case page, loading, choose }

    /// What the page column shows. `answered` is the selection the last finished load was for (`.none`: no
    /// load has finished). A selected topic whose page hasn't arrived is `.loading`, never the previous
    /// topic's page; once its load has answered without a page, `.choose`.
    static func pane(selected: Int64?, shown: Int64?, answered: Int64??) -> Pane {
        if let shown, selected == nil || selected == shown { return .page }
        guard let answered else { return .loading }
        return answered == selected ? .choose : .loading
    }

    private var loadingText: String {
        if let id = appState.selectedTopicId, let name = topics.first(where: { $0.topic.topicId == id })?.topic.name {
            return String(localized: "Loading \(name)…")
        }
        return String(localized: "Loading topics…")
    }

    private func kindGroup(_ kind: String?) -> String {
        guard let kind, Self.groups.contains(where: { $0.kind == kind }) else { return "other" }
        return kind
    }

    /// "call Tue" when the next meeting is within 7 days, "2 steps" for open steps Mike owes.
    private func hint(_ entry: TopicListEntry) -> String? {
        var parts: [String] = []
        if let ms = entry.nextMeetingUnixMs {
            let start = TopicDates.date(ms: ms)
            if start.timeIntervalSinceNow < 7 * 86_400 {
                parts.append(String(localized: "call \(start.formatted(.dateTime.weekday(.abbreviated)))"))
            }
        }
        if entry.openMine > 0 { parts.append(String(localized: "\(entry.openMine) steps")) }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    /// Reads the list and the selected (else first) topic's page off the main thread.
    private func reload() {
        guard let store = appState.coreStore else { return }
        let wanted = appState.selectedTopicId
        CoreMemoryStore.accessQueue.async {
            let list = store.topicPageList()
            // Only the empty state uses the count.
            let suggested = list?.isEmpty == true ? store.topicSuggestions(limit: 100)?.count : nil
            let id = wanted ?? list?.first?.topic.topicId
            let p = id.flatMap { store.topicPage(topicId: $0) }
            // The conversations asked on (or joined to) this topic.
            let convs = p.map { store.topicConversations(topicId: $0.topic.topicId) }
            let notes = NotesSwitch.enabled ? p.flatMap { store.topicNotes(topicId: $0.topic.topicId, limit: TopicPageView.notesShown) } : nil
            let flag = try? store.clientReviewFlag().get()
            DispatchQueue.main.async {
                reviewFlag = flag
                if let list {
                    topics = list
                    // A merged or deleted topic leaves the list: drop it so the first one shows.
                    if let wanted, !list.contains(where: { $0.topic.topicId == wanted }) {
                        appState.selectedTopicId = nil
                        return
                    }
                }
                if let suggested { suggestionCount = suggested }
                hasLoaded = true
                // A reply for a topic no longer selected is dropped; the next reload covers it.
                guard appState.selectedTopicId == wanted else { return }
                page = p
                conversations = convs
                topicNotes = notes
                answeredFor = .some(p == nil ? wanted : p?.topic.topicId)
                if wanted == nil, let id { appState.selectedTopicId = id }
            }
        }
    }

    private func openClientReview(_ topic: TopicRef, _ mode: ClientReviewModel.Mode) {
        guard let bridge = appState.clientControlsBridge() else { return }
        let backups = appState.backupScheduler
        let review = ClientReviewModel(
            key: topic.key, name: topic.name, mode: mode, hasDeviceIdentity: appState.hasClientDeviceIdentity, bridge: bridge,
            removeBackups: { [weak backups] in
                guard let backups, await backups.oweRemoval() else { return .notOn }
                return await backups.removeBackupsNow() ? .queued : .removed
            })
        clientReview = review
        if mode == .delete {
            Task { [weak review, weak backups] in
                guard let backups else { return }
                await backups.loadForRemovalOffer()
                review?.setBackupsOffered(backups.removalOffered)
            }
        }
    }

    private func openRetentionReview() {
        guard let bridge = appState.clientControlsBridge() else { return }
        let names = Dictionary(topics.map { ($0.topic.key, $0.topic.name) }, uniquingKeysWith: { a, _ in a })
        retentionReview = ClientRetentionReviewModel(names: names, bridge: bridge)
    }

    private func dismissReviewFlag() {
        reviewFlag = nil
        guard let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async { _ = store.clientReviewFlagDismiss() }
    }

    /// Runs a store write off the main thread, then reloads; shows `failure` if it returns false.
    private func run(_ work: @escaping (CoreMemoryStore) -> Bool, failure: LocalizedStringResource) {
        guard let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let ok = work(store)
            DispatchQueue.main.async {
                errorText = ok ? nil : String(localized: failure)
                reload()
            }
        }
    }
}

/// Date formats for the topic page. Core sends due dates as local "YYYY-MM-DD".
enum TopicDates {
    static let iso: DateFormatter = {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "yyyy-MM-dd"
        return f
    }()
    static func date(ms: Int64) -> Date { Date(timeIntervalSince1970: Double(ms) / 1000) }

    /// "Fri, Nov 14" (en-US), in the user's locale.
    static func day(_ d: Date) -> String {
        d.formatted(.dateTime.weekday(.abbreviated).month(.abbreviated).day())
    }

    /// "Nov 3" (en-US), in the user's locale.
    static func monthDay(_ d: Date) -> String {
        d.formatted(.dateTime.month(.abbreviated).day())
    }

    /// The day for a "YYYY-MM-DD" string (the string itself if it does not parse).
    static func dayText(_ iso: String) -> String {
        Self.iso.date(from: iso).map(day) ?? iso
    }

    /// "due Fri Nov 14", or "overdue" once the date has passed.
    static func dueText(_ iso: String) -> String {
        isOverdue(iso) ? String(localized: "overdue") : String(localized: "due \(dayText(iso))")
    }

    static func isOverdue(_ iso: String) -> Bool { iso < Self.iso.string(from: Date()) }

    /// "Tue, Nov 18, 10:00" (en-US, 24-hour); the time follows the Mac's 12/24-hour setting.
    static func dayTime(ms: Int64) -> String {
        let d = date(ms: ms)
        return "\(day(d)), \(d.formatted(.dateTime.hour().minute()))"
    }
}

private enum StepSheet: Identifiable {
    case note(StepView), edit(StepView)
    var id: String {
        switch self {
        case .note(let s): "note-\(s.key)"
        case .edit(let s): "edit-\(s.key)"
        }
    }
}

struct TopicPageView: View {
    /// The most notes a topic page lists.
    static let notesShown = 20

    @EnvironmentObject var appState: AppState
    @Environment(\.openWindow) private var openWindow
    let page: TopicPage
    let errorText: String?
    let run: (@escaping (CoreMemoryStore) -> Bool, LocalizedStringResource) -> Void
    /// Nil until the store opens: the page then shows no Client section.
    let clientBridge: ClientControlsBridge?
    let openClientReview: (ClientReviewModel.Mode) -> Void
    /// The topic's conversations, newest first. (Its Ask is the shell's one Ask
    /// bar, pinned at the foot, which asks about the topic shown: `WhimbrelTab.pinnedAsk`.)
    let conversations: [CoreMemoryStore.ConversationSummary]?
    /// The topic's notes, newest edit first; nil while notes are switched off.
    var notes: StoredTopicNotes? = nil

    @AppStorage("com.mpointer.kestrel.topicSummaryCollapsed") private var summaryCollapsed = false
    @State private var roleDraft = ""
    @FocusState private var roleFocused: Bool
    @State private var sheet: StepSheet?
    @State private var showDone = false
    @State private var showOlder = false
    @State private var showAllRecent = false

    /// Recent items shown before "More" (core sends up to 20).
    private static let recentFirst = 10

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: Spacing.lg) {
                Text(page.topic.name).restyledFont(.pageTitle).foregroundStyle(Color.whimbrelTextPrimary)
                if let errorText {
                    Text(errorText).restyledFont(.caption).foregroundStyle(Color.whimbrelError)
                }
                if let line = summaryLine {
                    DisclosureGroup(isExpanded: Binding(get: { !summaryCollapsed }, set: { summaryCollapsed = !$0 })) {
                        Text(line)
                            .restyledFont(.callout)
                            .foregroundStyle(Color.whimbrelTextPrimary)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .textSelection(.enabled)
                    } label: {
                        Text("Summary").restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
                    }
                }
                section("Your role") { roleField }
                if let next = page.nextMeeting {
                    section("Next meeting") { nextMeeting(next) }
                }
                let open = TopicOpenSteps(page: page, enabled: ClientThreadsSwitch.enabled)
                section("You owe") { steps(open.youOwe, empty: "Nothing you owe right now.") }
                section("Owed to you") { steps(open.owedToYou, empty: "Nothing owed to you right now.") }
                if !open.toReview.isEmpty { toReview(open.toReview) }
                if !page.done.isEmpty {
                    DisclosureGroup(isExpanded: $showDone) { steps(page.done, empty: nil) } label: { heading("Done") }
                }
                if !page.older.isEmpty {
                    DisclosureGroup(isExpanded: $showOlder) { steps(page.older, empty: nil) } label: { heading("Older") }
                }
                if let notes { section("Notes") { noteRows(notes) } }
                if let conversations, !conversations.isEmpty {
                    section("Conversations") { conversationRows(conversations) }
                }
                section("Recent") { recent }
                if let clientBridge {
                    ClientControlsView(key: page.topic.key, bridge: clientBridge, openReview: openClientReview)
                }
            }
            .frame(maxWidth: 720, alignment: .leading)
            .padding(Spacing.xl)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .onAppear { roleDraft = page.role.text }
        .onChange(of: page.role.text) { _, text in if !roleFocused { roleDraft = text } }
        .sheet(item: $sheet) { which in
            switch which {
            case .note(let step):
                StepNoteSheet(step: step) { text in act(step, .note(text)) }
            case .edit(let step):
                StepEditSheet(step: step) { text, due in act(step, .edit(text: text, dueDate: due)) }
            }
        }
    }

    // MARK: Conversations

    private func conversationRows(_ list: [CoreMemoryStore.ConversationSummary]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            ForEach(list) { conversation in
                HStack(spacing: Spacing.sm) {
                    Text(TopicDates.monthDay(TopicDates.date(ms: conversation.updatedAtUnixMs)))
                        .restyledFont(.caption)
                        .foregroundStyle(Color.whimbrelTextSecondary)
                        .frame(width: 52, alignment: .leading)
                    Button { appState.openConversation(id: conversation.id) } label: {
                        Label(conversation.title, systemImage: "bubble.left.and.bubble.right")
                            .lineLimit(1)
                            .foregroundStyle(Color.whimbrelLink)
                    }
                    .buttonStyle(.plain)
                    .restyledFont(.callout)
                }
            }
        }
    }

    // MARK: Summary

    /// "SOW due Fri Nov 14 · next call Tue Nov 18, 10:00", from stored facts only.
    private var summaryLine: String? {
        var parts: [String] = []
        if let lead = page.lead {
            if lead.kind == "date", let label = lead.label, let date = lead.date {
                parts.append("\(label) \(TopicDates.dayText(date))")
            } else if lead.kind == "step", let text = lead.text {
                parts.append(lead.dueDate.map { "\(text) \(TopicDates.dueText($0))" } ?? text)
            }
        }
        if let next = page.nextMeeting {
            parts.append(String(localized: "next call \(TopicDates.dayTime(ms: next.startUnixMs))"))
        }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }

    // MARK: Role

    private var roleField: some View {
        RestyledTextField(placeholder: "Your role on this topic", text: $roleDraft, focus: $roleFocused, onSubmit: {
            let key = page.topic.key
            let text = roleDraft.trimmingCharacters(in: .whitespacesAndNewlines)
            run({ $0.topicRoleSet(topicKey: key, text: text) }, "Could not save your role.")
        })
            .frame(maxWidth: 360)
            .help(page.role.edited ? Text("Your wording. Return saves; empty it to let Whimbrel suggest one.") : Text("Whimbrel's guess. Edit it and press Return."))
    }

    // MARK: Next meeting

    private func nextMeeting(_ next: TopicNextMeeting) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(verbatim: "\(TopicDates.dayTime(ms: next.startUnixMs))  \(next.title)")
                .restyledFont(.body)
                .foregroundStyle(Color.whimbrelTextPrimary)
            let orgs = attendeeLine(next)
            if !orgs.isEmpty {
                Text(orgs).restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
            }
        }
    }

    /// "3 maximus.com · 1 you": other attendees by email domain, then Mike (matched by core on
    /// his exact addresses).
    private func attendeeLine(_ next: TopicNextMeeting) -> String {
        var parts = next.attendeesByOrg.map { "\($0.count) \($0.domain)" }
        if next.me > 0 { parts.append(String(localized: "\(next.me) you")) }
        return parts.joined(separator: " · ")
    }

    // MARK: Steps

    @ViewBuilder
    private func steps(_ list: [StepView], empty: LocalizedStringKey?) -> some View {
        if list.isEmpty {
            if let empty {
                Text(empty).restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
            }
        } else {
            VStack(alignment: .leading, spacing: Spacing.md) {
                ForEach(list) { stepRow($0) }
            }
        }
    }

    /// The open steps that do not count on Home, with how many there are in gray.
    private func toReview(_ list: [StepView]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                heading("To review")
                Text(verbatim: list.count.formatted()).restyledFont(.callout).foregroundStyle(Color.whimbrelTextSecondary)
            }
            .accessibilityElement(children: .combine)
            .accessibilityAddTraits(.isHeader)
            steps(list, empty: nil)
        }
    }

    private func stepRow(_ step: StepView) -> some View {
        // Only with the switch on: until then a date from the screen reads as it does today.
        let checkDate = ClientThreadsSwitch.enabled && step.isCheckDate
        return stepRow(step, checkDate: checkDate)
    }

    private func stepRow(_ step: StepView, checkDate: Bool) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                if step.confirmed {
                    Image(systemName: "checkmark.seal").foregroundStyle(Color.whimbrelSuccess).help("Confirmed")
                }
                Text(step.text)
                    .restyledFont(.body)
                    .foregroundStyle(Color.whimbrelTextPrimary)
                    .strikethrough(step.status == "done")
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: Spacing.sm) {
                sourceLink(kind: step.sourceKind, title: step.sourceTitle, open: step.open)
                if step.fromScreen { Text("from screen") }
                Text("asked \(TopicDates.monthDay(TopicDates.date(ms: step.askedAtUnixMs)))")
                if let due = step.dueDate {
                    if checkDate {
                        // Read from the screen and never confirmed: the date is shown, and never as overdue.
                        Text("due \(TopicDates.dayText(due))")
                        Text("Check date")
                    } else {
                        let text = TopicDates.dueText(due)
                        Text(text).foregroundStyle(TopicDates.isOverdue(due) ? Color.whimbrelError : Color.whimbrelTextSecondary)
                    }
                }
            }
            .restyledFont(.caption)
            .foregroundStyle(Color.whimbrelTextSecondary)
            if let note = step.note, !note.isEmpty {
                Text("Note: \(note)").restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
            }
            if let closedBy = step.closedBy, step.status == "done" {
                Text("Closed by \(closedBy)").restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
            }
            HStack(spacing: Spacing.sm) {
                if step.status == "done" {
                    Button("Reopen") { act(step, .reopen) }
                } else {
                    Button("Check off") { act(step, .done) }
                    Button("Note") { sheet = .note(step) }
                    Menu("Dismiss") {
                        Button("Not mine") { act(step, .dismiss(reason: "not_mine")) }
                        Button("Not a task") { act(step, .dismiss(reason: "not_task")) }
                    }
                    .menuStyle(.borderlessButton)
                    .fixedSize()
                    if !step.confirmed { Button("Confirm") { act(step, .confirm) } }
                    if checkDate { Button("Change date") { sheet = .edit(step) } }
                    Button("Edit") { sheet = .edit(step) }
                }
            }
            .restyledButton(.quiet)
            .restyledFont(.caption)
        }
    }

    private func act(_ step: StepView, _ action: TopicStepAction) {
        let key = step.key
        run({ $0.topicStepAction(key: key, action: action) }, "Could not update that step.")
    }

    // MARK: Recent

    @ViewBuilder
    private var recent: some View {
        if page.recent.isEmpty {
            Text("Nothing yet.").restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
        } else {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                ForEach(showAllRecent ? page.recent : Array(page.recent.prefix(Self.recentFirst))) { m in
                    HStack(spacing: Spacing.sm) {
                        Text(TopicDates.monthDay(TopicDates.date(ms: m.tsUnixMs)))
                            .restyledFont(.caption)
                            .foregroundStyle(Color.whimbrelTextSecondary)
                            .frame(width: 52, alignment: .leading)
                        sourceLink(kind: m.kind, title: m.title, open: m.open)
                            .restyledFont(.callout)
                    }
                }
                if !showAllRecent, page.recent.count > Self.recentFirst {
                    Button("More") { showAllRecent = true }.restyledButton(.quiet)
                } else if page.recentTotal > Int64(page.recent.count) {
                    Text("\(page.recentTotal - Int64(page.recent.count)) older items not shown")
                        .restyledFont(.caption)
                        .foregroundStyle(Color.whimbrelTextSecondary)
                }
            }
        }
    }

    // MARK: Pieces

    /// The source's icon and title; a link when it can still be opened on this Mac.
    @ViewBuilder
    private func sourceLink(kind: String, title: String, open: TopicOpenTarget?) -> some View {
        let label = Label(title.isEmpty ? kind.capitalized : title, systemImage: Self.icon(kind)).lineLimit(1)
        if let open {
            Button { openWindow(id: open.window, value: open.id) } label: { label.foregroundStyle(Color.whimbrelLink) }
                .buttonStyle(.plain)
        } else {
            label
        }
    }

    private static func icon(_ kind: String) -> String {
        switch kind {
        case "email": "envelope"
        case "meeting", "snapshot": "person.2"
        case "calendar": "calendar"
        case "episode": "display"
        default: "doc"
        }
    }

    /// The topic's notes, each opening on the Notes page, and a new note already filed here.
    private func noteRows(_ notes: StoredTopicNotes) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(notes.notes) { note in
                Button { appState.openNote(id: note.id) } label: {
                    HStack(spacing: Spacing.sm) {
                        Text(note.title.isEmpty ? String(localized: "Note") : note.title)
                            .restyledFont(.callout)
                            .foregroundStyle(Color.whimbrelTextPrimary)
                            .lineLimit(1)
                        Spacer(minLength: Spacing.sm)
                        Text(TopicDates.day(TopicDates.date(ms: note.editedMs)))
                            .restyledFont(.caption)
                            .foregroundStyle(Color.whimbrelTextSecondary)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
            Button("New note") { appState.newNote(topicKey: page.topic.key) }.restyledButton(.secondary)
        }
    }

    private func section<Content: View>(_ title: LocalizedStringKey, @ViewBuilder _ content: () -> Content) -> some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            heading(title)
            content()
        }
    }

    private func heading(_ title: LocalizedStringKey) -> some View {
        Text(title).restyledFont(.calloutStrong).foregroundStyle(Color.whimbrelTextPrimary)
    }
}

private struct StepNoteSheet: View {
    let step: StepView
    let onSave: (String) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var text: String

    init(step: StepView, onSave: @escaping (String) -> Void) {
        self.step = step
        self.onSave = onSave
        _text = State(initialValue: step.note ?? "")
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Note").restyledFont(.display)
            Text(step.text).restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
            RestyledTextField(placeholder: "e.g. sent v2 Monday", text: $text, axis: .vertical, lineLimit: 2...6)
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.restyledButton(.secondary)
                Button("Save") {
                    onSave(text.trimmingCharacters(in: .whitespacesAndNewlines))
                    dismiss()
                }
                .restyledButton(.primary)
            }
        }
        .padding(Spacing.lg)
        .frame(width: 420)
    }
}

private struct StepEditSheet: View {
    let step: StepView
    let onSave: (String, String?) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var text: String
    @State private var hasDue: Bool
    @State private var due: Date

    init(step: StepView, onSave: @escaping (String, String?) -> Void) {
        self.step = step
        self.onSave = onSave
        _text = State(initialValue: step.text)
        let parsed = step.dueDate.flatMap { TopicDates.iso.date(from: $0) }
        _hasDue = State(initialValue: parsed != nil)
        _due = State(initialValue: parsed ?? Date())
    }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            Text("Edit step").restyledFont(.display)
            RestyledTextField(placeholder: "Step", text: $text, axis: .vertical, lineLimit: 1...4)
            Toggle("Due date", isOn: $hasDue)
            if hasDue {
                DatePicker("Due", selection: $due, displayedComponents: .date).labelsHidden()
            }
            HStack {
                Spacer()
                Button("Cancel") { dismiss() }.restyledButton(.secondary)
                Button("Save") {
                    onSave(text.trimmingCharacters(in: .whitespacesAndNewlines), hasDue ? TopicDates.iso.string(from: due) : nil)
                    dismiss()
                }
                .restyledButton(.primary)
                .disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(Spacing.lg)
        .frame(width: 420)
    }
}
