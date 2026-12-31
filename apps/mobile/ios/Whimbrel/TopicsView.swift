import SwiftUI

/// The topic pages the computer built: name, the page's lead and the next meeting's time. Once a computer
/// sends summaries, the same tab lists clients with their status (issue 1403); a row opens the same page.
struct TopicsView: View {
    @ObservedObject var sync: SyncModel
    let labels: DeviceLabels
    @StateObject private var model = TopicsModel()
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        ScrollView {
            LazyVStack(alignment: .leading, spacing: WTokens.Space.md) {
                if !model.clients.isEmpty {
                    Text(model.heading)
                        .wType(WTokens.TypeScale.title)
                        .foregroundStyle(Color.theme(.textPrimary))
                        .accessibilityAddTraits(.isHeader)
                    ForEach(model.clients) { row in
                        NavigationLink(value: TopicRoute(key: row.topicKey)) { ClientThreadRow(row: row) }
                            .buttonStyle(.plain)
                    }
                    if !model.older.isEmpty {
                        Text("Older")
                            .wType(WTokens.TypeScale.title)
                            .foregroundStyle(Color.theme(.textPrimary))
                            .padding(.top, WTokens.Space.sm)
                            .accessibilityAddTraits(.isHeader)
                        ForEach(model.older) { topic in
                            NavigationLink(value: TopicRoute(key: topic.topicKey)) { TopicRow(topic: topic) }
                                .buttonStyle(.plain)
                        }
                    }
                } else if model.topics.isEmpty {
                    if model.loaded {
                        WStateView(kind: .empty, title: String(localized: "Topics appear here once Whimbrel on your computer has built them."))
                    } else {
                        WStateView(kind: .loading, title: String(localized: "Loading…"))
                    }
                }
                if model.clients.isEmpty {
                    ForEach(model.topics) { topic in
                        NavigationLink(value: TopicRoute(key: topic.topicKey)) { TopicRow(topic: topic) }
                            .buttonStyle(.plain)
                    }
                }
                if !model.unfiled.isEmpty {
                    Text("Unfiled")
                        .wType(WTokens.TypeScale.title)
                        .foregroundStyle(Color.theme(.textPrimary))
                        .padding(.top, WTokens.Space.sm)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(model.unfiled) { note in
                        NavigationLink(value: PhoneNoteRoute(id: note.id)) {
                            NoteRow(note: note).padding(WTokens.Space.lg).wCard().contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
            .padding(.horizontal, WTokens.Space.lg)
            .padding(.vertical, WTokens.Space.md)
            .frame(maxWidth: WTokens.Size.contentMax, alignment: .leading)
            .frame(maxWidth: .infinity)
        }
        .themed()
        .background(Color.theme(.backgroundPage).ignoresSafeArea())
        .navigationTitle("Topics")
        .navigationDestination(for: TopicRoute.self) { TopicPageView(key: $0.key, sync: sync) }
        .navigationDestination(for: PhoneNoteRoute.self) { NoteView(id: $0.id, sync: sync) }
        .navigationDestination(for: Int64.self) { MeetingDetailView(meetingId: $0, sync: sync, labels: labels) }
        .task(id: sync.readRevision) { await model.reload(sync: sync) }
        // A status is right for the time it is read ("Due", "Quiet"), so read again when the app comes back.
        .onChange(of: scenePhase) { _, phase in
            if phase == .active { Task { await model.reload(sync: sync) } }
        }
        .refreshable { await sync.syncNow(manual: true) }
    }
}

/// One client in the list: its name, the status as a shape and words, what is owed each way and the next
/// meeting. A row with no status shows only its name.
private struct ClientThreadRow: View {
    let row: PhoneClientThread
    @Environment(\.colorSchemeContrast) private var contrast

    /// The High Contrast theme, or the system's Increase Contrast: status is drawn in the text color.
    private var plainStatus: Bool { contrast == .increased || ThemeStore.shared.selectedId == "high-contrast" }

    var body: some View {
        HStack(alignment: .center, spacing: WTokens.Space.sm) {
            VStack(alignment: .leading, spacing: WTokens.Space.xs) {
                Text(row.name)
                    .wType(WTokens.TypeScale.subtitle)
                    .foregroundStyle(Color.theme(.textPrimary))
                    .multilineTextAlignment(.leading)
                if let status = row.status {
                    Label(ClientThreadText.status(row, status: status), systemImage: ClientThreadText.symbol(status))
                        .wType(WTokens.TypeScale.secondary)
                        .foregroundStyle(Color.theme(ClientThreadText.color(status, plain: plainStatus)))
                    Text(ClientThreadText.counts(row))
                        .wType(WTokens.TypeScale.secondary)
                        .foregroundStyle(Color.theme(.textSecondary))
                        .multilineTextAlignment(.leading)
                    if let next = row.nextMeeting {
                        Text(ClientThreadText.next(next))
                            .wType(WTokens.TypeScale.secondary)
                            .foregroundStyle(Color.theme(.textPrimary))
                            .multilineTextAlignment(.leading)
                        Label(TopicText.dayTime(ms: next.startUnixMs), systemImage: "calendar")
                            .wType(WTokens.TypeScale.time)
                            .foregroundStyle(Color.theme(.accentPrimary))
                    }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold))
                .foregroundStyle(Color.theme(.textSecondary)).accessibilityHidden(true)
        }
        .padding(WTokens.Space.lg)
        .frame(maxWidth: .infinity, minHeight: WTokens.Size.target, alignment: .leading)
        .wCard()
        .contentShape(Rectangle())
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(ClientThreadText.spoken(row))
    }
}

/// One topic in the list: a card with its name, its lead and when the next meeting is.
private struct TopicRow: View {
    let topic: PhoneTopicSnapshot

    var body: some View {
        HStack(alignment: .center, spacing: WTokens.Space.sm) {
            VStack(alignment: .leading, spacing: WTokens.Space.xs) {
                Text(topic.name)
                    .wType(WTokens.TypeScale.subtitle)
                    .foregroundStyle(Color.theme(.textPrimary))
                    .multilineTextAlignment(.leading)
                if let lead = topic.lead {
                    Text(TopicText.lead(lead))
                        .wType(WTokens.TypeScale.secondary)
                        .foregroundStyle(Color.theme(.textSecondary))
                        .multilineTextAlignment(.leading)
                        .lineLimit(3)
                }
                if let next = topic.upcomingMeeting() {
                    Label(TopicText.dayTime(ms: next.startUnixMs), systemImage: "calendar")
                        .wType(WTokens.TypeScale.time)
                        .foregroundStyle(Color.theme(.accentPrimary))
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold))
                .foregroundStyle(Color.theme(.textSecondary)).accessibilityHidden(true)
        }
        .padding(WTokens.Space.lg)
        .frame(maxWidth: .infinity, minHeight: WTokens.Size.target, alignment: .leading)
        .wCard()
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}
