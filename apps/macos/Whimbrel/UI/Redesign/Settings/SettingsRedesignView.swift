import AppKit
import SwiftUI
import WhimbrelUI

/// The Settings window (⌘,).
/// Same sections in the same order, the same search (the `SettingsSearch` registry and matching), the same section
/// jumps from other parts of the app (`pendingSettingsSection`) and the same scroll-and-flash after a search hit.
struct SettingsRedesignView: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        SettingsRedesignHost(suggestions: appState.profileSuggestions)
    }
}

private struct SettingsRedesignHost: View {
    @EnvironmentObject var appState: AppState
    /// The Profile badge counts these.
    @ObservedObject var suggestions: ProfileSuggestionsModel
    /// The window opens on Overview (P2): the status rows and the version first.
    @State private var selection: SettingsSection? = .overview
    @State private var query = ""
    /// The row to scroll to once the chosen section's content is on screen.
    @State private var scrollTarget: String?
    /// The same row, for a section that keeps it in a collapsed group (Connectors, Advanced): the group opens before the scroll.
    @State private var reveal: String?
    @StateObject private var searchState = SettingsSearchState()
    /// "That setting isn't shown right now." under the search field after a hit on a row this state does not draw.
    @State private var hint: String?
    @State private var hintTask: Task<Void, Never>?
    /// New each time the window closes. The secret rows (and the Connectors token sheet) listen for it and drop what was typed
    /// and not saved: closing a window orders it out and may not remove its views (`onDisappear` is not a promise). Nothing else
    /// is rebuilt, so a long export, compact or delete that is running keeps showing that it is running when the window reopens.
    @State private var secretSession = UUID()
    /// The window is on screen: false from its close until it is key again. "Move it to this Mac?" waits for it.
    @State private var windowShown = true

    var body: some View {
        WSettingsWindow(
            items: SettingsRedesign.navItems(pendingSuggestions: suggestions.pending.count),
            selection: selection?.rawValue,
            onSelect: { selection = SettingsSection(rawValue: $0); clearHint() },
            query: $query,
            searchPlaceholder: String(localized: "Search settings"),
            // The cloud apps entry only for accounts the Worker has allowed, as the card itself.
            results: SettingsRedesign.results(for: query).filter {
                appState.mcpRelay.access.showsCard || $0.id != SettingsAnchorID.connectorsCloudApps.rawValue
            },
            onOpenResult: choose,
            pickerLabel: String(localized: "Section", comment: "Label of the menu that picks a Settings section when the window is narrow or the text is large."),
            scrollTarget: $scrollTarget,
            // A gallery click rebuilds this window (`ThemedRoot`); land back on the card, not the top.
            onScrolled: { id in
                searchState.flash(id)
                announceShowing(id)
                // The group has opened by now. Cleared, so the same hit chosen again is a new hand-off, and opening Connectors
                // later from the sidebar does not open Advanced on its own.
                reveal = WSettingsHandoff.afterScroll(target: reveal, done: id)
            },
            onMissing: { id in
                reveal = WSettingsHandoff.afterScroll(target: reveal, done: id)
                showHint(String(localized: "That setting isn't shown right now.", comment: "Shown under the Settings search field when the chosen result is a row this state does not draw, such as Manage subscription on the free plan."))
            },
            hint: hint,
            restoreScroll: { SkinStore.shared.takeGalleryScrollTarget() },
            detail: { content }
        )
        .settingsRedesignThemed()
        .environment(\.settingsSearchState, searchState)
        .background(WindowCloseObserver(onClose: {
            secretSession = UUID()
            windowShown = false
        }, onKey: { windowShown = true }))
        // Turning Away Mode on while another Mac runs it (`AppState.setAwayFromSettings`). Asked here, not in the
        // Meetings pane, so it shows on any pane, and when Settings opens again after closing during the pull (#1318).
        .confirmationDialog(
            appState.awayMoveAsk.map { String(localized: "Away Mode runs on \(appState.deviceLabel(for: $0)). Move it to this Mac?", comment: "Question when turning on Away Mode here while another Mac runs it. The placeholder is that Mac's name.") } ?? "",
            // Answered only by its buttons (Escape is Cancel), so closing the window keeps the question.
            isPresented: Binding(get: { windowShown && appState.awayMoveAsk != nil }, set: { _ in }),
            titleVisibility: .visible
        ) {
            Button(String(localized: "Move", comment: "Button that moves Away Mode to this Mac.")) {
                appState.answerAwayMove(true)
            }
            Button(String(localized: "Cancel"), role: .cancel) { appState.answerAwayMove(false) }
        }
        .frame(minWidth: 640, minHeight: 480)
        .onAppear(perform: showPendingSection)
        .onChange(of: appState.pendingSettingsSection) { _, _ in showPendingSection() }
        .onChange(of: appState.pendingSettingsAnchor) { _, _ in showPendingSection() }
        .onChange(of: query) { _, _ in clearHint() }
    }

    private func clearHint() {
        hintTask?.cancel()
        hint = nil
    }

    /// Shows the hint and says it to VoiceOver; it goes away by itself, or as soon as the person types or picks a section.
    private func showHint(_ text: String) {
        hintTask?.cancel()
        hint = text
        announce(text)
        hintTask = Task {
            try? await Task.sleep(nanoseconds: 6_000_000_000)
            guard !Task.isCancelled else { return }
            hint = nil
        }
    }

    /// The row was found: the tint is the sighted cue, this is the VoiceOver one.
    private func announceShowing(_ id: String) {
        guard let title = SettingsSearch.entries.first(where: { $0.id == id })?.localizedTitle else { return }
        let format = String(localized: "Showing %@.", comment: "Said by VoiceOver after a Settings search result is chosen and its row is on screen. The placeholder is the setting's name.")
        announce(WJumpNotice.after(found: true, title: title, shownFormat: format, hiddenText: "").text)
    }

    private func announce(_ text: String) {
        NSAccessibility.post(element: NSApp as Any, notification: .announcementRequested,
                             userInfo: [.announcement: text, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }

    /// Opens the entry's section, clears the search and scrolls to the row once it is on screen.
    private func choose(_ id: String) {
        guard let section = SettingsRedesign.section(forResult: id) else { return }
        selection = section
        query = ""
        reveal = id
        scrollTarget = id
    }

    /// Lands on the section a button elsewhere asked for (`OpenAIProvidersSettingsButton`). Every button that asks for AI
    /// is about setting it up, so AI opens on Providers.
    private func showPendingSection() {
        // A row asked for by id lands like a search hit: its section, the page that holds it, and the row marked.
        if let anchor = appState.pendingSettingsAnchor {
            appState.pendingSettingsAnchor = nil
            appState.pendingSettingsSection = nil
            choose(anchor)
            return
        }
        guard let section = appState.pendingSettingsSection else { return }
        appState.pendingSettingsSection = nil
        if section == .ai { openAIProviders(); return }
        query = ""
        selection = section
    }

    /// Opens AI on its Providers page, or on its first page while that shows "Pick where AI runs" (#1338). Handed off
    /// like a search hit, so the page opens before the window scrolls to its top.
    private func openAIProviders() {
        selection = .ai
        query = ""
        reveal = WAISettingsView.providersPage
        scrollTarget = WAISettingsView.providersPage
    }

    private var content: some View { sections.environment(\.wSecretClearToken, secretSession) }

    @ViewBuilder
    private var sections: some View {
        let highlighted = searchState.highlighted
        switch selection {
        case .overview:
            // The same page as the main window's Settings entry. Its rows set the pending section, which this window picks up.
            StatusOverviewView(inSettingsWindow: true)
        case .general:
            GeneralSettingsRedesignView(openAISettings: openAIProviders, highlighted: highlighted)
        case .profile:
            ProfileSettingsRedesignView(highlighted: highlighted)
        case .plan:
            PlanSettingsRedesignView(openAISettings: openAIProviders, openDevices: { selection = .devices }, highlighted: highlighted)
        // Search hits in these sections open the page that holds the row first (#1338).
        case .capture: MemoryPrivacySettingsRedesignView(openAISettings: openAIProviders, highlighted: highlighted, reveal: reveal)
        case .meetings: MeetingsSettingsRedesignView(highlighted: highlighted, reveal: reveal)
        case .ai: AISettingsRedesignView(highlighted: highlighted, reveal: reveal)
        case .topics: TopicsSettingsRedesignView(highlighted: highlighted)
        case .devices:
            SyncDevicesSettingsRedesignView(highlighted: highlighted, reveal: reveal, openLibraryKey: { choose(SettingsAnchorID.captureEncryption.rawValue) })
        case .connectors: ConnectorsSettingsRedesignView(highlighted: highlighted, reveal: reveal)
        case .automations: AutomationsSettingsRedesignView(highlighted: highlighted)
        case .diagnostics: DiagnosticsSettingsRedesignView()
        case .none:
            Text("Select a section").foregroundStyle(Color.whimbrelTextSecondary)
        }
    }
}

/// A classic pane inside the redesigned window, in the classic card, until its section is redrawn.
struct ClassicPaneCard<Content: View>: View {
    @ViewBuilder let content: Content

    var body: some View {
        content
            .frame(maxWidth: .infinity, alignment: .leading)
            .whimbrelCard()
    }
}

/// Tells the app when the window this view is in closes (`NSWindow.willCloseNotification`), whether or not SwiftUI removes
/// the view, and when it becomes key (`NSWindow.didBecomeKeyNotification`), as it does when it opens again.
private struct WindowCloseObserver: NSViewRepresentable {
    let onClose: () -> Void
    var onKey: () -> Void = {}

    func makeNSView(context: Context) -> NSView { Anchor(onClose: onClose, onKey: onKey) }
    func updateNSView(_ view: NSView, context: Context) {
        guard let anchor = view as? Anchor else { return }
        anchor.onClose = onClose
        anchor.onKey = onKey
    }

    private final class Anchor: NSView {
        var onClose: () -> Void
        var onKey: () -> Void
        private var tokens: [NSObjectProtocol] = []
        init(onClose: @escaping () -> Void, onKey: @escaping () -> Void) {
            self.onClose = onClose
            self.onKey = onKey
            super.init(frame: .zero)
        }
        required init?(coder: NSCoder) { nil }

        override func viewDidMoveToWindow() {
            super.viewDidMoveToWindow()
            tokens.forEach { NotificationCenter.default.removeObserver($0) }
            tokens = []
            guard let window else { return }
            tokens.append(NotificationCenter.default.addObserver(forName: NSWindow.willCloseNotification, object: window, queue: .main) { [weak self] _ in
                self?.onClose()
            })
            tokens.append(NotificationCenter.default.addObserver(forName: NSWindow.didBecomeKeyNotification, object: window, queue: .main) { [weak self] _ in
                self?.onKey()
            })
        }

        deinit { tokens.forEach { NotificationCenter.default.removeObserver($0) } }
    }
}
