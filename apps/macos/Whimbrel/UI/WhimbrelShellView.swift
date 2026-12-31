import AppKit
import SwiftUI
import OSLog
import WhimbrelUI

/// The meeting-first shell's seven sections.
enum WhimbrelTab: String, CaseIterable, Identifiable {
    case today = "Today"
    case meetings = "Meetings"
    case library = "Library"
    case topics = "Topics"
    case conversations = "Conversations"
    case automations = "Automations"
    case integrations = "Integrations"
    case settings = "Settings"
    /// Notes without a recording (issue 1402). Listed only while `NotesSwitch.enabled`.
    case notes = "Notes"

    var id: String { rawValue }

    var title: String {
        switch self {
        case .today: String(localized: "Today")
        case .meetings: String(localized: "Meetings")
        case .library: String(localized: "Library")
        case .topics: String(localized: "Topics")
        case .conversations: String(localized: "Conversations")
        case .automations: String(localized: "Automations")
        case .integrations: String(localized: "Integrations")
        case .settings: String(localized: "Settings")
        case .notes: String(localized: "Notes")
        }
    }

    /// The Go menu's ⌘ number: ⌘1 to ⌘8 in sidebar order (owner decision, 2026-11-29). Windows uses the same numbers with Ctrl.
    var goKey: Character {
        switch self {
        case .today: "1"
        case .meetings: "2"
        case .library: "3"
        case .topics: "4"
        case .conversations: "5"
        case .automations: "6"
        case .integrations: "7"
        case .settings: "8"
        // After Meetings in the sidebar, but on 9, so the eight numbers people know stay as they are.
        case .notes: "9"
        }
    }

    /// The sections the sidebar and the Go menu list, in order.
    static var visibleTabs: [WhimbrelTab] { tabs(notes: NotesSwitch.enabled) }

    /// The sections in order. Notes sits after Meetings, and only while notes are switched on.
    static func tabs(notes: Bool) -> [WhimbrelTab] {
        let base: [WhimbrelTab] = [.today, .meetings, .library, .topics, .conversations, .automations, .integrations, .settings]
        return notes ? [.today, .meetings, .notes] + base.dropFirst(2) : base
    }

    /// What the one Ask bar, pinned at the foot of every main screen, asks about. Every question starts a new conversation.
    enum PinnedAsk: Equatable {
        /// All of memory, under the Find chips that are showing.
        case everything
        /// The topic page shown: a conversation about that topic (it carries no chips; the topic is its scope).
        case topic(Int64)

        var scope: CoreConversationScope {
            switch self {
            case .everything: return .everything
            case .topic(let id): return .topic(id)
            }
        }
    }

    /// Scope by where you ask: a topic page (`topicId`, the topic shown) asks about that topic; every other screen asks about
    /// everything. Nil on Settings (no Ask there), and where the screen draws a composer of its own, so two bars never stack: an open conversation, and Today
    /// while a meeting records over it (the live meeting has its own Ask). A meeting's own Ask bar steps the bar aside the same
    /// way through `WOwnsAskKey`.
    func pinnedAsk(topicId: Int64?, conversationOpen: Bool, recordingOverToday: Bool) -> PinnedAsk? {
        switch self {
        case .today: return recordingOverToday ? nil : .everything
        case .conversations: return conversationOpen ? nil : .everything
        case .topics: return topicId.map(PinnedAsk.topic) ?? .everything
        case .settings: return nil
        case .meetings, .library, .automations, .integrations, .notes: return .everything
        }
    }
}

struct WhimbrelShellView: View {
    private static let log = Logger(subsystem: "com.mpointer.kestrel", category: "shell")

    @EnvironmentObject var appState: AppState
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings
    @State private var showFirstRun = false
    @StateObject private var homeBridge = HomeRedesignBridge()
    /// The header field and chips Library's Find page shares with the shell.
    @StateObject private var findBridge = FindBridge()
    @State private var homeApps: [CoreCaptureApp] = []
    @State private var showActiveRecordingWarning = false
    // "Later" just hides this banner instance for the version currently staged.
    // updateReadyBanner's `update.version != dismissedUpdateVersion` check below
    // resets this automatically once a *newer* version replaces the staged one --
    // it does NOT re-show on the next 24h check for the same dismissed version:
    // UpdateChecker.shouldDownload() skips re-downloading a version that's
    // already staged, so `downloadedUpdate` never changes and the comparison
    // stays false. No state needed in UpdateChecker itself, which only tracks
    // what's staged on disk, not whether the user has dismissed it.
    @State private var dismissedUpdateVersion: String?

    /// A top-level working screen under the skin's compact header band (`SkinHeaderArea`); the header image is Home's alone.
    private func banded<Screen: View>(_ chrome: WScreenChrome.Screen, @ViewBuilder _ screen: @escaping () -> Screen) -> some View {
        SkinHeaderArea(chromeScreen: chrome, screen: screen)
    }

    var body: some View {
        VStack(spacing: 0) {
            // Lives at the shell level (not inside any one tab's view) so it's visible
            // regardless of which tab is active -- it used to live in TimelineView only,
            // which meant a fully-staged, ready-to-install update was invisible to anyone
            // landing on the now-default Today tab instead of Library.
            updateReadyBanner
            RestoredLibraryBannerView(model: appState.restoredLibraryBanner)

            shell
        }
        .background(Color.whimbrelBackgroundPage)
        .tint(Color.whimbrelAccentPrimary)
        .background(HideWindowTitle())
        // Settings is the native `Settings { SettingsRedesignView() }` scene (⌘,), never embedded here:
        // nesting its NavigationSplitView in the shell's once ballooned the window past the display.
        .onAppear {
            // `TimelineView` used to set this on `.onAppear` at launch (it was the root
            // view) — now it only runs once the user visits the Library tab. Set it here
            // too so the meeting-alert panel's "Start Recording & Open Timeline" action
            // works from app launch, same target window either way.
            appState.openTimeline = { openWindow(id: "timeline") }
            appState.openSettingsWindow = { openSettings() }
            showFirstRun = FirstRun.shouldShow(
                defaults: .standard,
                microphoneGranted: appState.permissions.microphoneGranted,
                screenGranted: appState.permissions.screenRecordingGranted)
            #if DEBUG
            let proofRun = ProofMode.isActive
            #else
            let proofRun = false
            #endif
            // A proof run starts no model download and no benchmark: nobody is there and the numbers should be the app's own.
            if !KeychainAccess.isTestHost, !proofRun {
                LocalModel.configure()
                DispatchQueue.global(qos: .utility).async { AudioConversion.sweepOrphanedTempWAVs() }
                TranscriptionQuality.migrate(modelExists: FileManager.default.fileExists(atPath: TranscriptionService.modelPath.path))
                Task {
                    await appState.modelBootstrap.start()
                    DispatchQueue.global(qos: .utility).async { EngineBenchmark.runIfNeeded() }
                } }
        }
        .plusAiPrompt(syncState: appState.syncState, routing: appState.routing)
        .sheet(item: $appState.prepBriefToShow) { request in
            PrepBriefSheet(key: request.key)
                .environmentObject(appState)
        }
        .sheet(isPresented: $showFirstRun) {
            FirstRunRedesignView(
                profile: ClientThreadsSwitch.enabled ? appState.profile : nil,
                askHotkey: ClientThreadsSwitch.enabled ? appState.hotkeyService.shortcut.displayString : nil
            ) {
                FirstRun.markDone(.standard)
                showFirstRun = false
                // The screen showed the switch: count from now, with a check at once so a person
                // who quits today is still counted.
                InstallCounts.markNoticeSeen(.standard)
                if InstallCounts.isCounted(.standard) { Task { await appState.updateChecker.checkNow() } }
            }
            .environmentObject(appState.permissions)
        }
    }

    /// The selected section's screen.
    @ViewBuilder
    private var detailView: some View {
        switch appState.selectedTab {
        case .today: TodayView()
        case .meetings: banded(.meetings) { MeetingsListView() }
        case .library: banded(.library) { LibraryRedesignScreen() }
        case .topics: banded(.topics) { TopicsView() }
        case .conversations: banded(.conversations) { ConversationsHostView() }
        case .automations: banded(.automations) { AutomationsView() }
        case .integrations: banded(.integrations) { IntegrationsScreen() }
        case .settings: StatusOverviewView()
        case .notes:
            banded(.topics) {
                NotesView(store: appState.coreStore, slowStore: appState.slowStore, unsaved: appState.unsavedNote, deviceId: appState.deviceId, retireDevice: appState.clientControlsBridge().map { bridge in
                    { id in if case .success = await bridge.retireDevice(id) { return true } else { return false } }
                })
            }
        }
    }

    // MARK: Shell

    /// The sidebar icon for a section: the selected skin's icon where the skin has a role for it, else the Thread symbol.
    private func glyph(_ tab: WhimbrelTab) -> String {
        let icons = SkinStore.shared.selected.icons
        switch tab {
        case .today: return icons[.today]
        case .meetings: return icons[.meetings]
        case .library: return "books.vertical"
        case .topics: return "tag"
        case .conversations: return "bubble.left.and.bubble.right"
        case .automations: return icons[.routines]
        case .integrations: return "puzzlepiece.extension"
        case .settings: return icons[.settings]
        case .notes: return "note.text"
        }
    }

    private var shell: some View {
        SwiftUI.TimelineView(.periodic(from: .now, by: appState.activeMeetingId == nil ? 30 : 1)) { context in
            let onHome = appState.selectedTab == .today
            let pinned = appState.selectedTab.pinnedAsk(
                topicId: appState.selectedTopicId,
                conversationOpen: appState.conversationDraft != nil || appState.selectedConversationId != nil,
                recordingOverToday: appState.activeMeetingId != nil)
            WShell(
                items: WhimbrelTab.visibleTabs.map {
                    WShellItem(id: $0.rawValue, glyph: glyph($0), title: $0.title, shortcut: "\u{2318}" + String($0.goKey))
                },
                selection: appState.selectedTab.rawValue,
                onSelect: {
                    let tab = WhimbrelTab(rawValue: $0) ?? .today
                    // Choosing Conversations again from one of its pages goes back to the list.
                    if tab == .conversations, appState.selectedTab == .conversations { appState.showConversationList() }
                    appState.selectedTab = tab
                },
                header: WShellHeader(
                    title: appState.selectedTab.title, subtitle: onHome ? HomeRedesignAdapter.dateLine(context.date) : nil,
                    ask: HomeRedesignAdapter.ask(appState)),
                elements: WHomeElements.resolve(options: SkinStore.shared.selected.archetypeOptions, archetype: SkinStore.shared.selected.archetype.rawValue),
                people: homeBridge.people, appChoices: homeApps.map { WHomeAppChoice(id: $0.appBundleId, name: HomeRedesignAdapter.appName($0.appBundleId)) },
                showsFilters: onHome || (appState.selectedTab == .library && findBridge.showsFilters),
                onSubmit: { query, _ in
                    // Enter searches this device, from any section, and never sends a question to a model.
                    findBridge.shellQueryChanged(query)
                    appState.selectedTab = .library
                    findBridge.searchRequest += 1
                },
                onSetUpAsk: { openSettings() },
                thread: onHome ? homeBridge.thread : [], onThread: { homeBridge.scrollTo($0) },
                memory: HomeRedesignAdapter.memoryState(enabled: appState.activityCaptureEnabled, resumeAt: appState.captureResumeAt, now: context.date, capturing: appState.screenText.isRunning, since: appState.memoryOnSince),
                onWhatIsCaptured: {
                    appState.pendingSettingsSection = .capture
                    openSettings()
                },
                recording: recording(at: context.date),
                level: appState.audio.inputLevel,
                onPause: appState.canPauseRecording ? { appState.pauseRecording() } : nil,
                onResume: appState.recordingPaused ? { appState.resumeRecording() } : nil,
                // Also offered for a start still waiting on its meeting row with its audio on (`canStopStartingRecording`): the same
                // action the menu's End Meeting runs, which stops the audio at once and saves the meeting when its row lands.
                onStop: appState.activeMeetingId == nil && !appState.canStopStartingRecording ? nil : { appState.endActiveMeetingIfNeeded() },
                pauseChoices: {
                    let state = CapturePauseModel.state(captureOn: appState.activityCaptureEnabled, resumeAt: appState.captureResumeAt)
                    if state != .off {
                        WPauseChoices(isPaused: state == .paused, onPause: { appState.pauseCapture($0) }, onResume: { appState.resumeCaptureNow() })
                        Divider()
                    }
                    Button(state == .off ? String(localized: "Turn on memory") : String(localized: "Turn off memory")) {
                        appState.toggleActivityCapture()
                    }
                },
                footer: { sidebarFooter },
                banner: { EmptyView() },
                content: {
                    detailView
                        .environment(\.homeBridge, homeBridge)
                        .environment(\.homeScroll, homeBridge.scroll)
                        .environment(\.findBridge, findBridge)
                },
                initialQuery: findBridge.query, initialFilter: findBridge.filter,
                onQueryChange: { findBridge.shellQueryChanged($0) }, onFilterChange: { findBridge.shellFilterChanged($0) }, push: findBridge.push,
                focusRequest: findBridge.focusRequest, filterTrailing: appState.selectedTab == .library ? findBridge.countText : nil,
                // The one Ask: a bar pinned at the foot of every main screen. Command K goes to it. Enter in the header field only searches.
                pinnedAsk: pinned.map { (scope) -> WHomeAsk in
                    let ask = HomeRedesignAdapter.ask(appState)
                    if case .topic = scope, case .available = ask {
                        return .available(placeholder: String(localized: "Ask about this topic", comment: "Placeholder of the Ask bar at the foot of a topic page: its question is asked about that topic."))
                    }
                    return ask
                },
                onPinnedAsk: { query in
                    guard let scope = pinned else { return }
                    // The chips showing (on Today and Library) carry into a question about everything; a chip that is not on screen never
                    // applies (the same rule as `showsFilters` above).
                    let chips = onHome || (appState.selectedTab == .library && findBridge.showsFilters) ? findBridge.filter : nil
                    appState.startConversation(scope: scope.scope, question: query, filter: chips)
                }
            )
            // While a meeting records, the bar also brings back the small in-meeting window (with client threads).
            .showsMeetingWindow(ClientThreadsSwitch.enabled && appState.activeMeetingId != nil ? { appState.meetingBar.showFromMenu() } : nil)
            .redesignThemed()
            .onAppear { loadHomeApps() }
        }
    }

    /// The apps seen in the last 30 days, for the Apps chip. Read on the store's queue.
    private func loadHomeApps() {
        guard let store = appState.coreStore else { return }
        let end = Int64(Date().timeIntervalSince1970 * 1000), start = end - 30 * 24 * 3600 * 1000
        CoreMemoryStore.accessQueue.async {
            let apps = store.captureApps(startUnixMs: start, endUnixMs: end)
            DispatchQueue.main.async { if apps.map(\.appBundleId) != homeApps.map(\.appBundleId) { homeApps = apps } }
        }
    }

    /// The bar shows while a meeting is recording or being processed, on every section. It offers Pause or Resume and Stop, with the level, and says Paused while the recording is paused.
    private func recording(at now: Date) -> WShellRecording? {
        // The live meeting screen draws the bar itself, at the top of its column: never a second time.
        if appState.activeMeetingId != nil, appState.selectedTab == .today, appState.liveScreenShowing { return nil }
        if appState.activeMeetingId != nil {
            let state = LiveMeetingAdapter.state(
                isProcessing: false, stage: nil, isStarting: false, pause: appState.recordingPause,
                resuming: appState.isResumingRecording, problem: appState.recordingProblem).barState ?? .recording
            return WShellRecording(
                state: state, elapsedSeconds: LiveMeetingAdapter.recordedSeconds(now: now, startedAt: appState.activeMeetingStartedAt, pause: appState.recordingPause))
        }
        // A detected or calendar start whose meeting row is not saved yet: the bar says it is starting and offers Stop (or says Saving
        // once Stop was asked for). A start that is neither (nothing recording yet) draws no bar, as before.
        let stopOffer = MenuBarAdapter.stopOffer(
            hasActiveMeeting: false, isStarting: appState.isStartingMeetingNow, audioLive: false,
            canStopStarting: appState.canStopStartingRecording, stopPendingForRow: appState.isStopPendingForRow)
        if appState.isStartingMeetingNow, stopOffer != .unavailable { return WShellRecording(state: .starting, startingStop: stopOffer) }
        if appState.processingMeetingId != nil { return WShellRecording(state: .processing) }
        return nil
    }

    /// This Mac's name and whether sync is running, under a hairline.
    private var sidebarFooter: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            // Help is its own element: the status lines below are read as one.
            if ClientThreadsSwitch.enabled { helpMenu }
            statusFooter
        }
    }

    /// Help, at the foot of the sidebar: what the menu bar menu also offers.
    private var helpMenu: some View {
        Menu {
            Button("Send Feedback…") { NSWorkspace.shared.open(WhimbrelApp.feedbackMailURL()) }
            Button("Join the Whimbrel Discord…") { NSWorkspace.shared.open(WhimbrelApp.discordURL) }
            Button(String(localized: "Tell a friend", comment: "Settings: heading of the card that copies a message about Whimbrel. Also the name of the row in the menu bar menu.")) { TellAFriend.copy() }
        } label: {
            Label(String(localized: "Help", comment: "Sidebar, at its foot: opens a menu with Send Feedback, Join the Whimbrel Discord and Tell a friend."), systemImage: "questionmark.circle")
                .font(.whimbrelBody(.callout))
        }
        .menuStyle(.borderlessButton)
        .fixedSize()
        .padding(.horizontal, Spacing.md)
    }

    private var statusFooter: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            Divider().overlay(Color.whimbrelBorder)
            ModelStatusLine(bootstrap: appState.modelBootstrap)
            StaleSyncLine(sync: appState.contentSyncCoordinator, offersSyncNow: true)
            HStack(spacing: Spacing.sm) {
                DeviceChip(deviceId: appState.deviceId)
                Text(syncLabel)
                    .font(.whimbrelBody(.caption))
                    .foregroundStyle(Color.whimbrelTextSecondary)
                    .lineLimit(1)
                    .layoutPriority(1)
            }
            .padding(.horizontal, Spacing.md)
            .padding(.bottom, Spacing.sm)
        }
        .accessibilityElement(children: .combine)
    }

    private var syncLabel: String {
        switch appState.syncState.status {
        case .ready: return String(localized: "Synced")
        case .notSignedIn: return String(localized: "Sync off")
        case .error, .rateLimited: return String(localized: "Sync error")
        case .deviceLimit: return String(localized: "Sync limit reached")
        case .waitingForGroupKey: return String(localized: "Approve this Mac")
        case .signingIn, .waitingForApproval: return String(localized: "Setting up sync")
        }
    }

    @ViewBuilder
    private var updateReadyBanner: some View {
        if let update = appState.updateChecker.downloadedUpdate, update.version != dismissedUpdateVersion {
            HStack {
                Text("Update ready: v\(update.version)")
                    .font(.whimbrelBody(.callout))
                Spacer()
                Button("Later") { dismissedUpdateVersion = update.version }
                    .buttonStyle(.whimbrelSecondary)
                Button("Restart Now") { restartIntoUpdate(update) }
                    .buttonStyle(.whimbrelPrimary)
            }
            .padding(Spacing.sm)
            .background(Color.whimbrelAccentPrimary.opacity(0.12))
            .cornerRadius(8)
            .padding(.horizontal, Spacing.md)
            .padding(.top, Spacing.sm)
            .alert("A meeting is currently recording", isPresented: $showActiveRecordingWarning) {
                Button("OK", role: .cancel) {}
            } message: {
                Text("Finish or stop the current recording before restarting to install the update.")
            }
        }
    }

    private func restartIntoUpdate(_ update: UpdateChecker.DownloadedUpdate) {
        if appState.restartIntoUpdate(update) == .recording { showActiveRecordingWarning = true }
    }
}

/// Overview: an at-a-glance status page (#595), the shell's `.settings` tab and (P2) the first section of the Settings window. Each
/// row opens its Settings section in the native Settings window (⌘,); this page never edits anything.
struct StatusOverviewView: View {
    @EnvironmentObject var appState: AppState
    @Environment(\.openSettings) private var openSettings
    /// Drawn as the Settings window's own Overview section: no "Open Settings…" button, the window is already open.
    var inSettingsWindow = false
    @State private var usageTotals: CoreUsageTotals?
    @State private var lastRun: CoreRoutineRunWithName?

    var body: some View {
        // Inside the Settings window the window scrolls and draws the page; on the main window this page does both itself.
        if inSettingsWindow {
            content.onAppear(perform: load)
        } else {
            ScrollView { content }
                .background(Color.whimbrelBackgroundPage)
                .onAppear(perform: load)
        }
    }

    private var content: some View {
            VStack(alignment: .leading, spacing: Spacing.md) {
                Text("Overview")
                    .font(.whimbrelDisplay())
                    .foregroundStyle(Color.whimbrelTextPrimary)
                row("Sync", .devices, syncLines)
                if !planLines.isEmpty { row("Plan", .plan, planLines) }
                row("AI", .ai, aiLines)
                row("Storage", .capture, storageLines)
                row("Updates", .general, updateLines)
                row("Routines", .automations, routineLines)
                // P2: the version on Overview in plain words, not only inside the Updates row.
                Text(Self.versionLine).font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelTextSecondary)
                if !inSettingsWindow {
                    Button("Open Settings…") { openSettings() }
                        .buttonStyle(.whimbrelPrimary)
                }
            }
            .frame(maxWidth: 640, alignment: .leading)
            .padding(Spacing.lg)
            .frame(maxWidth: .infinity, alignment: .leading)
    }

    private func row(_ title: LocalizedStringKey, _ section: SettingsSection, _ lines: [String]) -> some View {
        Button {
            appState.pendingSettingsSection = section
            openSettings()
        } label: {
            HStack(alignment: .top) {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    Text(title)
                        .font(.whimbrelBody(.headline))
                        .foregroundStyle(Color.whimbrelTextPrimary)
                    ForEach(lines, id: \.self) { line in
                        Text(verbatim: line)
                            .font(.whimbrelBody(.caption))
                            .foregroundStyle(Color.whimbrelTextSecondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                Spacer()
                Image(systemName: "chevron.right").foregroundStyle(Color.whimbrelTextSecondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
            .whimbrelCard()
        }
        .buttonStyle(.plain)
    }

    private var syncLines: [String] {
        guard case .ready = appState.syncState.status else {
            if case .notSignedIn = appState.syncState.status { return [String(localized: "Sync is off.")] }
            // A sync that worked and then stopped isn't "setting up" (#590).
            if let line = appState.contentSyncCoordinator.stoppedLine() { return [line] }
            return [String(localized: "Sync is setting up.")]
        }
        var lines: [String] = []
        let devices = appState.syncState.devices.filter { $0.status == "approved" }.count
        if devices > 0 { lines.append(String(localized: "Devices approved: \(devices)")) }
        let content = appState.contentSyncCoordinator
        if let error = content.lastSyncError { lines.append(error) }
        else if let at = content.lastSyncedAt { lines.append(String(localized: "Content last synced \(at.formatted(.relative(presentation: .named)))")) }
        let settings = appState.settingsSyncCoordinator
        if let error = settings.lastSyncError { lines.append(error) }
        else if let at = settings.lastSyncedAt { lines.append(String(localized: "Settings last synced \(at.formatted(.relative(presentation: .named)))")) }
        if let backlog = content.outboxBacklog, let oldest = backlog.oldest,
           SyncTiming.backlogIsStalled(pending: backlog.pending, oldest: oldest, now: Date()) {
            lines.append(String(localized: "Changes waiting to send: \(backlog.pending), the oldest from \(oldest.formatted(.dateTime.month().day().hour().minute()))"))
        }
        return lines
    }

    /// Empty (row hidden) unless sync is ready or at its device limit, or while the plan is unknown. A balance shows only while sync
    /// is ready, so a stale one never appears.
    private var planLines: [String] {
        let state = appState.syncState
        var balance: AIBalance?
        switch state.status {
        case .ready: balance = state.aiBalance
        case .deviceLimit: break
        default: return []
        }
        return PlanStatusLines.lines(plan: state.plan, balance: balance)
    }

    private var aiLines: [String] {
        let routing = appState.routing
        var lines = [String(localized: "Summaries use \(routing.effectiveProvider.displayName), \(routing.preferredModel).")]
        if routing.effectiveProvider == .ollama, let missing = routing.ollamaMissingChoice {
            lines.append(String(localized: "\(missing.chosen) isn't installed; using \(missing.using)."))
        }
        if let totals = usageTotals {
            for id in RoutingSettings.budgetProviders {
                let spent = totals.monthCents(for: id)
                let budget = routing.monthlyBudgetCents[id].map(Int64.init)
                guard spent > 0 || budget != nil else { continue }
                let name = RoutingSettings.Provider(rawValue: id)?.displayName ?? id
                lines.append("\(name): \(AIProvidersSettingsPane.thisMonthLine(spentCents: spent, budgetCents: budget).text)")
            }
        }
        return lines
    }

    private var storageLines: [String] {
        var lines: [String] = []
        if let usage = appState.mediaRetention.lastPlan?.usage { lines.append(MediaRetentionCopy.usage(usage)) }
        let retention = appState.retention
        lines.append(retention.meetingKeepForever
            ? String(localized: "Meetings are kept forever.")
            : String(localized: "Meetings are kept for \(retention.meetingDays) days."))
        return lines
    }

    static var versionLine: String {
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""
        return String(localized: "Whimbrel \(version)")
    }

    private var updateLines: [String] {
        var lines = [Self.versionLine]
        if let update = appState.updateChecker.downloadedUpdate {
            lines.append(String(localized: "Version \(update.version) is ready. Restart to install it."))
        } else {
            switch appState.updateChecker.status {
            case .checking: lines.append(String(localized: "Checking…"))
            case .downloading(let v): lines.append(String(localized: "Downloading v\(v)…"))
            case .upToDate: lines.append(String(localized: "Up to date."))
            case .failed: lines.append(String(localized: "Couldn't check for updates. Try again later."))
            case .idle, .ready: break
            }
        }
        return lines
    }

    private var routineLines: [String] {
        let host = appState.routineHost.primaryDeviceId
        var lines = [host.isEmpty
            ? String(localized: "Routines run on any device.")
            : String(localized: "Routines run on \(appState.deviceLabel(for: host)).")]
        if let run = lastRun {
            let at = Date(timeIntervalSince1970: TimeInterval(run.ranAtUnixMs) / 1000)
            lines.append(String(localized: "Last run: \(run.routineName), \(at.formatted(.relative(presentation: .named)))"))
        }
        return lines
    }

    private func load() {
        appState.mediaRetention.refreshPlan()
        Task { await appState.syncState.refreshAIBalance() }
        guard let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let totals = store.usageTotals()
            let run = store.recentRoutineRuns(limit: 1)?.first
            DispatchQueue.main.async {
                usageTotals = totals
                lastRun = run
            }
        }
    }
}

/// Hides the window's title text ("Whimbrel") but keeps the title string, which other code
/// matches on (`window.title == "Whimbrel"`). The sidebar toggle stays.
private struct HideWindowTitle: NSViewRepresentable {
    func makeNSView(context: Context) -> NSView {
        let view = NSView()
        DispatchQueue.main.async { view.window?.titleVisibility = .hidden }
        return view
    }

    func updateNSView(_ view: NSView, context: Context) {
        DispatchQueue.main.async { view.window?.titleVisibility = .hidden }
    }
}

/// Sidebar footer: what the background model download is doing. Nothing once it's done.
/// Says so when content sync has gone quiet. Rechecks on a timer, because a stuck round
/// publishes nothing.
struct StaleSyncLine: View {
    @ObservedObject var sync: ContentSyncCoordinator
    var inset: CGFloat = Spacing.md
    /// Adds the "Sync now" link under the warning (the sidebar). The Devices pane has its own button.
    var offersSyncNow = false

    var body: some View {
        SwiftUI.TimelineView(.periodic(from: .now, by: 300)) { context in
            if sync.isStale(now: context.date), let last = sync.lastSuccess {
                VStack(alignment: .leading, spacing: Spacing.xs) {
                    Text(sync.retryPossible
                         ? String(localized: "Sync hasn't worked since \(last.formatted(date: .abbreviated, time: .shortened)). Whimbrel keeps trying.")
                         : String(localized: "Sync hasn't worked since \(last.formatted(date: .abbreviated, time: .shortened))."))
                        .font(.whimbrelBody(.caption2))
                        .foregroundStyle(Color.whimbrelError)
                        // A line limit, never `fixedSize(vertical:)`: while the sidebar collapses its width nears zero,
                        // and unbounded wrapping then asked for ~800 pt. The window could not fit that and AppKit looped
                        // on Update Constraints until it aborted (Nov 18 2026, every sidebar toggle while sync was stale).
                        .lineLimit(4)
                    if offersSyncNow {
                        // Compact: one line, link style, so the footer's height stays bounded.
                        SyncNowControl(sync: sync, compact: true)
                    }
                }
                .padding(.horizontal, inset)
            }
        }
    }
}

/// "Sync now": one content sync round on request, with its outcome. Disabled when sync is off or not
/// signed in. The round itself (and its one-at-a-time guard) is `ContentSyncCoordinator.syncNow`.
struct SyncNowControl: View {
    @ObservedObject var sync: ContentSyncCoordinator
    /// Sidebar footer form: the label and outcome share one line and never wrap past it.
    var compact = false
    @StateObject private var model: SyncNowModel

    init(sync: ContentSyncCoordinator, compact: Bool = false) {
        self.sync = sync
        self.compact = compact
        _model = StateObject(wrappedValue: SyncNowModel(
            canSync: { [weak sync] in sync?.canSyncNow ?? false },
            run: { [weak sync] in await sync?.syncNowManually() ?? .unavailable }
        ))
    }

    var body: some View {
        let state = SyncNowModel.buttonState(status: sync.syncStatus, roundRunning: sync.roundInFlight, phase: model.phase)
        HStack(spacing: compact ? Spacing.sm : Spacing.md) {
            Button {
                Task { await model.start() }
            } label: {
                if state == .syncing {
                    HStack(spacing: Spacing.xs) {
                        ProgressView().controlSize(.small)
                        Text("Syncing…")
                    }
                } else {
                    Text("Sync now")
                }
            }
            .buttonStyle(.link)
            .disabled(state != .enabled)
            .accessibilityIdentifier("sync-now-button")
            if let message = model.message {
                Text(message)
                    .foregroundStyle(model.phase == .synced ? Color.whimbrelTextSecondary : Color.whimbrelError)
                    // Bounded, never `fixedSize`: see `StaleSyncLine`.
                    .lineLimit(compact ? 1 : 3)
            }
        }
        .font(.whimbrelBody(compact ? .caption2 : .caption))
        .lineLimit(compact ? 1 : 3)
        // The "Synced" line goes away by itself; an error stays until the next try.
        .task(id: model.phase) {
            guard model.phase == .synced else { return }
            try? await Task.sleep(nanoseconds: 5 * 1_000_000_000)
            if !Task.isCancelled { model.clearOutcome() }
        }
    }
}

private struct ModelStatusLine: View {
    @ObservedObject var bootstrap: ModelBootstrap

    var body: some View {
        switch bootstrap.phase {
        case .idle, .ready:
            EmptyView()
        case .downloading(let fraction, _):
            VStack(alignment: .leading, spacing: Spacing.xs) {
                ProgressView(value: fraction)
                Text("Downloading models. Keyword search works now; search by meaning starts when this finishes.")
                    .font(.whimbrelBody(.caption2))
                    .foregroundStyle(Color.whimbrelTextSecondary)
                    // Bounded for the same reason as `StaleSyncLine`: the sidebar's width nears zero as it collapses.
                    .lineLimit(5)
            }
            .padding(.horizontal, Spacing.md)
        case .failed:
            HStack(spacing: Spacing.sm) {
                Text("Couldn't download models.")
                    .font(.whimbrelBody(.caption2))
                    .foregroundStyle(Color.whimbrelTextSecondary)
                Button("Try Again") { Task { await bootstrap.start() } }
                    .font(.whimbrelBody(.caption2))
                    .buttonStyle(.link)
            }
            .padding(.horizontal, Spacing.md)
        }
    }
}

// MARK: Integrations (P2 item 7)

/// The Integrations section: every integration with its state, built from the connectors this Mac has. Connect runs the same
/// sign-in Settings → Connectors runs; Manage and Set up open the Settings section where it is changed. Nothing here signs in,
/// syncs or stores on its own.
struct IntegrationsScreen: View {
    @EnvironmentObject var appState: AppState

    var body: some View {
        IntegrationsBody(
            appState: appState, calendar: appState.calendarConnectorState, gmail: appState.gmailConnectorState,
            outlook: appState.outlook365ConnectorState, permissions: appState.permissions, server: appState.mcpServerProcess)
    }
}

private struct IntegrationsBody: View {
    let appState: AppState
    @ObservedObject var calendar: CalendarConnectorState
    @ObservedObject var gmail: GmailConnectorState
    @ObservedObject var outlook: Outlook365ConnectorState
    @ObservedObject var permissions: PermissionsManager
    @ObservedObject var server: McpServerProcessManager
    @AppStorage(VaultSettings.enabledKey) private var vaultOn = false
    @Environment(\.openSettings) private var openSettings
    private let presentation = WindowPresentationContextProvider()

    var body: some View {
        WIntegrationsView(
            model: IntegrationsAdapter.model(IntegrationsAdapter.Input(
                calendar: IntegrationsAdapter.Accounts(emails: calendar.accounts.map(\.email), connecting: calendar.addAccountState == .connecting, needsReconnect: !calendar.needsReconnect.isEmpty, error: IntegrationsAdapter.error(calendar.addAccountState)),
                gmail: IntegrationsAdapter.Accounts(emails: gmail.accounts.map(\.email), connecting: gmail.addAccountState == .connecting, needsReconnect: !gmail.needsReconnect.isEmpty, error: IntegrationsAdapter.error(gmail.addAccountState)),
                outlook: IntegrationsAdapter.Accounts(emails: outlook.accounts.map(\.email), connecting: outlook.addAccountState == .connecting, needsReconnect: false, error: IntegrationsAdapter.error(outlook.addAccountState)),
                appleCalendar: permissions.calendarGranted, mcpServerOn: server.enabled, vaultOn: vaultOn)),
            actions: WIntegrationsActions(connect: connect, manage: manage))
        .redesignThemed()
    }

    private func settings(_ section: SettingsSection) {
        appState.pendingSettingsSection = section
        openSettings()
    }

    private func connect(_ id: String) {
        switch id {
        case "googleCalendar": Task { await calendar.addAccount(presentationContextProvider: presentation) }
        case "gmail": Task { await gmail.addAccount(presentationContextProvider: presentation) }
        case "outlook": Task { await outlook.addAccount(presentationContextProvider: presentation) }
        case "appleCalendar": permissions.requestCalendarOrOpenSettings { settings(.general) }
        case "obsidian": settings(.capture)
        default: settings(.connectors)
        }
    }

    private func manage(_ id: String) {
        switch id {
        case "obsidian": settings(.capture)
        case "appleCalendar": permissions.requestCalendarOrOpenSettings { settings(.general) }
        default:
            if let anchor = IntegrationsAdapter.manageAnchor(id) {
                appState.pendingSettingsAnchor = anchor.rawValue
                openSettings()
            } else {
                settings(.connectors)
            }
        }
    }
}

enum IntegrationsAdapter {
    /// The Settings row Manage opens for a connector: its own page in Connectors, not the list (issue 1392). Nil for an
    /// integration whose settings live elsewhere or that has no row.
    static func manageAnchor(_ id: String) -> SettingsAnchorID? {
        switch id {
        case "gmail": return .connectorsGmail
        case "googleCalendar": return .connectorsCalendar
        case "outlook": return .connectorsOutlook
        case "mcp": return .connectorsMcp
        default: return nil
        }
    }

    struct Accounts: Equatable {
        var emails: [String]
        var connecting: Bool
        var needsReconnect: Bool
        /// Why the last sign-in failed (the Connectors pane shows the same words), shown under the tile's Connect.
        var error: String? = nil
    }

    struct Input: Equatable {
        var calendar: Accounts
        var gmail: Accounts
        var outlook: Accounts
        var appleCalendar: Bool
        var mcpServerOn: Bool
        var vaultOn: Bool
    }

    static func error(_ state: AddAccountState) -> String? {
        if case .error(let message) = state { return message }
        return nil
    }

    /// An account-based integration: Connected (to one address, or "2 accounts"), needing a sign-in again, connecting, or available.
    static func state(_ a: Accounts) -> WIntegrationState {
        if a.emails.isEmpty { return a.connecting ? .connecting : .available }
        if a.needsReconnect { return .needsAttention(String(localized: "Sign in again", comment: "State of an integration in Integrations: an account's sign-in has to be renewed.")) }
        return .connected(detail: a.emails.count == 1 ? a.emails[0] : String(localized: "\(a.emails.count) accounts", comment: "Under a connected integration in Integrations: how many accounts are connected."))
    }

    static func model(_ input: Input) -> WIntegrationsModel {
        let connect = String(localized: "Connect", comment: "Button on an integration in Integrations: signs in to it.")
        let setUp = String(localized: "Set up", comment: "Button on an integration in Integrations that is set up in Settings.")
        return WIntegrationsModel(
            labels: WIntegrationsLabels(
                title: String(localized: "Integrations"),
                intro: String(localized: "Connect the tools Whimbrel reads from and works with. Each one shows whether it is connected.", comment: "Line at the top of Integrations."),
                search: String(localized: "Search integrations", comment: "Placeholder of the search field in Integrations."),
                all: String(localized: "All", comment: "Filter chip in Integrations: every integration."),
                connected: String(localized: "Connected", comment: "Filter chip and state in Integrations."),
                available: String(localized: "Available", comment: "Filter chip in Integrations: integrations that can be connected."),
                comingSoon: String(localized: "Coming soon", comment: "Filter chip and state in Integrations: integrations not built yet."),
                manage: String(localized: "Manage", comment: "Button on a connected integration in Integrations: opens its settings."),
                connecting: String(localized: "Connecting", comment: "State of an integration in Integrations while its sign-in is open."),
                noMatches: String(localized: "No integration matches.", comment: "Integrations when the search or chip leaves nothing."),
                on: String(localized: "On", comment: "Spoken state of a switch that is on.")),
            integrations: [
                WIntegration(id: "gmail", name: String(localized: "Gmail"),
                             detail: String(localized: "Sends the emails your routines draft, such as the end-of-day recap.", comment: "What Gmail does, in Integrations."),
                             glyph: "envelope", state: state(input.gmail), connectTitle: connect, note: input.gmail.error),
                WIntegration(id: "googleCalendar", name: String(localized: "Google Calendar"),
                             detail: String(localized: "Your meetings on Today, and briefs before them.", comment: "What Google Calendar does, in Integrations."),
                             glyph: "calendar", state: state(input.calendar), connectTitle: connect, note: input.calendar.error),
                WIntegration(id: "appleCalendar", name: String(localized: "Apple Calendar"),
                             detail: String(localized: "The calendars on this Mac, on Today.", comment: "What Apple Calendar does, in Integrations."),
                             glyph: "calendar.badge.clock", state: input.appleCalendar ? .connected(detail: nil) : .available, connectTitle: connect),
                WIntegration(id: "outlook", name: String(localized: "Outlook 365"),
                             detail: String(localized: "Your Microsoft calendar and mail.", comment: "What Outlook 365 does, in Integrations."),
                             glyph: "envelope.badge", state: state(input.outlook), connectTitle: connect, note: input.outlook.error),
                WIntegration(id: "mcp", name: String(localized: "AI apps (MCP)", comment: "Name of the Whimbrel MCP server in Integrations."),
                             detail: String(localized: "Let Claude and other AI apps ask your work memory, with the access you choose.", comment: "What the MCP server does, in Integrations."),
                             glyph: "point.3.connected.trianglepath.dotted", state: input.mcpServerOn ? .on : .available, connectTitle: setUp),
                WIntegration(id: "obsidian", name: String(localized: "Obsidian"),
                             detail: String(localized: "Writes your meeting notes into a folder in your vault.", comment: "What the Obsidian export does, in Integrations."),
                             glyph: "books.vertical", state: input.vaultOn ? .on : .available, connectTitle: setUp),
                // Owner decision: these four show as Coming soon, with no date.
                WIntegration(id: "slack", name: String(localized: "Slack"), detail: "", glyph: "number", state: .comingSoon, connectTitle: connect),
                WIntegration(id: "notion", name: String(localized: "Notion"), detail: "", glyph: "doc.text", state: .comingSoon, connectTitle: connect),
                WIntegration(id: "zoom", name: String(localized: "Zoom"), detail: "", glyph: "video", state: .comingSoon, connectTitle: connect),
                WIntegration(id: "teams", name: String(localized: "Microsoft Teams"), detail: "", glyph: "person.2", state: .comingSoon, connectTitle: connect),
            ])
    }
}
