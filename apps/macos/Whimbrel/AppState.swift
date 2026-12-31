import AppKit
import ApplicationServices
import Combine
import Foundation
import os
import UserNotifications
import WhimbrelUI

/// The last summary failure per meeting, until a summary succeeds or it is cleared.
struct SummaryFailures: Equatable {
    private var byMeeting: [Int64: CoreLLMError] = [:]

    subscript(meetingId: Int64) -> CoreLLMError? { byMeeting[meetingId] }

    /// A success clears, a failure replaces, a call that never ran (no store, invalid usage) leaves it.
    mutating func record<T>(_ outcome: Result<T, CoreLLMError>?, meetingId: Int64) {
        switch outcome {
        case .success?: byMeeting[meetingId] = nil
        case .failure(let error)?: byMeeting[meetingId] = error
        case nil: break
        }
    }

    mutating func clear(meetingId: Int64) { byMeeting[meetingId] = nil }
}

/// FR-CAP-5: global capture on/off, always reflected in the menu bar; FR-ONB-2: the app
/// runs with partial permission grants and reports which capabilities are inactive and why.
@MainActor
final class AppState: ObservableObject {
    @Published private(set) var activityCaptureEnabled = false {
        // Read only by the memory rule (`WMemoryHold`).
        didSet { if activityCaptureEnabled, !oldValue { memoryOnSince = Date() } }
    }
    /// When work memory was last switched on, or when the app launched. A memory that is on and not saving is called a problem
    /// only once this is a few seconds old (`WMemoryHold`), so the moment after launch, a turn-on or a timed pause is not alarmed.
    private(set) var memoryOnSince = Date()
    /// When a timed pause of capture ends, device-local and never synced. Nil unless a timed
    /// pause is in effect (docs/ui-redesign/screens/home.md).
    @Published private(set) var captureResumeAt: Date? = UserDefaults.standard.object(forKey: AppState.captureResumeAtKey) as? Date
    private var capturePauseTimer: Timer?
    static let captureResumeAtKey = "com.mpointer.whimbrel.capture.resumeAt"
    /// Set while a meeting is actively being recorded — the row id to complete when the
    /// meeting ends, and its title for display. All 3 trigger paths (manual
    /// `startManualMeeting()`, calendar/detected via `startCapture(for:)`) produce a real
    /// row here, independent of activity capture's own on/off state (FR-MTG-14).
    @Published private(set) var activeMeetingId: Int64? {
        didSet { syncRecordingGate() }
    }
    /// Start of the active meeting (the original start for a continued one); drives the menu bar elapsed time.
    @Published private(set) var activeMeetingStartedAt: Date? {
        didSet { restartMenuBarElapsedTimer() }
    }
    /// The menu bar's recording label ("1:05"), nil when nothing records. Refreshed by a
    /// plain 30 s timer, not a TimelineView: inside the MenuBarExtra label a TimelineView
    /// rescheduled itself on every redraw (macOS 26), a main-thread loop that froze the
    /// app and grew memory without bound for as long as a meeting recorded.
    @Published private(set) var menuBarElapsed: String?
    private var menuBarElapsedTimer: Timer?
    @Published private(set) var activeMeetingTitle: String?
    /// The active meeting continues an earlier one (a restart within the continue window;
    /// see `MeetingContinuation`). The recording header shows "Continued".
    @Published private(set) var activeMeetingIsContinued = false
    /// The active meeting's current part (1-based), completed in `endMeeting`.
    private var activePartIndex: Int64?
    /// The detected app the active meeting came from, told in `endMeeting` so a rejoin
    /// is detected again.
    private var activeMeetingBundleID: String?
    /// The calendar event the active meeting records, told in `endMeeting` so a rejoin
    /// before the event's end prompts again as the same calendar meeting.
    private var activeCalendarEvent: MeetingContinuation.CalendarEvent?
    /// The calendar meeting that ended last: a detected rejoin of its call continues it
    /// (`MeetingContinuation.calendarFallbackMatches`).
    private var lastEndedCalendarMeeting: MeetingContinuation.EndedCalendarMeeting?
    /// The notes typed into the meeting that ended last, carried into its next part if it
    /// continues before part 1's transcript has stored them.
    private var lastEndedMeetingNotes: (id: Int64, notes: String)?
    /// The active recording's call link (its event's, or a browser detection's): what
    /// `MeetingSplit` compares the next calendar meeting's link against.
    private var activeCallLink: DetectedConferenceLink?
    /// Polls a detected meeting's own app UI for a running participant-count hint
    /// (see `ParticipantCountEstimator`) — started in `finishStartingCapture` for
    /// `.detected`-sourced meetings only, stopped/cleared in `endMeeting`. Calendar
    /// and manual meetings never set this — they already have a real attendee count
    /// or none at all.
    private var participantCountEstimator: ParticipantCountEstimator?
    /// Saves shared slides from the meeting window while any meeting records. Created for
    /// every meeting by `startMeetingSnapshots`, running only while `snapshotSettings.enabled`
    /// (the setting pauses and resumes it); released in `endMeeting`.
    private var meetingSnapshotService: MeetingSnapshotService?
    /// FR-MTG-5: the notes a continued or rejoined meeting carries over, handed to transcription when the
    /// recording ends. In memory only; what is typed during a meeting goes to the autosaved draft
    /// (`ActiveNoteAutosaveController`) and is combined with this by `LiveNotesMerge`.
    @Published var meetingNotes: String = ""
    /// Timeline's Recent list hides screen-text capture items by default (meetings only)
    /// since raw screen scrapes read as noisy/sensitive next to meeting records — this
    /// toggle opts back in. Local-only display preference, not synced across devices,
    /// matching this app's existing simple-local-setting pattern (see `SyncState.deviceName`).
    @Published var showScreenCaptures: Bool = UserDefaults.standard.bool(forKey: "com.mpointer.kestrel.showScreenCaptures") {
        didSet {
            UserDefaults.standard.set(showScreenCaptures, forKey: "com.mpointer.kestrel.showScreenCaptures")
        }
    }
    /// MeetingDetailView's transcript/list body text size — the summary editor uses
    /// `readingFontSize + 2`, preserving that view's original 13pt/15pt size
    /// relationship. Local-only display preference, not synced across devices, matching
    /// `showScreenCaptures`'s own simple-local-setting pattern. Default (13) matches the
    /// smaller size's original hardcoded value.
    @Published var readingFontSize: Double = UserDefaults.standard.object(forKey: "com.mpointer.kestrel.readingFontSize") as? Double ?? 13 {
        didSet {
            UserDefaults.standard.set(readingFontSize, forKey: "com.mpointer.kestrel.readingFontSize")
        }
    }
    /// FR-MTG-5: which meeting `transcriptionQueue` is currently working on, and
    /// which stage — nil/nil when nothing is in flight. The automatic pipeline runs
    /// entirely on background queues with no other visible progress signal, which was a
    /// real source of user confusion (no way to tell it was even running).
    @Published private(set) var processingMeetingId: Int64?
    @Published private(set) var processingStage: String?
    /// Why each meeting's last summary attempt (automatic or Regenerate) failed, until one
    /// succeeds. In memory only: core keeps no per-meeting failure, so a relaunch forgets it.
    @Published private(set) var summaryFailures = SummaryFailures()

    private func recordSummaryOutcome<T>(_ outcome: Result<T, CoreLLMError>?, meetingId: Int64) {
        summaryFailures.record(outcome, meetingId: meetingId)
    }

    /// Drops a meeting's kept failure: the user changed what the next summary would use, or
    /// the meeting is gone.
    func clearSummaryFailure(meetingId: Int64) {
        summaryFailures.clear(meetingId: meetingId)
    }

    /// Bumped by every `startCapture`/`beginManualCapture`/`stopCapture` call.
    /// `finishStartingCapture`/`finishStartingManualCapture` compare their own captured
    /// value against the current one before proceeding — if they differ, a stop (or a
    /// newer start) happened during the async `insertMeeting` round-trip, and that
    /// continuation must NOT resume capture or overwrite state a later call already set
    /// up.
    private var captureGeneration = 0
    /// Synchronous re-entrancy guard for meeting-starting specifically (manual,
    /// calendar, and detected all share this) -- set true immediately when a start
    /// begins, before any async `insertMeeting` round-trip, so a rapid second start
    /// attempt during that gap is blocked even though `activeMeetingId` itself isn't
    /// set until the round-trip completes. Cleared at the top of
    /// `finishStartingCapture`/`finishStartingManualCapture`, regardless of outcome.
    /// Previously this role was served by `captureEnabled` itself (shared with
    /// activity capture) -- now that the two are independent, meeting-starting needs
    /// its own dedicated lock.
    private var isStartingMeeting = false {
        didSet { syncRecordingGate() }
    }
    /// A detected or calendar start turns its audio on before its meeting row exists (see
    /// `startCapture(for:)`). True from that moment until the start finishes. While it is set and the
    /// row is not there yet, a Stop has nothing to end but must still stop the audio (`StartStopRules`).
    private var audioStartedAhead = false
    /// The audio start `startCapture(for:)` launched, so a stop that arrives while it is still opening
    /// the streams can wait for it to settle (`finishStartingCapture`).
    private var pendingAudioStart: Task<Void, Never>?
    /// Whether that task got as far as starting the audio (a Stop can arrive before it runs).
    private var audioStartBegan = false
    /// A Stop arrived during the start: the audio is already off, and the start finishes through the
    /// normal end of a meeting once its row lands. `startStopReason` is the end reason it carries.
    private var startStopRequested = false
    private var startStopReason: MeetingEndDetector.EndReason?
    /// Set when the completion of a stopped start has waited for the audio start to settle.
    private var startAudioSettled = false
    /// True only while a stopped start publishes its row id, so the live-meeting side effects (the
    /// in-meeting bar, live transcript) are not started for a recording that is already over.
    private var endingStoppedStart = false
    private var recordingGateTimer: Timer?
    /// Set once by `WhimbrelShellView`'s `.onAppear` (which has real access to
    /// `@Environment(\.openWindow)`) — used by the meeting-alert panel's "Start
    /// Recording & Open Timeline" action. `AppState` itself has no SwiftUI environment
    /// access of its own.
    var openTimeline: (() -> Void)?
    /// Opens the Settings window; set by `WhimbrelShellView`'s `.onAppear` alongside `openTimeline`.
    var openSettingsWindow: (() -> Void)?
    /// Opens a meeting's window; set by `WhimbrelShellView`'s `.onAppear` alongside `openTimeline`.
    private var openMeetingWindow: ((Int64) -> Void)?
    /// A meeting asked for (alert click, `whimbrel://` link) before the opener was set.
    private var meetingToOpen: Int64?
    /// Where an opened meeting should seek to, in centiseconds; the meeting page consumes it.
    @Published var pendingMeetingSeek: (meetingId: Int64, atCs: Int64)?
    /// The shell's selected tab, here rather than in `WhimbrelShellView` so other screens
    /// (Today's "Review" button) can switch tabs.
    @Published var selectedTab: WhimbrelTab = .today
    /// The topic the Topics tab shows; nil picks the first one.
    @Published var selectedTopicId: Int64?

    // MARK: Notes (issue 1402)

    /// A request for a new note. `topicKey`: file it under that topic with its first save.
    struct NewNoteRequest: Equatable {
        let serial: Int
        let topicKey: String?
    }

    /// The latest "New note" (the Notes page, the menu, a topic page); nil until one is asked for.
    @Published var newNoteRequest: NewNoteRequest?
    /// A note the Notes page should open (from a topic page or a citation); the page clears it.
    @Published var noteToOpen: String?

    /// Text the Notes page could not store when it went away (a failed save, a full note). It outlives the page, which
    /// shows it again on return.
    let unsavedNote = UnsavedNoteHolder()

    /// Shows the Notes page with a new, empty note.
    func newNote(topicKey: String? = nil) {
        guard NotesSwitch.enabled else { return }
        newNoteRequest = NewNoteRequest(serial: (newNoteRequest?.serial ?? 0) + 1, topicKey: topicKey)
        selectedTab = .notes
    }

    /// Shows the Notes page with that note open.
    func openNote(id: String) {
        guard NotesSwitch.enabled else { return }
        noteToOpen = id
        selectedTab = .notes
    }

    /// Opens the note a citation holds (its `items` row).
    func openNote(forItem itemId: Int64) {
        guard NotesSwitch.enabled, let store = coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let id = store.noteId(forItem: itemId)
            DispatchQueue.main.async { [weak self] in
                if let id { self?.openNote(id: id) }
            }
        }
    }

    /// Shows topic `id` on the Topics tab (a topic chip, a link).
    func openTopic(_ id: Int64) {
        selectedTopicId = id
        selectedTab = .topics
        openTimeline?()
    }
    /// The conversation the Conversations tab shows; nil shows the list.
    @Published var selectedConversationId: Int64?

    /// Sends a conversation's id once its generated title replaced the placeholder, so an open page shows it.
    let conversationTitleUpdated = PassthroughSubject<Int64, Never>()

    /// A conversation not stored yet, shown on the Conversations tab: New conversation, or a
    /// question asked on the Conversations tab or a topic page. Its row is made once its first answer is in, so a
    /// page left empty, or a first question that fails, leaves nothing behind.
    struct ConversationDraft: Identifiable, Equatable {
        let id = UUID()
        let scope: CoreConversationScope
        /// Asked as soon as the page is ready; nil for an empty page.
        let question: String?
        /// The People, Apps and Dates chips that were showing where it was asked (P1: they carry into the conversation). The
        /// first question obeys all three; Dates and Apps are kept with the conversation for its follow-ups, as Find kept them.
        var filter: WHomeFilter? = nil

        /// A trimmed question (nil when blank), and the chips only for a question about everything (a topic or meeting has its own scope).
        static func make(scope: CoreConversationScope, question: String?, filter: WHomeFilter?) -> ConversationDraft {
            let text = question?.trimmingCharacters(in: .whitespacesAndNewlines)
            let kept = scope == .everything && filter?.isEmpty == false ? filter : nil
            return ConversationDraft(scope: scope, question: text?.isEmpty == false ? text : nil, filter: kept)
        }
    }

    /// The unsaved conversation the Conversations tab shows; it wins over `selectedConversationId`.
    @Published var conversationDraft: ConversationDraft?

    /// Shows conversation `id` on the Conversations tab (Continue as a conversation, a row in the list).
    func openConversation(id: Int64) {
        conversationDraft = nil
        selectedConversationId = id
        selectedTab = .conversations
        openTimeline?()
    }

    /// Opens a new conversation asking about `scope`, asking `question` first when there is one.
    /// Nothing is stored until an answer is in.
        func startConversation(scope: CoreConversationScope, question: String?, filter: WHomeFilter? = nil) {
        conversationDraft = ConversationDraft.make(scope: scope, question: question, filter: filter)
        selectedTab = .conversations
        openTimeline?()
    }

    /// The Conversations tab shows its list again.
    func showConversationList() {
        conversationDraft = nil
        selectedConversationId = nil
    }

    /// Set by the ⌘F and ⌘N menu commands and cleared by Library once it acts on them.
    /// Flags rather than events, so a request made before Library is on screen still
    /// lands when it appears.
    @Published var pendingLibrarySearch = false
    /// Home's search chips carried into Library search (`requestLibrarySearch(query:filter:)`).
    @Published var pendingLibraryFilter: (query: String, filter: LibraryCaptureFilter)?
    /// A Settings section to show the next time Settings is shown (or now, if it is open).
    @Published var pendingSettingsSection: SettingsSection?
    /// A Settings row (a search anchor id) to open the next time Settings is shown, on the page that holds it, as a
    /// search hit does (issue 1392: Manage on a connector opens that connector's page).
    @Published var pendingSettingsAnchor: String?
    /// Set to show Settings → Storage's Free up space sheet (the low-disk notice and line).
    @Published var showFreeUpSpace = false
    private var lowDiskTimer: Timer?
    /// The Meeting Prep brief the main window shows in a sheet (a notification click, Routines' "Open brief").
    @Published var prepBriefToShow: PrepBriefRequest?

    /// Opens (or, if open, closes) the hotkey panel for `frontmost`.
    func toggleHotkeyPanel(frontmost: HotkeyPanelModel.Frontmost?) {
        hotkeyPanel.toggle(frontmost: frontmost)
    }

    /// The menu-bar entry: the app the user was in before the menu opened (Whimbrel itself
    /// if that is where they were, which the panel reports as excluded).
    func openHotkeyPanelFromMenu(menuOpenedAt: Date) {
        let frontmost = frontmostTracker.appBeforeMenu(openedAt: menuOpenedAt, ownBundleId: Bundle.main.bundleIdentifier)
        if hotkeyPanel.isVisible { hotkeyPanel.close() }
        toggleHotkeyPanel(frontmost: frontmost)
    }

    /// Home's "Ask about this window" button: the app the person was in before Whimbrel, since the button is in Whimbrel's
    /// own window.
    func openHotkeyPanelFromHome() {
        let frontmost = frontmostTracker.appBeforeOwn(ownBundleId: Bundle.main.bundleIdentifier)
        if hotkeyPanel.isVisible { hotkeyPanel.close() }
        toggleHotkeyPanel(frontmost: frontmost)
    }

    /// The panel's route, decided without the question (the destination line is shown
    /// before one is typed): the default provider, never the Ask tab's per-question
    /// Ollama substitution; Ollama (or the bundled model) in local-only mode.
    func windowAskRouting() -> WindowAskRouting {
        let selection = routing.defaultSelection()
        let localOnly = routing.localOnlyMode
        // The user's own server that counts as local: Local-only mode keeps it.
        let keepsCustom = selection.provider == .custom && routing.customIsLocal
        let provider: RoutingSettings.Provider = localOnly && !keepsCustom ? .ollama : selection.provider
        let model = provider == .ollama ? selection.ollamaModel : selection.hostedModel
        let config = routing.routingConfig(
            preferredProvider: provider, preferredModel: model,
            customInstructions: promptLibrary.instructions[.ask] ?? "")
        let stream = askStreamRoute(
            provider: provider, modelLabel: model, localOnlyMode: localOnly,
            replacesOllama: LocalModel.replacesOllama(routing),
            whimbrelCredentials: syncState.whimbrelCredentials,
            customServer: provider == .custom && routing.customSetUp
                ? (address: routing.customBaseUrl.trimmingCharacters(in: .whitespaces), isLocal: routing.customIsLocal) : nil,
            loadKey: { KeychainService.load(for: $0) })
        // An Ollama cloud model runs on Ollama's servers: it never counts as a model on this Mac.
        let onThisMac = routing.ollamaModels.filter { !isOllamaCloudModel($0) }
        var result = WindowAskRouting(config: config, stream: stream,
                                      localModelAvailable: !onThisMac.isEmpty || LocalModel.isInstalled)
        result.serverOnNetwork = provider == .custom && routing.customOnOwnNetwork
        result.local = localOnlyRoute(onThisMac: onThisMac, localOnly: localOnly)
        return result
    }

    /// The route for a hotkey-panel request core keeps on this Mac (it carries a client excluded from hosted
    /// models): an installed Ollama model that is not a cloud one, else the bundled model. Nil in local-only mode
    /// (the settings route is local already) and when there is no model on this Mac.
    private func localOnlyRoute(onThisMac: [String], localOnly: Bool) -> WindowAskRouting.Local? {
        guard !localOnly else { return nil }
        // The person's own server, when it is the choice and counts as local, keeps the request.
        if routing.defaultSelection().provider == .custom, routing.customIsLocal {
            let config = routing.routingConfig(
                preferredProvider: .custom, preferredModel: routing.defaultSelection().hostedModel,
                customInstructions: promptLibrary.instructions[.ask] ?? "").localOnly()
            if let stream = askStreamRoute(
                provider: .custom, modelLabel: routing.customModel, localOnlyMode: true, replacesOllama: false,
                whimbrelCredentials: nil,
                customServer: (address: routing.customBaseUrl.trimmingCharacters(in: .whitespaces), isLocal: true),
                loadKey: { KeychainService.load(for: $0) }) {
                return WindowAskRouting.Local(config: config, stream: stream, onNetwork: routing.customOnOwnNetwork)
            }
        }
        let preferred = routing.ollamaDefaultModel
        let ollamaModel = onThisMac.contains(preferred) ? preferred : onThisMac.first
        let model: String
        let stream: AskStreamRoute
        if let ollamaModel {
            model = ollamaModel
            stream = AskStreamRoute(provider: .ollama, apiKey: nil, baseURLOverride: nil)
        } else if LocalModel.isInstalled {
            model = "local"
            stream = AskStreamRoute(provider: .local, apiKey: nil, baseURLOverride: nil)
        } else {
            return nil
        }
        var config = routing.routingConfig(preferredProvider: .ollama, preferredModel: model,
                                           customInstructions: promptLibrary.instructions[.ask] ?? "")
        config.ollamaModel = model
        return WindowAskRouting.Local(config: config, stream: stream)
    }

    func showPrepBrief(key: String) {
        NSApp.activate(ignoringOtherApps: true)
        openTimeline?()
        prepBriefToShow = PrepBriefRequest(key: key)
    }

    /// Opens meeting `id` (an alert notification or a `whimbrel://meeting/<id>?at=` link) and
    /// leaves `atCs` (meeting-absolute) in `pendingMeetingSeek` for the meeting page.
    func openMeeting(id: Int64, at atCs: Int64) {
        pendingMeetingSeek = (id, atCs)
        NSApp.activate(ignoringOtherApps: true)
        guard let openMeetingWindow else {
            meetingToOpen = id
            return
        }
        openMeetingWindow(id)
    }

    /// Called once the meeting window can be opened; opens one asked for before then.
    func setMeetingWindowOpener(_ open: @escaping (Int64) -> Void) {
        openMeetingWindow = open
        if let id = meetingToOpen {
            meetingToOpen = nil
            open(id)
        }
    }

    func handleOpenURL(_ url: URL) {
        guard let link = DeepLink.parse(url) else { return }
        open(link)
    }

    /// Opens a deep link's meeting. A link another device made (the alert email) resolves
    /// through `sync_meeting_map`; one that doesn't resolve opens the meeting window's
    /// "no longer available" page, or, with `activateIfUnresolved` (a notification tap), just
    /// brings the app forward.
    func open(_ link: DeepLink.Target, activateIfUnresolved: Bool = false) {
        guard let origin = link.origin, origin != deviceId else { return openMeeting(id: link.meetingId, at: link.atCs) }
        let store = coreStore
        let deviceId = deviceId
        CoreMemoryStore.accessQueue.async {
            let local = DeepLink.localMeetingId(link, deviceId: deviceId) { store?.resolveSyncMeeting(peerDeviceId: $0, sourceMeetingId: $1) }
            // ponytail: -1 is never a meeting id, so the window shows "no longer available".
            DispatchQueue.main.async { [weak self] in
                if local == nil, activateIfUnresolved { NSApp.activate(ignoringOtherApps: true) } else { self?.openMeeting(id: local ?? -1, at: link.atCs) }
            }
        }
    }

    /// Sends `budgets` to core on the access queue, then posts `providerBudgetsPushed` once they are stored.
    private func pushProviderBudgets(_ budgets: [String: Int]) {
        // Used only on `accessQueue`, which serializes every store call.
        guard let coreStore else { return }
        nonisolated(unsafe) let store = coreStore
        CoreMemoryStore.accessQueue.async {
            guard store.setProviderBudgets(budgets) else { return }
            DispatchQueue.main.async { NotificationCenter.default.post(name: AppState.providerBudgetsPushed, object: nil) }
        }
    }

    /// Posted on the main thread after the monthly budgets reach core (launch, a change, a sync pull).
    static let providerBudgetsPushed = Notification.Name("com.mpointer.kestrel.providerBudgetsPushed")

    /// Posts budget notices after each governed AI call, each settings or content sync pull,
    /// and each budget push to core.
    private func startBudgetNotices() {
        // Used only on `accessQueue`, which serializes every store call.
        guard let coreStore else { return }
        nonisolated(unsafe) let store = coreStore
        BudgetNotices.registerCategory()
        let check = { CoreMemoryStore.accessQueue.async { BudgetNotices.check(store) } }
        CoreMemoryStore.afterGovernedCall = check
        NotificationCenter.default.publisher(for: AppState.providerBudgetsPushed).map { _ in () }
            .merge(with: settingsSyncCoordinator.$lastSyncedAt.dropFirst().map { _ in () },
                   contentSyncCoordinator.$lastSyncedAt.dropFirst().map { _ in () })
            .sink { check() }
            .store(in: &cancellables)
    }

    func requestLibrarySearch() {
        openTimeline?()
        selectedTab = .library
        pendingLibrarySearch = true
    }

    /// Home's search with the Apps and Dates chips: Library opens in keyword search with the filter applied.
    func requestLibrarySearch(query: String, filter: LibraryCaptureFilter) {
        pendingLibraryFilter = (query, filter)
        requestLibrarySearch()
    }

    /// Command N, and an Ask from a section that has no conversation of its own: a new conversation about everything in Conversations,
    /// the one chat view (P1). Library is search only now.
    func requestNewConversation(prompt: String? = nil, filter: WHomeFilter? = nil) {
        guard let prompt, !prompt.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
            // Command N: the one chat view's top, with the keyboard in its Ask field.
            conversationDraft = nil
            selectedConversationId = nil
            selectedTab = .conversations
            openTimeline?()
            return
        }
        startConversation(scope: .everything, question: prompt, filter: filter)
    }

    let permissions = PermissionsManager()
    let audio = AudioCaptureService()
    let screenText = ScreenTextCaptureService()
    let calendar = CalendarService()
    let googleCalendarPolling = GoogleCalendarPollingService()
    let gmailPolling = GmailPollingService()
    /// EventKit's meetings merged with the Calendar connector's, deduped by exact
    /// start-time + case-insensitive title match (core/api::connectors::calendar's
    /// `merge_meetings`, via `CoreMemoryStore.mergeMeetings`) -- the real source every meeting-detection consumer (the
    /// Schedule panel, the capture-prompt trigger) reads, instead of either source
    /// directly.
    var allUpcomingMeetings: [QualifyingMeeting] {
        Self.triggerMeetings(eventKit: calendar.upcomingMeetings, oauth: googleCalendarPolling.oauthMeetings, now: Date())
    }

    /// What the meeting trigger may prompt for: this Mac's own calendar sources only. Meetings
    /// synced from another device are never in it, so one that only exists there cannot start a
    /// recording here.
    nonisolated static func triggerMeetings(eventKit: [QualifyingMeeting], oauth: [QualifyingMeeting], now: Date) -> [QualifyingMeeting] {
        todaysMeetings(eventKit: eventKit, oauth: oauth, now: now)
    }

    /// `allUpcomingMeetings` plus the calendar events other devices sent through sync. For what
    /// the user reads and for Meeting Prep only: a meeting that exists only on another device must
    /// never start a recording prompt here, so the meeting trigger and the split hold keep reading
    /// `allUpcomingMeetings`.
    var allMeetingsWithSynced: [QualifyingMeeting] {
        Self.todaysMeetings(eventKit: calendar.upcomingMeetings, oauth: googleCalendarPolling.oauthMeetings, now: Date(), synced: syncedMeetings)
    }

    /// What the Today panel and the At a Glance schedule show: `allMeetingsWithSynced` without
    /// the meetings the user declined and the all-day events, the same rule Upcoming uses.
    /// The meeting trigger and the other consumers keep reading `allUpcomingMeetings`.
    var todayPanelMeetings: [QualifyingMeeting] {
        Self.todaysMeetings(eventKit: calendar.upcomingMeetings, oauth: googleCalendarPolling.oauthMeetings, now: Date(), forPanel: true, synced: syncedMeetings)
    }

    /// The calendar one Ask carries so core can answer "what meetings do I have tomorrow?" from it: every
    /// event on EventKit and on the Google connector, plus the meetings other devices synced, merged and
    /// deduped and with the declined ones left out, read from memory, no new fetch. Covers
    /// from a little before now to the end of the week window. `connected` is calendar access with a good
    /// read, or a Google account whose grant works; without either, core answers that no calendar is
    /// connected. Nil (the plain memory Ask) while calendar access is granted but the first read has not
    /// finished, or a working Google account has not been read yet: the empty lists would read as a free week.
    func askCalendarSnapshot(now: Date = Date()) -> CoreAskCalendar? {
        let eventKitReady = PermissionsManager.calendarAccessible
        if eventKitReady && calendar.fetchGeneration == 0 { return nil }
        let google = calendarConnectorState
        let working = google.accounts.filter { !google.needsReconnect.contains($0.email) && google.accessIssues[$0.email] == nil }
        let googleWorks = !working.isEmpty
        // An account whose first read has not landed has no events yet, which would read as a free day.
        if working.contains(where: { !googleCalendarPolling.hasSynced(email: $0.email) }) { return nil }
        let connected = (eventKitReady && calendar.lastFetchSucceeded) || googleWorks
        // Every EventKit event and every Google event (solo appointments and all-day events too). Only the events
        // other devices synced are just meetings, so with any of those in play the answer says "meetings".
        return Self.askCalendar(
            eventKit: eventKitReady ? calendar.scheduleEvents : [],
            google: googleCalendarPolling.oauthSchedule,
            synced: syncedMeetings,
            connected: connected, now: now,
            connectHint: String(localized: "Connect one in Settings, under Connectors, or allow Calendar access in System Settings.")
        )
    }

    /// `askCalendarSnapshot`'s pure part: the events from the 15 minutes before `now` (a meeting in progress
    /// stays) through the end of the 7-day week window. `google` and `synced` join `eventKit` unless it (or an
    /// earlier source) already holds the same event (same id, or same start and title), and the ones the user
    /// declined are left out.
    nonisolated static func askCalendar(eventKit: [QualifyingMeeting], google: [CoreScheduleEvent] = [], synced: [QualifyingMeeting] = [], connected: Bool, now: Date, connectHint: String) -> CoreAskCalendar {
        let from = now.addingTimeInterval(-15 * 60), until = CalendarService.weekWindow(now: now).upperBound
        func ms(_ d: Date) -> Int64 { Int64((d.timeIntervalSince1970 * 1000).rounded()) }
        func slot(_ e: CoreAskCalendar.Event) -> String { "\(e.startUnixMs / 1000)#\(e.title.lowercased())" }
        var events = eventKit.map(CoreAskCalendar.Event.init)
        var ids = Set(events.map(\.id)), slots = Set(events.map(slot))
        func add(_ e: CoreAskCalendar.Event) {
            guard !ids.contains(e.id), !slots.contains(slot(e)) else { return }
            ids.insert(e.id); slots.insert(slot(e)); events.append(e)
        }
        for e in google where e.selfResponse != .declined { add(CoreAskCalendar.Event(google: e)) }
        for m in synced where m.selfResponse != .declined { add(CoreAskCalendar.Event(m)) }
        let inWindow = events.filter { $0.endUnixMs > ms(from) && $0.startUnixMs < ms(until) }.sorted { $0.startUnixMs < $1.startUnixMs }
        return CoreAskCalendar.make(events: inWindow, connected: connected, meetingsOnly: !synced.isEmpty, from: from, until: until, connectHint: connectHint)
    }

    /// Calendar events other devices sent through sync (this Mac's own rows, removed ones and
    /// ones already shown from EventKit or Google left out), from the start of today to
    /// `syncedReadUntil`. The item has no end, RSVP, link or all-day marker (see
    /// `CoreMemoryStore.syncedMeetings`). Refreshed by `refreshSyncedMeetings`.
    @Published private(set) var syncedMeetings: [QualifyingMeeting] = []
    private var syncedRefreshGeneration = 0
    /// The lookup that retries a live Zoom call's meeting for the Away marker (`trackZoomCallForAway`).
    var zoomCallMarkTask: Task<Void, Never>?

    /// Re-reads `syncedMeetings` from the store: after a sync pulls rows, at launch, and whenever
    /// the local calendar sources publish (a new local meeting can now cover a synced one).
    /// Reads on the store's queue and publishes on main; a refresh overtaken by a newer one is dropped.
    func refreshSyncedMeetings() {
        guard let store = coreStore else { return }
        let now = Date()
        let local = calendar.upcomingMeetings + calendar.upcomingWeek + googleCalendarPolling.oauthMeetings
        let from = Calendar.current.startOfDay(for: now)
        let until = Self.syncedReadUntil(now: now)
        let own = deviceId
        syncedRefreshGeneration += 1
        let generation = syncedRefreshGeneration
        CoreMemoryStore.accessQueue.async { [weak self] in
            let found = store.syncedMeetings(excludeDeviceId: own, from: from, until: until, local: local)
            DispatchQueue.main.async {
                guard let self, generation == self.syncedRefreshGeneration, let found, found != self.syncedMeetings else { return }
                self.syncedMeetings = found
            }
        }
    }

    /// The connector keeps every future occurrence of a recurring meeting (for years
    /// ahead), while EventKit covers only the rest of today, so the connector's list is
    /// cut to the same window before merging. `forPanel` also drops all-day events and
    /// declined meetings; it is off for the trigger, which must still see them.
    /// `synced` (other devices' events, already deduped against the local list by core) joins
    /// after the local merge and the same panel rules; it defaults to none, which is what the
    /// trigger gets. An event is only on that list when no local copy covers it, so a local
    /// meeting the panel hides (all-day, declined) is not brought back by a synced twin.
    nonisolated static func todaysMeetings(eventKit: [QualifyingMeeting], oauth: [QualifyingMeeting], now: Date, forPanel: Bool = false, synced: [QualifyingMeeting] = [], calendar: Calendar = .current) -> [QualifyingMeeting] {
        let end = CalendarService.todayWindowEnd(now: now, calendar: calendar)
        // All-day events are dropped before the merge: `isAllDay` is not part of the JSON that
        // round-trips through core, so a merged meeting always reads false. EventKit is the only
        // source that needs it; Google all-day events never get here (core skips events with no
        // dateTime). Declined is on the wire, so it is filtered after the merge.
        let merged = CoreMemoryStore.mergeMeetings(eventKit: forPanel ? eventKit.filter { !$0.isAllDay } : eventKit, oauth: oauth.filter { $0.startDate < end })
        let local = forPanel ? merged.filter { $0.selfResponse != .declined } : merged
        return withSynced(local, synced.filter { $0.startDate < end })
    }

    /// `local` with `synced` added, soonest first (stable: a local meeting stays ahead of a
    /// synced one starting at the same time).
    nonisolated static func withSynced(_ local: [QualifyingMeeting], _ synced: [QualifyingMeeting]) -> [QualifyingMeeting] {
        guard !synced.isEmpty else { return local }
        let all = local + synced
        return all.enumerated().sorted { ($0.element.startDate, $0.offset) < ($1.element.startDate, $1.offset) }.map(\.element)
    }

    /// How far ahead the phones get calendar events: two weeks, so Today can look ahead to next
    /// week and a reminder for an early meeting can fire before the Mac is awake.
    static let calendarSyncHorizon: TimeInterval = 14 * 24 * 3600

    /// How far ahead this Mac reads the events other devices sent. Shorter than what they send:
    /// what the Mac shows and triggers on does not reach further because phones do.
    static let syncedReadHorizon: TimeInterval = 48 * 3600

    /// The end of `refreshSyncedMeetings`' read: `syncedReadHorizon` ahead, never past the week window.
    nonisolated static func syncedReadUntil(now: Date) -> Date {
        min(CalendarService.weekWindow(now: now).upperBound, now.addingTimeInterval(syncedReadHorizon))
    }

    /// What calendar sync sends to the phones. Separate from `todaysMeetings` on purpose: that
    /// one stays today-only for the Mac's own surfaces. Today's already-started meetings stay
    /// (EventKit's lookbehind); only the upper bound is cut, at `now + calendarSyncHorizon`.
    /// `week` is the later days (`CalendarService.syncEvents`); the connector's list reaches years out,
    /// so every source is cut.
    /// Meetings the user declined are left out (phone reminders skip them), the same rule as
    /// `weekMeetings`; no response, accepted and tentative stay.
    nonisolated static func syncMeetings(eventKit: [QualifyingMeeting], week: [QualifyingMeeting], oauth: [QualifyingMeeting], now: Date) -> [QualifyingMeeting] {
        let end = now.addingTimeInterval(calendarSyncHorizon)
        return CoreMemoryStore.mergeMeetings(eventKit: eventKitSyncSide(eventKit: eventKit, week: week, now: now), oauth: oauth.filter { $0.startDate < end })
            .filter { $0.selfResponse != .declined }
    }

    /// The EventKit side of `syncMeetings`, before it is merged with Google: cut at the sync
    /// horizon and deduped. An EventKit id is shared by every occurrence of a recurring series,
    /// so dedupe on id and start together, the same identity the items table uses
    /// ("{id}#{start_secs}").
    nonisolated private static func eventKitSyncSide(eventKit: [QualifyingMeeting], week: [QualifyingMeeting], now: Date) -> [QualifyingMeeting] {
        let end = now.addingTimeInterval(calendarSyncHorizon)
        var seen = Set<String>()
        return (eventKit + week).filter { $0.startDate < end && seen.insert("\($0.id)#\(Int($0.startDate.timeIntervalSince1970))").inserted }
    }

    /// Guards against a quiet empty read (a store that has not loaded, a wake-up) hiding
    /// everything: every empty list, including the first one in a run, is withheld until a
    /// second distinct refresh agrees. Non-empty lists pass straight through; nil (no
    /// successful fetch) passes through and resets the streak. `previousCount` no longer
    /// matters (a launch with nothing known yet needs the same confirmation).
    nonisolated static func confirmedPresence(
        current: [PresentEvent]?, previousCount: Int?, emptyStreak: Int, generation: Int, lastGeneration: Int
    ) -> (present: [PresentEvent]?, emptyStreak: Int, lastGeneration: Int) {
        guard let current else { return (nil, 0, lastGeneration) }
        guard current.isEmpty else { return (current, 0, lastGeneration) }
        // The streak counts EventKit refreshes (`generation`), not persist calls: one refresh
        // publishes twice and a Google poll persists again.
        let streak = generation == lastGeneration ? emptyStreak : emptyStreak + 1
        return (streak >= 2 ? current : nil, streak, generation)
    }

    /// Every Apple Calendar meeting this fetch shows, for the presence table: the EventKit side
    /// before merging with Google (a meeting with a Google twin is still present in Apple
    /// Calendar), declined ones left out. Nil unless the fetch succeeded, so a revoked
    /// permission or a failed fetch reconciles nothing; an empty list is a valid answer.
    nonisolated static func eventKitPresence(eventKit: [QualifyingMeeting], week: [QualifyingMeeting], now: Date, fetchSucceeded: Bool) -> [PresentEvent]? {
        guard fetchSucceeded else { return nil }
        return eventKitSyncSide(eventKit: eventKit, week: week, now: now)
            .filter { $0.selfResponse != .declined }
            .compactMap { CoreMemoryStore.calendarEventItem(for: $0, deviceId: "presence") }
            .map { PresentEvent(externalId: $0.externalId, startUnixMs: $0.tsUnixMs) }
    }

    /// Today's "Upcoming" section: the 7 days after today from both sources, merged the same way,
    /// declined meetings left out. Recomputed when either source publishes (see `init`), not per
    /// render. Nothing else reads it (not the trigger, not calendar sync).
    @Published private(set) var upcomingWeekMeetings: [QualifyingMeeting] = []

    /// Both sources are cut to the window here: EventKit's list is up to a refresh (60 s) old, so
    /// after midnight it can still hold the day that just became today.
    nonisolated static func weekMeetings(eventKit: [QualifyingMeeting], oauth: [QualifyingMeeting], now: Date, synced: [QualifyingMeeting] = []) -> [QualifyingMeeting] {
        let week = CalendarService.weekWindow(now: now)
        let local = CoreMemoryStore.mergeMeetings(eventKit: eventKit.filter { week.contains($0.startDate) }, oauth: oauth.filter { week.contains($0.startDate) })
            .filter { $0.selfResponse != .declined }
        return withSynced(local, synced.filter { week.contains($0.startDate) })
    }
    let meetingTrigger = MeetingTriggerService()
    /// "Away Mode": join Zoom meetings unattended. Owns the keep-awake assertion while on.
    /// Downloads missing models at launch, with no prompt (doc 17, item 1.1).
    let modelBootstrap = ModelBootstrap()
    let localModelDownload = ModelBootstrap(
        present: { LocalModel.isInstalled },
        download: { try await ModelDownloadService.downloadLocalModel(progress: $0) }
    )
    let turboDownload = ModelBootstrap(
        present: { FileManager.default.fileExists(atPath: TranscriptionService.turboModelPath.path) },
        download: { try await ModelDownloadService.downloadTurbo(progress: $0) }
    )
    let awayMode = AwayModeSettings(keepAwake: KeepAwake(), available: AppState.awayZoomJoinEnabled)
    /// Away Mode's join logic. Eligible calendar prompts go here instead of the alert panel.
    private(set) lazy var awayCoordinator = AwayModeCoordinator(
        env: LiveAwayEnvironment(app: self), isEnabled: { [weak self] in self?.awayRunsHere ?? false }
    )
    let meetingHeuristicDetector = MeetingHeuristicDetector()
    let meetingEndDetector = MeetingEndDetector()
    let meetingAlertPanel = MeetingAlertPanelController()
    /// Global hotkey for the ask-window panel (Carbon, no permission). Task 5 sets `onHotkey`.
    let hotkeyService = HotkeyService(registrar: CarbonHotkeyRegistrar(), defaults: .standard)
    var onHotkey: (() -> Void)?
    /// The "Ask about this window" panel, opened by the hotkey or the menu-bar item.
    private(set) lazy var hotkeyPanel: HotkeyPanelController = {
        let model = HotkeyPanelModel(
            reader: FocusedWindowReader(provider: AXFocusedElementProvider()),
            store: { [weak self] in self?.coreStore },
            routing: { [unowned self] in self.windowAskRouting() },
            beforeAsk: { [weak self] route in
                // As the Ask tab: Whimbrel AI needs a live sync ID token. On Return only.
                guard let self, route.config.preferredProvider == RoutingSettings.Provider.whimbrel.rawValue,
                      !route.config.sensitive, self.syncState.whimbrelCredentialsNeedRefresh else { return }
                await self.syncState.refreshWhimbrelCredentials()
            })
        let controller = HotkeyPanelController(model: model)
        controller.openAIProviders = { [weak self] in
            // Set first: SettingsView takes it on appear, or on change when already open.
            self?.pendingSettingsSection = .ai
            NSApp.activate(ignoringOtherApps: true)
            self?.openSettingsWindow?()
        }
        return controller
    }()
    /// The app frontmost before Whimbrel, for the menu-bar entry to the panel.
    let frontmostTracker = FrontmostAppTracker()
    let retention = RetentionSettings()
    let retentionScheduler = RetentionScheduler()
    /// Hosted backups on this Mac's schedule (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md). It reads
    /// `syncState` and the library only when a tick or the card asks.
    lazy var backupScheduler: BackupScheduler = BackupScheduler.live(
        syncState: syncState, store: coreStore, deviceId: deviceId, isAsleep: { [weak self] in self?.systemActivity.state.asleep ?? false })
    /// The Backups card's line while a restored library is still being indexed (docs/superpowers/plans/2026-12-01-backups-phase3-apps.md, c4).
    lazy var restoreIndexing: RestoreIndexingMonitor = {
        let engine = LiveRestoreSwapEngine()
        let root = SpikePaths.root
        let store = coreStore
        return RestoreIndexingMonitor(
            applies: { engine.status(root: root).map { $0.phase == .active || $0.phase == .kept } ?? false },
            read: {
                guard let store else { return nil }
                return await withCheckedContinuation { c in CoreMemoryStore.accessQueue.async { c.resume(returning: store.restoreIndexingProgress()) } }
            })
    }()
    /// True from "Keep this library" until core has listed the id this Mac had before the restore: sync stays paused
    /// meanwhile, so the first round already sends for that id (#1409).
    private let keptIdListing = KeptIdListing()

    /// Keep was confirmed on the banner. Sync rounds start on the main actor, so none starts before the flag is set.
    private func listKeptFormerDeviceAtKeep() {
        guard let store = coreStore else { return }
        let listing = keptIdListing
        listing.running = true
        CoreMemoryStore.accessQueue.async {
            _ = store.listKeptFormerDevice(root: SpikePaths.root)
            DispatchQueue.main.async { listing.running = false }
        }
    }

    /// The banner after a restore on a computer that had a library: Keep this library, Go back to what I had.
    lazy var restoredLibraryBanner: RestoredLibraryBannerModel = {
        let banner = RestoredLibraryBannerModel(
            engine: LiveRestoreSwapEngine(), root: SpikePaths.root,
            canRestart: { [weak self] in self?.activeMeetingId == nil },
            forgetOldIdentity: { [weak self] in self?.syncState.forgetPreviousDeviceIdentity() },
            listOldId: { [weak self] in self?.listKeptFormerDeviceAtKeep() },
            restart: { [weak self] in AppRestart.relaunchAfterExit(waitingAlsoFor: self?.mcpServerProcess.processIdentifier) })
        // "Start fresh with this library" (backups phase 3, c6): the server makes a new sync database, this library is queued
        // to go up to it, and the banner closes like Keep.
        banner.startFreshSteps = { [weak self, weak banner] in
            guard let self, let banner, let store = self.coreStore else { return nil }
            let requestKey = "com.mpointer.kestrel.startFreshRequestId"
            return StartFreshSteps(
                requestId: {
                    if let id = UserDefaults.standard.string(forKey: requestKey) { return id }
                    let id = UUID().uuidString.lowercased()
                    UserDefaults.standard.set(id, forKey: requestKey)
                    return id
                },
                clearRequestId: { UserDefaults.standard.removeObject(forKey: requestKey) },
                server: { [weak self] requestId in
                    guard let self, let base = try? SyncConfig.workerBaseURL(), let pair = await self.syncState.recoveryCredentials() else {
                        return .failure(BackupFailure(code: "unauthorized", message: "not signed in"))
                    }
                    let credentials = BackupCredentials(baseURL: base.absoluteString, idToken: pair.idToken, devicePublicKey: pair.deviceKey)
                    return await Task.detached { LiveBackupEngine().startFresh(credentials, requestId: requestId) }.value
                },
                prepareLibrary: {
                    await withCheckedContinuation { continuation in
                        CoreMemoryStore.accessQueue.async {
                            continuation.resume(returning: store.beginStartFreshRepush() && store.republishOwnRows() != nil)
                        }
                    }
                },
                adopt: { [weak self] database in
                    await MainActor.run { self?.syncState.adoptFreshDatabase(tursoToken: database.tursoToken, tursoDatabaseUrl: database.tursoDatabaseUrl) }
                },
                keep: { [weak banner] in banner?.keep(startedFresh: true) })
        }
        return banner
    }()
    let routineScheduler = RoutineScheduler()
    /// Which routines are running from Run now, and what the last one said (Automations and Settings).
    let routineRunNow = RoutineRunNowState()
    /// Task 7: spawns/stops the real `whimbrel-mcp-server` binary, driven by the "Enable
    /// MCP Server" Settings toggle (`mcpServerProcess.enabled`, wired to `start()`/`stop()`
    /// below in `init`, same pattern as `meetingTrigger.$heuristicDetectionEnabled`).
    let mcpServerProcess = McpServerProcessManager()
    /// "Use from claude.ai and other cloud apps (Plus)" (MCP relay, task 11). Talks to the server `mcpServerProcess` runs,
    /// over its admin channel; the server runs while this switch or "Enable MCP Server" is on.
    lazy var mcpRelay = McpRelayController(
        credentials: { [weak self] in
            guard let syncState = self?.syncState, let base = try? SyncConfig.workerBaseURL() else { return nil }
            await syncState.refreshWhimbrelCredentials(minimumValidity: 10 * 60)
            guard let pair = syncState.whimbrelCredentials, let secret = syncState.deviceSecretKeyForRelay() else { return nil }
            return McpRelayCredentials(
                baseURL: base.absoluteString, idToken: pair.idToken, devicePublicKey: pair.deviceKey, deviceSecretKey: secret)
        },
        store: { [weak self] in self?.coreStore })
    var routing = RoutingSettings()
    let replyPriority = ReplyPrioritySettings()
    let topicSort = TopicSortSettings()
    /// "Find steps with TypeSafe" (Settings > Topics): same Start flow as topic sorting.
    lazy var topicSteps = TopicSortSettings(enabledKey: "com.mpointer.kestrel.topicStepsEnabled", startedKey: "com.mpointer.kestrel.topicStepsStarted")
    /// The last local steps run found no local model (or an unreachable one).
    @Published var topicStepsNoModel = false
    let meetingPrepSettings = MeetingPrepSettings()
    let meetingTitleCheck = MeetingTitleCheckSettings()
    /// "Live transcript during meetings" (on by default) and the service that transcribes a
    /// recording in chunks while it is being written
    /// (docs/superpowers/specs/2026-10-06-live-transcription-design.md).
    let liveTranscriptSettings = LiveTranscriptSettings()
    /// "Alert me when someone asks me something" (docs/superpowers/specs/2026-11-02-live-question-alerts-design.md).
    /// Needs live transcription, so it starts it even with the live transcript setting off.
    let liveQuestionSettings = LiveQuestionSettings()
    /// "Remember voices" for naming speakers (docs/superpowers/specs/2026-11-05-speaker-names-design.md).
    let speakerNamesSettings = SpeakerNamesSettings()
    /// The active recording's question watcher; nil when alerts are off or no name is set.
    private var liveQuestionWatcher: LiveQuestionWatcher?
    /// Alerts go to a notification, an email to the user's own Gmail and, through sync, the
    /// other devices. Lazy: it needs the stores and connector state set up in `init`.
    lazy var liveAlertDelivery: LiveAlertDelivery = makeLiveAlertDelivery()
    /// The notification center's delegate (it holds it weakly).
    private var notificationClickHandler: NotificationClickHandler?
    /// Alerts start live transcription only when they can run (a name is set), so a user who
    /// turned the live transcript off isn't transcribed for nothing.
    private var liveTranscriptionWanted: Bool {
        Self.liveTranscriptionWanted(transcript: liveTranscriptSettings.enabled, alerts: liveQuestionSettings.enabled, names: profile.liveQuestionNames)
    }

    nonisolated static func liveTranscriptionWanted(transcript: Bool, alerts: Bool, names: [String]) -> Bool {
        transcript || (alerts && !names.isEmpty)
    }
    let recordingNoticeSettings = RecordingNoticeSettings()
    /// Nil until Task 7b's real Zoom chat poster: the notice is a reminder until then.
    let recordingNoticeChat: ZoomChatPosting? = nil
    /// "Ask if I'm still recording after N hours" and its panel
    /// (docs/superpowers/specs/2026-10-24-recording-failsafes-design.md §2).
    let recordingCheckInSettings = RecordingCheckInSettings()
    let recordingCheckInPanel = RecordingCheckInPanelController()
    /// The active meeting's check-in, polled every 5 s by `checkInTimer`; nil when no meeting.
    private var activeCheckIn: RecordingCheckIn?
    private var checkInTimer: Timer?
    /// "Still in a meeting?" (`StillInMeeting`) for a recording started by hand, fed by the
    /// same 5 s poll and on wake; nil for any other recording.
    private var stillInMeeting: (promptShownAt: Date?, keptAt: Date?, polledAt: Date?)?
    /// The quiet clock's start as last logged, so a reset is logged once (`CheckInLog`).
    private var loggedQuietSince: Date?
    private var wakeObserver: NSObjectProtocol?
    /// Sleep, screen lock and the screen saver: background work waits while the Mac is not in use.
    private let systemActivity = SystemActivityMonitor()
    private var systemPaused = false
    /// Job loops wait only for real sleep: after a lock or the screen saver on AC they still run (PowerIdleGate decides).
    private var loopsParked = false
    private var parkedLoops = ParkedWork()
    private var screenTextPausedBySystem = false
    /// "Whimbrel isn't hearing anything": silence on every track while recording, fed by the
    /// same 5 s poll. `silenceWarning` is the inline banner's text; nil while sound is arriving.
    private var silenceWatch: SilenceWatch?
    @Published private(set) var silenceWarning: String?
    /// The pause of the recording.
    /// Nil when nothing records. This is not work memory's capture pause (`captureResumeAt`).
    @Published private(set) var recordingPause: RecordingPauseModel?
    /// Why the recording is in a problem state after a resume that could not start capture again.
    @Published private(set) var recordingProblem: String?
    var recordingPaused: Bool { recordingPause?.isPaused ?? false }
    /// Moments marked in the live meeting, oldest first. Local to this device.
    @Published private(set) var liveMarks: [CoreMeetingMarker] = []
    /// The notes line being written, kept by the live meeting screen so Mark this moment can use it as the label.
    var liveNotesLastLine: String = ""
    /// True while the live meeting screen is drawn, so the shell does not draw its recording bar a second time.
    @Published var liveScreenShowing = false
    /// A question typed in the in-meeting window, for the meeting's own ask on the live screen to take.
    @Published private(set) var liveAskHandoff = LiveAskHandoff()
    var isStartingMeetingNow: Bool { isStartingMeeting }
    /// Whether the menu offers End Meeting for a start still waiting on its meeting row, with its audio
    /// already on. A Stop there stops the audio at once; the meeting is saved when its row lands.
    /// A Stop arrived and the meeting is still being saved: the menu shows a disabled "Saving…".
    var isStopPendingForRow: Bool { isStartingMeeting && startStopRequested }
    var canStopStartingRecording: Bool {
        StartStopRules.canOfferStop(isStarting: isStartingMeeting, audioStartedAhead: audioStartedAhead, stopRequested: startStopRequested)
    }
    /// The in-meeting window's ask: the answer opens in the main window.
    func askLiveMeeting(_ text: String) {
        openTimeline?()
        selectedTab = .today
        NSApp.activate(ignoringOtherApps: true)
        // Held until the live screen's ask bar takes it: the main window may be closed, on another section or not mounted yet.
        liveAskHandoff.hold(text, now: Date())
    }

    /// The ask bar takes the held question (once).
    func takeLiveAsk() -> String? { liveAskHandoff.isHolding ? liveAskHandoff.take() : nil }

    /// The window gives up waiting; the question stays in its field.
    @discardableResult
    func giveUpLiveAsk() -> Bool { liveAskHandoff.isHolding ? liveAskHandoff.giveUp() : false }
    /// The small always-on-top window.
    lazy var meetingBar = MeetingBarController(appState: self)
    /// "Meeting snapshots": slide images from the meeting window (on by default).
    let snapshotSettings = SnapshotSettings()
    /// Storage retention: the media folder (audio and snapshots) and the media ages.
    let mediaSettings = MediaSettings()
    /// Storage retention's media run: daily and at launch (`retentionScheduler`), when a drive
    /// mounts, and after each meeting finishes processing. No store in a test host, so it
    /// never touches real files there.
    lazy var mediaRetention = MediaRetentionRunner(
        store: KeychainAccess.isTestHost ? nil : coreStore, settings: mediaSettings, deviceId: deviceId,
        isBusy: { [weak self] id in self.map { $0.isStartingMeeting || $0.mediaBusyMeetingIds.contains(id) } ?? true },
        busyIds: { [weak self] in self?.mediaBusyMeetingIds ?? [] }
    )
    /// Meetings media retention must not touch now: recording, transcribing (or queued),
    /// summarizing, or waiting for a split's summary.
    var mediaBusyMeetingIds: Set<Int64> {
        var ids = Set(transcriptionQueue?.pendingMeetingIds ?? []).union(regeneratingSummaryIds).union(queueSummaryRuns.keys)
        for id in [activeMeetingId, processingMeetingId, pendingSplitSummary] { if let id { ids.insert(id) } }
        return ids
    }
    /// A meeting is being recorded or starting now (the encryption launch and its Settings
    /// pre-check never migrate while this is true).
    /// A paused meeting is still a recording here: `RecordingPauseRules.holdsRecording`.
    var isRecordingNow: Bool {
        RecordingPauseRules.holdsRecording(
            hasActiveMeeting: activeMeetingId != nil, isStarting: isStartingMeeting,
            micActive: audio.micActive, systemAudioActive: audio.systemAudioActive, paused: recordingPaused)
    }
    /// Settings: the encryption card's "Export everything…" asks the Your data card to run
    /// its export (same panel, same status line).
    @Published var pendingYourDataExport = false
    /// Meetings whose summary `regenerateMeetingSummary` is rewriting.
    private var regeneratingSummaryIds: Set<Int64> = []
    /// Meetings whose automatic summary (`transcriptionQueue`'s `summarize`) is running, counted per run. The
    /// queue moves on to its next job while a summary runs, and that job takes `processingMeetingId`, so this is
    /// what keeps the meeting in `mediaBusyMeetingIds` (an Away discard waits on it, #1318).
    private var queueSummaryRuns: [Int64: Int] = [:]
    private var mountObserver: NSObjectProtocol?
    /// System / Light / Dark, per device.
    let appearanceSettings = AppearanceSettings()
    /// The Settings skin chat. Owned here, not by its view, so the chat survives the Settings
    /// window rebuild (`ThemedRoot`) that every skin it switches on causes.
    lazy var skinChat = SkinChatSession(
        skinStore: .shared, userSkins: .shared, backend: CoreSkinTurnBackend(routing: routing, deviceId: deviceId), routing: routing
    )
    /// Multilingual mode transcribes live with the multilingual model, detecting the language.
    private static var liveDetectsLanguage: Bool {
        MeetingTranscriptionQueue.usesMultilingual(
            enabled: AppLanguage.multilingual(),
            modelPresent: FileManager.default.fileExists(atPath: TranscriptionService.multilingualModelPath.path))
    }
    lazy var liveTranscript = LiveTranscriptionService(
        store: { [weak self] in self?.coreStore },
        engine: { TranscriptionEngines.live(detecting: AppState.liveDetectsLanguage) },
        detectLanguage: { AppState.liveDetectsLanguage },
        systemURL: { [weak self] in self?.audio.systemAudioFileURL },
        micURL: { [weak self] in self?.audio.micAudioFileURL }
    )
    /// Shared handle onto the Rust-backed memory store (NFR-PRT-1), used by the
    /// timeline view and the core self-test alike. Opened by the launch (`AppLaunch`, X4),
    /// plain or keyed, before this object exists; nil when the plain open failed and the
    /// user chose "Continue without the memory database" on the launch's error screen.
    let coreStore: CoreMemoryStore?
    /// The launch's plan started the MCP server (X4): the "Enable MCP Server" toggle starts
    /// the process only when this is true.
    private let mcpAllowedByLaunch: Bool
    /// No store (the user chose "Continue without the memory database"): no recording,
    /// background capture, meeting detection or sync starts (`RecordingStartGate`).
    let recordingGate: RecordingStartGate
    /// A refused start, shown in the main window (`RecordingRefusalAlert`).
    let recordingRefusal = RecordingRefusal()
    /// The Start and capture controls' state (disabled with a caption without a store).
    var recordingControls: RecordingControls { RecordingControls(storeOpen: recordingGate.storeOpen) }
    /// A second connection for calls that hold the store across an LLM request (the slow
    /// lane). Used only on `CoreMemoryStore.slowLaneQueue`, so Ollama never blocks
    /// `accessQueue` and the UI reads behind it.
    let slowStore: CoreMemoryStore?
    /// A third connection for long maintenance that is not a screen action and never waits on a
    /// model: content sync rounds, screen-text ingest, the job, episode-segment and transcript
    /// backfill steps, and retention. Used only on `CoreMemoryStore.backgroundQueue`, so none of
    /// it holds `accessQueue` (the Today, Topics and Meetings screens, recording start). Opened like
    /// `slowStore`: same key, same embedder. Every path that needs sole access to the database
    /// (`StorageCompaction`) takes this queue too; the encryption migration and Delete everything
    /// run after the process exits, which closes all four connections.
    let backgroundStore: CoreMemoryStore?
    /// A fourth connection for background jobs that call a model (thread and episode summaries,
    /// topic steps and naming, routines, profile suggestions, conversation titles). Used only on
    /// `CoreMemoryStore.backgroundModelQueue`, so a question the user types, which runs on `slowStore`,
    /// never queues behind them. Opened like `slowStore`; closed with the process like the others
    /// (`StorageCompaction` takes its queue too). Nil when it could not be opened: those jobs then
    /// use the slow lane as before (`backgroundModelLane`).
    let backgroundModelStore: CoreMemoryStore?
    let syncState = SyncState()
    /// Constructed in `init()` (not as property initializers) so they can receive
    /// `coreStore`: their connected-account registries live in the core's
    /// `connector_account` table (M3.0 Task 9).
    let calendarConnectorState: CalendarConnectorState
    let gmailConnectorState: GmailConnectorState
    let outlook365ConnectorState: Outlook365ConnectorState
    let settingsSyncCoordinator: SettingsSyncCoordinator
    let contentSyncCoordinator: ContentSyncCoordinator
    let updateChecker = UpdateChecker()
    let promptLibrary = PromptLibrarySettings()
    /// Who the user is (fields + facts); synced, and sent to core as `RoutingConfig.profile`.
    let profile = ProfileSettings()
    /// Which device runs routines (synced); empty means every device does.
    let routineHost = RoutineHostSettings()
    /// Which device runs Away Mode and the cross-device presence lists (synced).
    let awaySync = AwaySyncSettings()
    /// The device Away Mode runs on now, while "Move it to this Mac?" waits for an answer. Held here, not in a
    /// Settings pane, so closing Settings during the pull before a switch-on keeps the question: the Settings window
    /// asks it while open, or the next time it opens, on any pane (#1318). Cleared once this Mac claims the choice.
    @Published private(set) var awayMoveAsk: String?
    /// Counts Away Mode switch changes from Settings, so a switch-on still waiting on its settings round is dropped
    /// once the switch changes again.
    private var awayEnableAttempt = 0
    /// A settings round returned true at least once this launch: the Away choice has been pulled,
    /// so an unset one is really unset and this Mac may claim it.
    private var awaySettingsRoundCompleted = false
    /// `isSyncEnrolled`'s keychain answer and when it was read. Views ask on every render, so the
    /// keychain is read at most once per `syncEnrolledCacheSeconds`; a sync status change clears it.
    private var syncEnrolledCache: (enrolled: Bool, at: Date)?
    /// Suggested Profile facts waiting for Add or Dismiss (local to this device).
    lazy var profileSuggestions = ProfileSuggestionsModel(
        profile: profile,
        list: { [store = coreStore] in await Self.onAccessQueue { store?.listProfileSuggestions() ?? [] } },
        dismiss: { [store = coreStore] id in await Self.onAccessQueue { store?.dismissProfileSuggestion(id: id) ?? false } },
        delete: { [store = coreStore] id in await Self.onAccessQueue { store?.deleteProfileSuggestion(id: id) ?? false } }
    )

    private nonisolated static func onAccessQueue<T>(_ work: @escaping () -> T) async -> T {
        await withCheckedContinuation { continuation in
            CoreMemoryStore.accessQueue.async { continuation.resume(returning: work()) }
        }
    }

    /// This device's own stable identity — its sync-enrollment X25519 public key,
    /// generated eagerly (not lazily at "Enable Sync" time) so it's stable from this
    /// install's very first captured row, whether or not the user ever enables sync.
    /// Falls back to the literal "spike-device" only if local keypair generation
    /// itself fails (e.g. Keychain access denied) — rows written under that fallback
    /// are indistinguishable from every pre-Task-1 install's rows and are therefore
    /// permanently un-syncable, same as this project's explicit decision for
    /// already-shipped historical rows.
    let deviceId: String

    private var cancellables = Set<AnyCancellable>()
    /// Reads defaults.json a minute after launch, then daily (`startModelDefaults`).
    private var modelDefaultsTask: Task<Void, Never>?
    private var terminationObserver: NSObjectProtocol?
    /// Meetings the quit path completed without transcribing; launch transcribes each once.
    private static let pendingLaunchTranscriptionKey = "com.mpointer.kestrel.pendingLaunchTranscription"

    init(launched: LaunchedStore) {
        // Every Accessibility request this process makes waits at most this long for the other app,
        // from launch on. The system default is about 6 s, and until screen capture first ran, the
        // meeting detectors' requests (on the main thread) could hang that long on an app that had
        // stopped answering (perf review, 2026-11-27). Elements that set their own limit keep it.
        AXUIElementSetMessagingTimeout(AXUIElementCreateSystemWide(), ScreenTextCaptureService.messagingTimeout)
        coreStore = launched.store
        mcpAllowedByLaunch = launched.mcpAllowed
        recordingGate = RecordingStartGate(storeOpen: launched.store != nil)
        // The MCP server gets the key the main store opened with (nil for plain) on its stdin.
        let launchKey = launched.key
        mcpServerProcess.databaseKey = { launchKey }
        // Themes and skins: install the bundled and user ones (skin palettes are themes, from
        // skins/palettes/ and each user skin's palettes/) and apply the stored appearance before
        // the first window draws.
        SkinStore.shared.installBundledAndUserSkins()
        appearanceSettings.apply()
        routing.profileProvider = { [profile] in profile.routingProfile }
        routing.whimbrelCredentialsProvider = { [syncState] in syncState.whimbrelCredentials }
        routing.whimbrelModelsFetcher = { [syncState] in try await syncState.fetchAIModels() }
        slowStore = coreStore.flatMap { primary in
            CoreMemoryStore.accessQueue.sync { CoreMemoryStore(secondaryTo: primary, path: SpikePaths.database) }
        }
        if coreStore != nil, slowStore == nil {
            Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge").error("Could not open the slow-lane store; summaries, digests, routines and asks are unavailable.")
        }
        backgroundStore = coreStore.flatMap { primary in
            CoreMemoryStore.accessQueue.sync { CoreMemoryStore(secondaryTo: primary, path: SpikePaths.database) }
        }
        if coreStore != nil, backgroundStore == nil {
            // Not fatal: every background step falls back to `accessQueue` and the main store.
            Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge").error("Could not open the background store; background jobs share the main queue.")
        }
        backgroundModelStore = coreStore.flatMap { primary in
            CoreMemoryStore.accessQueue.sync { CoreMemoryStore(secondaryTo: primary, path: SpikePaths.database) }
        }
        if coreStore != nil, backgroundModelStore == nil {
            // Not fatal: background model jobs fall back to the slow lane, as before this lane existed.
            Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge").error("Could not open the background model store; background model jobs share the slow lane.")
        }
        // A user write (starting a recording above all) must wait out a background write rather than
        // fail after SQLite's default 5 s. Set before any of the four is used.
        let lanes = (main: coreStore, slow: slowStore, background: backgroundStore, model: backgroundModelStore)
        // Each connection belongs to one serial queue from here on; debug builds stop at a call
        // from any other thread (`CoreMemoryStore.bindOwner`).
        lanes.main?.bindOwner(CoreMemoryStore.accessQueue)
        lanes.slow?.bindOwner(CoreMemoryStore.slowLaneQueue)
        lanes.background?.bindOwner(CoreMemoryStore.backgroundQueue)
        lanes.model?.bindOwner(CoreMemoryStore.backgroundModelQueue)
        CoreMemoryStore.accessQueue.sync { _ = lanes.main?.setBusyTimeout() }
        CoreMemoryStore.slowLaneQueue.sync { _ = lanes.slow?.setBusyTimeout() }
        CoreMemoryStore.backgroundQueue.sync { _ = lanes.background?.setBusyTimeout() }
        CoreMemoryStore.backgroundModelQueue.sync { _ = lanes.model?.setBusyTimeout() }
        // After Delete everything: re-add the Google accounts it kept (Task 15), before the
        // connector states read their accounts. Nothing happens without the kept list.
        KeptGoogleAccounts.restore(in: SpikePaths.root, store: coreStore)
        calendarConnectorState = CalendarConnectorState(coreStore: coreStore)
        gmailConnectorState = GmailConnectorState(coreStore: coreStore)
        outlook365ConnectorState = Outlook365ConnectorState(coreStore: coreStore)
        // A Google account's grant is shared by every Whimbrel connection to the same address
        // (Gmail, Calendar, sync sign-in): removing one revokes only when it is the last.
        let gmailForGrants = gmailConnectorState, calendarForGrants = calendarConnectorState
        calendarForGrants.grantIsSharedElsewhere = { [weak gmailForGrants, weak calendarForGrants] email in
            GoogleDisconnect.grantIsShared(
                removing: .calendar, email: email,
                gmailEmails: gmailForGrants?.accounts.map(\.email) ?? [], calendarEmails: calendarForGrants?.accounts.map(\.email) ?? [],
                syncEmail: GoogleDisconnect.syncSignInEmail())
        }
        gmailForGrants.grantIsSharedElsewhere = { [weak gmailForGrants, weak calendarForGrants] email in
            GoogleDisconnect.grantIsShared(
                removing: .gmail, email: email,
                gmailEmails: gmailForGrants?.accounts.map(\.email) ?? [], calendarEmails: calendarForGrants?.accounts.map(\.email) ?? [],
                syncEmail: GoogleDisconnect.syncSignInEmail())
        }
        // Before anything is stamped with a device id (#1510): a library begun again under this computer's key gets a
        // new one. What names this computer in settings moves with it.
        // The flag object, not self: not every property is set yet at this point of init.
        let listingKeptId = keptIdListing
        syncState.restorePause = {
            listingKeptId.running || (LiveRestoreSwapEngine().status(root: SpikePaths.root)?.syncPaused ?? false)
        }
        RestoreSwapAfterLaunch.releaseHoldOfSwitchedRestore(state: LiveRestoreSwapEngine().status(root: SpikePaths.root), syncState: syncState)
        if let coreStore {
            let host = routineHost, away = awaySync
            syncState.onIdentityReplaced = { old, new in
                if host.primaryDeviceId == old { host.choose(new, by: new) }
                if away.deviceId == old { away.claim(by: new) }
            }
            nonisolated(unsafe) let store = coreStore
            syncState.recordReplacedDevice = { old in
                await withCheckedContinuation { c in
                    CoreMemoryStore.accessQueue.async {
                        guard let next = FormerDeviceIds.adding(old, to: store.backupKVGet(ReplacedDeviceIds.key)) else { return c.resume(returning: true) }
                        c.resume(returning: store.backupKVSet(ReplacedDeviceIds.key, next))
                    }
                }
            }
            syncState.adoptLibrary { recorded, id, unsettled in
                CoreMemoryStore.accessQueue.sync { store.libraryIdentity(recorded: recorded, deviceId: id, restoreUnsettled: unsettled) }
            }
        }
        deviceId = syncState.ensureLocalDeviceIdentity() ?? "spike-device"
        // Queued first, so it runs before any store work enqueued below (serial queue);
        // async, so a long job already on the queue can't block launch. Locals rather
        // than a capture list: `self` is not fully initialised yet.
        let store = coreStore
        let ownDeviceId = deviceId
        let rerootPrefixes = SpikePaths.rerootPrefixes
        let newPrefix = SpikePaths.root.path + "/"
        CoreMemoryStore.accessQueue.async {
            for old in rerootPrefixes {
                let n = store?.replaceMeetingPathPrefix(old: old, new: newPrefix) ?? -1
                let log = Logger(subsystem: "com.mpointer.kestrel", category: "data-folder")
                if n < 0 { log.error("Re-rooting stored file paths from \(old, privacy: .public) failed; it retries on the next launch.") }
                else if n > 0 { log.notice("Re-rooted \(n) stored file-path rows from \(old, privacy: .public).") }
            }
            // Without its own id the store can't name this device's meetings: Forget then removes a
            // meeting here only, and no other device hears of it.
            if let store, !store.setDeviceId(ownDeviceId) {
                Logger(subsystem: "com.mpointer.kestrel", category: "sync")
                    .error("This Mac's device id isn't set on the store; Forget meeting won't reach other devices.")
            }
        }
        let background = backgroundStore
        CoreMemoryStore.backgroundQueue.async {
            if let background, !background.setDeviceId(ownDeviceId) {
                Logger(subsystem: "com.mpointer.kestrel", category: "sync")
                    .error("This Mac's device id isn't set on the background store.")
            }
        }
        let slow = slowStore
        CoreMemoryStore.slowLaneQueue.async {
            if let slow, !slow.setDeviceId(ownDeviceId) {
                Logger(subsystem: "com.mpointer.kestrel", category: "sync")
                    .error("This Mac's device id isn't set on the slow-lane store.")
            }
        }
        let backgroundModel = backgroundModelStore
        CoreMemoryStore.backgroundModelQueue.async {
            if let backgroundModel, !backgroundModel.setDeviceId(ownDeviceId) {
                Logger(subsystem: "com.mpointer.kestrel", category: "sync")
                    .error("This Mac's device id isn't set on the background model store.")
            }
        }
        for key in ["com.mpointer.kestrel.transcriptionModelPath",
                    "com.mpointer.kestrel.diarizationSegmentationModelPath",
                    "com.mpointer.kestrel.diarizationEmbeddingModelPath"] {
            if let path = UserDefaults.standard.string(forKey: key), let rerooted = SpikePaths.rerooted(path) {
                UserDefaults.standard.set(rerooted, forKey: key)
            }
        }
        AccessQueueWaitProbe.start()
        settingsSyncCoordinator = SettingsSyncCoordinator(routing: routing, retention: retention, promptLibrary: promptLibrary, profile: profile, routineHost: routineHost, syncState: syncState, coreStore: coreStore, awaySync: awaySync, ownDeviceId: deviceId)
        contentSyncCoordinator = ContentSyncCoordinator(coreStore: coreStore, backgroundStore: backgroundStore, syncState: syncState, deviceId: deviceId)
        SkinSync.connect(store: coreStore, skins: .shared)
        // On the same lane as the sync rounds: a round saves the push cursor as it sends, and a reset
        // that landed in the middle of one would be overwritten with the old high-water mark.
        let resetLane: (store: CoreMemoryStore, queue: DispatchQueue)? =
            backgroundStore.map { ($0, CoreMemoryStore.backgroundQueue) } ?? coreStore.map { ($0, CoreMemoryStore.accessQueue) }
        syncState.rejoinNewSyncCopy = {
            await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                guard let resetLane else { continuation.resume(returning: false); return }
                resetLane.queue.async {
                    let store = resetLane.store
                    continuation.resume(returning: store.beginStartFreshRepush() && store.republishOwnRows() != nil && store.resetSyncPullCursors())
                }
            }
        }
        syncState.resetPushCursor = {
            await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
                guard let resetLane else { continuation.resume(returning: false); return }
                resetLane.queue.async {
                    continuation.resume(returning: resetLane.store.resetSyncPushCursor())
                }
            }
        }
        recordingGate.notify = { [weak self] message in
            self?.recordingRefusal.show(message)
            self?.postRecordingNotice(message)
        }
        reconcileOrphanedRecordingMeetings()
        startModelDefaults()
        startLowDiskChecks()
        // `queue: nil` runs the block synchronously on the posting (main) thread, before
        // `terminate()` exits; see McpServerProcessManager.
        terminationObserver = NotificationCenter.default.addObserver(
            forName: NSApplication.willTerminateNotification, object: nil, queue: nil
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.endMeetingForQuit()
                self?.meetingHeuristicDetector.stop()
            }
            CoreMemoryStore.stopLocalModel()
        }

        permissions.objectWillChange
            .merge(with: audio.objectWillChange, screenText.objectWillChange)
            .merge(with: calendar.objectWillChange, meetingTrigger.objectWillChange, googleCalendarPolling.objectWillChange)
            .merge(with: retention.objectWillChange, meetingHeuristicDetector.objectWillChange)
            .merge(with: routing.objectWillChange, syncState.objectWillChange, replyPriority.objectWillChange, meetingPrepSettings.objectWillChange, meetingTitleCheck.objectWillChange, liveTranscriptSettings.objectWillChange, appearanceSettings.objectWillChange)
            .merge(with: liveQuestionSettings.objectWillChange, topicSort.objectWillChange, topicSteps.objectWillChange)
            .merge(with: snapshotSettings.objectWillChange, mediaSettings.objectWillChange, mediaRetention.objectWillChange, recordingCheckInSettings.objectWillChange, awayMode.objectWillChange)
            .merge(with: settingsSyncCoordinator.objectWillChange, contentSyncCoordinator.objectWillChange)
            .merge(with: updateChecker.objectWillChange)
            .merge(with: promptLibrary.objectWillChange, profile.objectWillChange, profileSuggestions.objectWillChange, routineHost.objectWillChange, awaySync.objectWillChange)
            .merge(with: calendarConnectorState.objectWillChange)
            .merge(with: gmailConnectorState.objectWillChange)
            .merge(with: outlook365ConnectorState.objectWillChange)
            .merge(with: retentionScheduler.objectWillChange)
            .merge(with: routineScheduler.objectWillChange)
            .merge(with: mcpServerProcess.objectWillChange)
            .merge(with: hotkeyService.objectWillChange)
            .sink { [weak self] _ in self?.objectWillChange.send() }
            .store(in: &cancellables)

        // Monthly budgets live in core: pushed now, after the store's launch work queued
        // above, and again on every change (a local edit or a sync pull).
        routing.onBudgetsChanged = { [weak self] budgets in self?.pushProviderBudgets(budgets) }
        pushProviderBudgets(routing.allBudgets)

        // Live transcript follows the active meeting: it starts when a recording becomes the
        // active meeting (if the setting is on) and stops when it ends. It reads the recording
        // files lazily, so it does not matter that audio starts before the meeting row exists.
        $activeMeetingId
            .removeDuplicates()
            .sink { [weak self] id in
                guard let self else { return }
                // A recording that ends (or gives way to another) has its waiting questions judged.
                if self.liveQuestionWatcher?.meetingId != id {
                    self.liveQuestionWatcher?.flush()
                    self.liveQuestionWatcher = nil
                }
                // The recording pause and the level start with a live meeting row, and end with it.
                if id != nil {
                    if !self.endingStoppedStart { self.recordingDidStart() }
                } else if self.recordingPause != nil { self.finishRecordingPause(audioPath: nil) }
                if let id, self.liveTranscriptionWanted, !self.endingStoppedStart {
                    self.liveTranscript.start(meetingId: id)
                } else {
                    self.liveTranscript.stop()
                }
            }
            .store(in: &cancellables)

        // The question watcher reads every live tick's rows. It starts on the first rows, by
        // when the meeting has its title.
        liveTranscript.$segments
            .sink { [weak self] rows in self?.feedLiveQuestionWatcher(rows) }
            .store(in: &cancellables)

        // Turning alerts off drops the watcher at once, without judging what is waiting.
        liveQuestionSettings.$enabled
            .removeDuplicates()
            .sink { [weak self] enabled in
                guard !enabled else { return }
                self?.liveQuestionWatcher?.cancel()
                self?.liveQuestionWatcher = nil
            }
            .store(in: &cancellables)

        // Live transcription runs while the live transcript is on, or question alerts are on with a
        // name to listen for (`liveTranscriptionWanted`). These are privacy controls, so they
        // apply at once in either direction: once neither holds during a meeting, live
        // transcription stops and all live text already stored is deleted; once either holds,
        // it starts. (Published values arrive before the properties change, so the rule reads
        // the emitted values, not the settings.)
        liveTranscriptSettings.$enabled
            .combineLatest(liveQuestionSettings.$enabled, profile.$name, profile.$otherNames) { transcript, alerts, name, others in
                AppState.liveTranscriptionWanted(
                    transcript: transcript, alerts: alerts, names: ProfileSettings.names(profileName: name, otherNames: others))
            }
            .removeDuplicates()
            .sink { [weak self] enabled in
                guard let self else { return }
                if enabled {
                    if let id = self.activeMeetingId { self.liveTranscript.start(meetingId: id) }
                } else {
                    self.liveTranscript.stop()
                    // Turned off means gone: delete every provisional live row, not just the
                    // active meeting's (a larger "now" makes every row older than the stale
                    // cutoff).
                    if let store = self.coreStore {
                        CoreMemoryStore.accessQueue.async { store.purgeStaleLiveSegments(nowUnixMs: Int64.max / 2) }
                    }
                }
            }
            .store(in: &cancellables)

        // A privacy control: turning snapshots off mid-meeting stops capture at once; turning
        // them back on resumes it for the same meeting folder.
        snapshotSettings.$enabled
            .removeDuplicates()
            .sink { [weak self] enabled in
                if enabled { self?.meetingSnapshotService?.start() } else { self?.meetingSnapshotService?.stop() }
            }
            .store(in: &cancellables)

        meetingTrigger.onAcceptPrompt = { [weak self] meeting in
            self?.startCapture(for: meeting)
        }
        // The 6 h writer cap or low disk: end the meeting (never just the audio), so the
        // recording is completed and transcribed like any other end. With no meeting row
        // (its insert failed, or hasn't landed yet) there is nothing to end, so stop the
        // audio directly: low disk must never keep writing.
        audio.onForcedStop = { [weak self] stop in
            guard let self else { return }
            let hasMeeting = self.activeMeetingId != nil
            let reason: MeetingEndDetector.EndReason = stop == .durationCap ? .durationCap : .lowDisk
            if hasMeeting {
                self.endActiveMeetingIfNeeded(reason: reason)
            } else {
                // The audio is running, so it is live whatever the mic and system flags say right now.
                self.carryOutStop(StartStopRules.stopAction(
                    hasRow: false, isStarting: self.isStartingMeeting, audioStartedAhead: self.audioStartedAhead,
                    stopRequested: self.startStopRequested, audioLive: true), reason: reason)
            }
            self.recordingGate.notify(StatusMenuCopy.forcedStop(durationCap: stop == .durationCap, saved: hasMeeting))
        }
        calendar.start()
        googleCalendarPolling.start(calendarConnectorState: calendarConnectorState, coreStore: coreStore)
        gmailPolling.start(gmailConnectorState: gmailConnectorState, coreStore: coreStore, deviceId: deviceId)
        if recordingGate.allowsMeetingDetection { meetingTrigger.start(meetingsProvider: { [weak self] in self?.allUpcomingMeetings ?? [] }) }
        retentionScheduler.start(retention: retention, media: mediaSettings, deviceId: deviceId, store: coreStore, backgroundStore: backgroundStore, audio: audio,
                                 runner: mediaRetention)
        #if DEBUG
        // A proof run (ProofMode, DEBUG only) never backs up.
        if !ProofMode.isActive { backupScheduler.start() }
        #else
        backupScheduler.start()
        #endif
        // A drive mounting may be the media folder (or hold stored media) coming back.
        mountObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didMountNotification, object: nil, queue: .main
        ) { [weak self] note in
            guard let volume = note.userInfo?[NSWorkspace.volumeURLUserInfoKey] as? URL else { return }
            MainActor.assumeIsolated { self?.mediaRetention.volumeMounted(volume) }
        }
        // A Mac that slept through 15 quiet minutes asks "Still in a meeting?" on wake.
        wakeObserver = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.pollCheckIn()
                self?.applyCapturePause(.wokeFromSleep)
            }
        }
        systemActivity.onChange = { [weak self] in self?.applySystemPause() }
        systemActivity.start()
        routineScheduler.start(
            store: coreStore, slowStore: backgroundModelLane?.store, modelQueue: backgroundModelLane?.queue ?? CoreMemoryStore.slowLaneQueue, meetingsProvider: { [weak self] in self?.allUpcomingMeetings ?? [] },
            prepMeetingsProvider: { [weak self] in self?.allMeetingsWithSynced ?? [] }, routing: routing,
            promptLibrary: promptLibrary, meetingPrepLeadMinutes: { [weak self] in self?.meetingPrepSettings.leadMinutes ?? 30 },
            calendarConnectorState: calendarConnectorState, gmailConnectorState: gmailConnectorState,
            profile: profile, profileSuggestions: profileSuggestions,
            gate: { [weak self] in
                guard let self else { return .full }
                let approved = Set(self.syncState.devices.filter { $0.status == "approved" }.map(\.publicKey))
                return RoutineHost.gate(primaryId: self.routineHost.primaryDeviceId, ownId: self.deviceId, approvedDeviceIds: approved)
            },
            cloudPolicy: { [weak self] in
                guard let cloud = self?.settingsSyncCoordinator.cloudRoutines else { return .none }
                let now = Int64(Date().timeIntervalSince1970 * 1000)
                return RoutineCloudPolicy(
                    templates: cloud.cloudTemplates,
                    runnerFresh: CoreMemoryStore.cloudRunnerFresh(lastRunUnixMs: cloud.runnerLastRunMs, nowUnixMs: now),
                    readyBy: cloud.readyBy
                )
            }
        )
        // A "Prep ready" for briefs another device prepared, once each sync lands.
        if let coreStore {
            contentSyncCoordinator.$lastSyncedAt.dropFirst()
                .receive(on: DispatchQueue.main)
                .sink { [weak self] _ in self?.routineScheduler.announceSyncedPrep(store: coreStore) }
                .store(in: &cancellables)
        }
        Task { await profileSuggestions.reload() }
        // A restore that was switched to at this launch: the restored library is open, so sync may start (its first round
        // sends the old computer's unpushed rows before anything else), and a new computer keeps the library.
        LibraryRestoreModel.restartHook = { [weak self] in AppRestart.relaunchAfterExit(waitingAlsoFor: self?.mcpServerProcess.processIdentifier) }
        restoreIndexing.start()
        Task {
            let store = coreStore
            await RestoreSwapAfterLaunch.finishGoBack(root: SpikePaths.root, engine: LiveRestoreSwapEngine(), syncState: syncState) { former in
                guard let store else { return false }
                return await withCheckedContinuation { c in
                    CoreMemoryStore.accessQueue.async {
                        guard let next = FormerDeviceIds.adding(former, to: store.backupKVGet(FormerDeviceIds.key)) else { c.resume(returning: true); return }
                        c.resume(returning: store.backupKVSet(FormerDeviceIds.key, next))
                    }
                }
            }
            // A library kept over this Mac's own (by the person, or at day 30): its old id is listed before sync starts.
            await RestoreSwapAfterLaunch.listKeptFormerDevice(root: SpikePaths.root, engine: LiveRestoreSwapEngine()) {
                guard let store else { return nil }
                return await withCheckedContinuation { c in
                    CoreMemoryStore.accessQueue.async { c.resume(returning: store.listKeptFormerDevice(root: SpikePaths.root)) }
                }
            }
            await RestoreSwapAfterLaunch.finishNewComputer(root: SpikePaths.root, engine: LiveRestoreSwapEngine(), keys: DbKeyStore(), syncState: syncState)
            await syncState.silentResumeIfPossible()
        }
        // Ollama's installed models, now and every 10 minutes: they decide which one stands in
        // for a default that isn't installed (`RoutingSettings.ollamaDefaultModel`), with no
        // Settings or picker open. A failed read keeps the last list.
        Task { [routing] in
            while !Task.isCancelled {
                await routing.refreshOllamaModels(showsLoading: false)
                do { try await Task.sleep(for: .seconds(10 * 60)) } catch { break }
            }
        }
        #if DEBUG
        // A proof run (ProofMode, DEBUG only) checks for no update: a staged one would add a banner to every picture.
        if !ProofMode.isActive { updateChecker.start() }
        #else
        updateChecker.start()
        #endif
        // Before anything can request a round: no-store mode runs none, Away Mode's forced ones included.
        settingsSyncCoordinator.roundsAllowed = recordingGate.allowsSync
        // Installed before the periodic rounds start, so the first one counts.
        settingsSyncCoordinator.onRoundCompleted = { [weak self] ok in
            guard let self else { return }
            if ok { self.awaySettingsRoundCompleted = true }
            self.claimAwayDeviceIfNeeded()
        }
        // `$devices` fires before the list changes: read it on the next main turn.
        syncState.$devices.dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.claimAwayDeviceIfNeeded() }
            .store(in: &cancellables)
        // Enrolling or leaving sync changes the status: read the keychain afresh (after the change lands).
        syncState.$status.dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.syncEnrolledCache = nil }
            .store(in: &cancellables)
        if recordingGate.allowsSync { settingsSyncCoordinator.observeSyncState() }
        let clickHandler = NotificationClickHandler(
            open: { [weak self] link in self?.open(link, activateIfUnresolved: true) },
            openPrep: { [weak self] key in self?.showPrepBrief(key: key) },
            openAIProviders: { [weak self] in
                // Set first: SettingsView takes it on appear, or on change when already open.
                self?.pendingSettingsSection = .ai
                NSApp.activate(ignoringOtherApps: true)
                self?.openSettingsWindow?()
            },
            openStorage: { [weak self] in self?.openFreeUpSpace() },
            stillInMeeting: { [weak self] keep in self?.answerStillInMeeting(keep: keep) })
        notificationClickHandler = clickHandler
        UNUserNotificationCenter.current().delegate = clickHandler
        startBudgetNotices()
        contentSyncCoordinator.afterPull = { [weak self] in
            guard let self, let store = self.coreStore else { return }
            await self.liveAlertDelivery.afterPull {
                await AppState.run(on: CoreMemoryStore.accessQueue) {
                    store.takeUnnotifiedPeerAlerts(nowUnixMs: Int64(Date().timeIntervalSince1970 * 1000), maxAgeMs: LiveAlertDelivery.peerMaxAgeMs)
                }
            }
        }
        if recordingGate.allowsSync { contentSyncCoordinator.observeSyncState() }
        syncState.onSyncReset = { [weak self] in self?.contentSyncCoordinator.forgetSyncHistory() }
        scheduleJobsBatchStep()
        scheduleEpisodeSegmentStep()
        scheduleReplyPriorityStep()
        scheduleTopicsStep()
        scheduleTopicVaultStep(after: 60)
        scheduleTopicStepsStep()
        scheduleTopicNamingStep()
        scheduleScreenTextIngestStep()
        scheduleTranscriptBackfillStep()

        // Read the calendar the moment access is granted, not at the next 60 s refresh.
        permissions.$calendarGranted
            .removeDuplicates()
            .dropFirst()
            .sink { [weak self] granted in
                if granted { self?.calendar.accessGranted() }
            }
            .store(in: &cancellables)

        // FR-CAP-13: activity capture starts automatically the first time Accessibility
        // permission is confirmed granted -- during onboarding, or later via Settings --
        // removing the need for a separate manual step. `@Published`'s projected
        // publisher emits the CURRENT value immediately on subscribe, so if permission
        // was already granted before this app launch, this also covers that case (fires
        // right here at startup). `removeDuplicates()` prevents re-firing on every
        // subsequent `refresh()` poll tick once the value has settled. If the user
        // already toggled activity capture on before permission was granted (the app
        // allows this -- FR-ONB-2, runs under partial grants), `screenText` itself never
        // actually started; this handles that case by starting it directly once granted,
        // rather than going through `resumeActivityCapture()` (which would no-op since
        // `activityCaptureEnabled` is already true).
        permissions.$accessibilityGranted
            .removeDuplicates()
            .sink { [weak self] granted in
                guard let self, granted else { return }
                // A timed pause that has not ended keeps capture off, including at launch.
                if self.applyCapturePause(.appStarted) { return }
                if self.activityCaptureEnabled, self.recordingGate.allowsBackgroundCapture {
                    self.screenText.start()
                } else if !self.activityCaptureEnabled {
                    self.resumeActivityCapture(accessibilityGranted: granted)
                }
            }
            .store(in: &cancellables)

        // FR-MTG-2: a detected meeting only gets handled while no meeting is already
        // active -- if one's already running (manual, calendar, or a previous
        // detection), there's nothing useful to prompt for. Independent of activity
        // capture's state (FR-MTG-14) -- a detected meeting can be handled whether
        // activity capture is on or paused.
        meetingHeuristicDetector.$detectedMeeting
            .compactMap { $0 }
            .sink { [weak self] meeting in
                guard let self else { return }
                // Before the gate below, so a Zoom call during a recording still tells the Away device.
                if AwayAttendingWriter.isZoomCall(meeting) { self.trackZoomCallForAway(meeting) }
                // An Away Mode join holds the mic before its capture starts: not a meeting to prompt for.
                // Nor while a start is in flight (a split's next meeting: its call is still on).
                if self.activeMeetingId == nil, !self.isStartingMeeting, !self.awayCoordinator.isRunning {
                    self.meetingTrigger.handleDetectedMeeting(meeting)
                }
                self.meetingHeuristicDetector.clearDetection()
            }
            .store(in: &cancellables)

        // Gate the whole poller (not just its browser-URL-reading branch) on the
        // Settings toggle — `@Published`'s projected publisher emits the current value
        // immediately on subscribe, so this also covers app-launch: if the setting is
        // already off when this sink is set up, `stop()` fires right here with no extra
        // code needed for that case. `enabled` is the sink's own parameter, not a fresh
        // read of `meetingTrigger.heuristicDetectionEnabled` (which `@Published` updates
        // in `willSet`, i.e. still the *old* value while this sink runs).
        meetingTrigger.$heuristicDetectionEnabled
            .sink { [weak self] enabled in
                guard let self else { return }
                if enabled, self.recordingGate.allowsMeetingDetection {
                    self.meetingHeuristicDetector.start()
                } else {
                    self.meetingHeuristicDetector.stop()
                }
            }
            .store(in: &cancellables)

        // Task 7: start/stop the real MCP server process from the "Enable MCP Server"
        // Settings toggle -- `@Published`'s projected publisher emits the current value
        // immediately on subscribe, so this also covers app launch: if the toggle was
        // left on from a previous session, the server resumes right here with no extra
        // code needed for that case (same reasoning as the `heuristicDetectionEnabled`
        // sink above). Explicit toggle-off and full app quit are both handled by
        // `McpServerProcessManager` itself (`stop()`, and its own
        // `NSApplication.willTerminateNotification` observer, respectively).
        // The cloud apps switch (task 11) needs the same server: it runs while either switch is on, but the local
        // endpoint (127.0.0.1:4319) is open only while "Enable MCP Server" is on (McpServerPlan). For cloud apps that is
        // `active`: the switch is on and the Worker said this account may use them, so a switch left on never starts
        // the server for an account the Worker has not allowed.
        Publishers.CombineLatest(mcpServerProcess.$enabled, mcpRelay.$active)
            .map { McpServerPlan(localEnabled: $0, cloudAppsEnabled: $1) }
            .removeDuplicates()
            .sink { [weak self] plan in
                guard let self else { return }
                if plan.runs {
                    // Only once the launch's plan reached StartMcpServer (X4): the server
                    // must never see a database the launch has not finished with.
                    guard self.mcpAllowedByLaunch else { return }
                    if McpServerPlan.needsRestart(running: self.mcpServerProcess.runningPlan, wanted: plan) {
                        self.mcpServerProcess.restart(plan)
                    } else {
                        self.mcpServerProcess.start(plan)
                    }
                } else {
                    self.mcpServerProcess.stop()
                }
            }
            .store(in: &cancellables)

        mcpServerProcess.$admin
            .removeDuplicates()
            .sink { [weak self] endpoint in self?.mcpRelay.setAdmin(endpoint) }
            .store(in: &cancellables)
        // Every paid plan, Cloud included: the Worker's own check (`paidTier`). Unpaid accounts see "Needs Whimbrel Plus."
        syncState.$plan
            .map { CloudAppsCardModel.planAllowsCloudApps(plan: $0?.plan) }
            .removeDuplicates()
            .sink { [weak self] onPlus in self?.mcpRelay.onPlus = onPlus }
            .store(in: &cancellables)

        frontmostTracker.start()
        // The frontmost app is read first, before the panel can take focus.
        onHotkey = { [weak self] in
            let frontmost = NSWorkspace.shared.frontmostApplication.flatMap(FrontmostAppTracker.frontmost)
            self?.toggleHotkeyPanel(frontmost: frontmost)
        }
        hotkeyService.start { [weak self] in self?.onHotkey?() }

        meetingTrigger.$pendingPrompt
            .sink { [weak self] prompt in
                guard let self else { return }
                guard let prompt else {
                    self.callWaitTimer?.invalidate()
                    self.callWaitTimer = nil
                    self.meetingAlertPanel.hidePrompt()
                    return
                }
                self.handlePrompt(prompt)
            }
            .store(in: &cancellables)

        // `@Published` fires on willSet, so read the sources after the hop (as `persistCalendarEventItems` does).
        calendar.$upcomingWeek
            .merge(with: googleCalendarPolling.$oauthMeetings)
            .merge(with: $syncedMeetings)
            .sink { [weak self] _ in
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.upcomingWeekMeetings = Self.weekMeetings(
                        eventKit: self.calendar.upcomingWeek, oauth: self.googleCalendarPolling.oauthMeetings, now: Date(), synced: self.syncedMeetings
                    )
                }
            }
            .store(in: &cancellables)

        calendar.$upcomingMeetings
            .merge(with: calendar.$upcomingWeek)
            .merge(with: calendar.$syncEvents)  // a change past the week window must be persisted too
            .merge(with: googleCalendarPolling.$oauthMeetings)
            .sink { [weak self] _ in
                DispatchQueue.main.async {
                    self?.persistCalendarEventItems()
                    self?.refreshSyncedMeetings()
                }
            }
            .store(in: &cancellables)

        // Rows pulled by a sync round, and one read at launch for what an earlier run already pulled.
        contentSyncCoordinator.$lastSyncedAt.dropFirst()
            .receive(on: DispatchQueue.main)
            .sink { [weak self] _ in self?.refreshSyncedMeetings() }
            .store(in: &cancellables)
        DispatchQueue.main.async { [weak self] in self?.refreshSyncedMeetings() }
    }

    /// A new pending prompt: Away Mode's if it takes it, else the alert panel (or a hold).
    /// Also where a held prompt goes once its recording ends on its own.
    private func handlePrompt(_ prompt: QualifyingMeeting) {
        callWaitTimer?.invalidate()
        callWaitTimer = nil
        if AwayModeCoordinator.takesPrompt(prompt, enabled: awayRunsHere, joinAvailable: Self.awayZoomJoinEnabled) {
            meetingAlertPanel.hidePrompt()
            scheduleAwayRun(for: prompt)
            return
        }
        promptNormally(prompt)
    }

    /// The meeting-alert panel for a pending prompt (Away Mode off, or it handed the meeting back).
    private func promptNormally(_ prompt: QualifyingMeeting) {
        // During a recording the prompt couldn't start anything (`startCapture` needs no
        // active meeting), so a calendar prompt waits for its start and splits instead.
        if prompt.source != .detected, activeMeetingId != nil || isStartingMeeting {
            holdForSplit(prompt)
            return
        }
        // A calendar event only auto-starts once this Mac is in the call (mic and audio
        // output both in use): with several Macs in one room, an event on a Mac that
        // isn't in it would otherwise record whatever its mic overhears. Until then the
        // prompt waits, and the countdown starts if the call begins while it's showing.
        let decision = CallAutoStart.decide(autoStartEnabled: self.meetingTrigger.autoStartEnabled,
                                            source: prompt.source, inCall: CallAutoStart.isInCall())
        self.showMeetingAlert(for: prompt, autoStart: decision.autoStart)
        guard decision.waitForCall else { return }
        self.callWaitTimer = Timer.scheduledCoalescedTimer(withTimeInterval: 5, repeats: true) { [weak self] timer in
            Task { @MainActor in
                guard let self, self.meetingTrigger.pendingPrompt?.id == prompt.id else {
                    timer.invalidate()
                    return
                }
                guard CallAutoStart.isInCall() else { return }
                timer.invalidate()
                self.callWaitTimer = nil
                self.showMeetingAlert(for: prompt, autoStart: true)
            }
        }
    }

    /// The recording `MeetingSplit` compares a next meeting against; nil until its row lands.
    /// Its start is the meeting's original one, so a continued or joined meeting counts from
    /// when it really began.
    private var splitCurrent: MeetingSplit.Current? {
        guard activeMeetingId != nil, let activeMeetingStartedAt else { return nil }
        return .init(calendarEvent: activeCalendarEvent, link: activeCallLink, meetingStartedAt: activeMeetingStartedAt)
    }

    /// The call's current URL where it can be read: a Google Meet tab in the frontmost browser.
    // ponytail: native Zoom/Teams expose no meeting ID here, so rule 2 only sees Meet tabs.
    private func liveCallURL() -> String? {
        MeetingHeuristicDetector.resolveFrontmostGoogleMeetWindow().flatMap(BrowserMeetingCheck.currentURL(of:))
    }

    /// Holds a calendar prompt that came in during a recording, checking every 5 s
    /// (`MeetingSplit.holdAction`, with the event re-read from the calendar) until its
    /// meeting starts and splits, the recording ends on its own (then it's a normal prompt),
    /// or the meeting is over, gone or declined.
    private func holdForSplit(_ next: QualifyingMeeting) {
        Task { @MainActor [weak self] in
            while true {
                guard let self, self.meetingTrigger.pendingPrompt?.id == next.id else { return }
                // An Away Mode recording is never split (it leaves the call itself): wait.
                let action = MeetingSplit.holdAction(
                    recording: self.activeMeetingId != nil || self.isStartingMeeting,
                    current: self.awayCoordinator.isRunning ? nil : self.splitCurrent,
                    next: self.allUpcomingMeetings.first { $0.id == next.id },
                    liveCallURL: { self.liveCallURL() }, now: Date()
                )
                switch action {
                case .wait: break
                case .prompt: return self.handlePrompt(next)
                case .split: return self.splitForNextMeeting(next)
                case .drop: return self.meetingTrigger.dismissPrompt()
                }
                try? await Task.sleep(nanoseconds: 5_000_000_000)
            }
        }
    }

    /// A calendar prompt still showing when another recording starts could no longer start
    /// its meeting (`startCapture`'s guard), so it is held for a split too. `startingId` is
    /// the meeting being started, whose own prompt (an Away Mode run's) is left alone.
    private func holdPendingPromptForSplit(startingId: String?) {
        guard let prompt = meetingTrigger.pendingPrompt, prompt.source != .detected, prompt.id != startingId else { return }
        callWaitTimer?.invalidate()
        callWaitTimer = nil
        meetingAlertPanel.hidePrompt()
        holdForSplit(prompt)
    }

    /// Ends the active meeting and starts `next` (still the pending prompt), then offers
    /// "Keep together". Audio stops and restarts, a sub-second gap between the two files.
    private func splitForNextMeeting(_ next: QualifyingMeeting) {
        guard let earlierId = activeMeetingId else { return }
        // Low disk: the next meeting couldn't start, so keep recording this one whole
        // (`hasRoomToRecord` posts the usual notice) and drop the held prompt.
        guard hasRoomToRecord() else {
            meetingTrigger.dismissPrompt()
            return
        }
        let earlierTitle = activeMeetingTitle ?? "Meeting"
        MeetingSplit.log.notice("meeting \(earlierId): split for the next calendar meeting")
        endMeeting(reason: .split)
        let splitAt = Date()
        meetingTrigger.acceptPrompt()  // -> startCapture(for: next); hides the prompt panel
        guard isStartingMeeting else { return }  // refused (disk): nothing to keep together
        let generation = captureGeneration
        meetingAlertPanel.showKeepTogether(for: next, earlierTitle: earlierTitle) { [weak self] in
            self?.keepTogether(earlierId: earlierId, splitAt: splitAt, generation: generation)
        }
        // Offered for as long as meeting continue would have joined a restart.
        DispatchQueue.main.asyncAfter(deadline: .now() + MeetingContinuation.continueWindow) { [weak self] in
            self?.meetingAlertPanel.hideKeepTogether(for: next.id)
        }
    }

    /// "Keep together": the split-off meeting's recording becomes the earlier meeting's next
    /// part, as meeting continue does, and the split-off meeting is deleted. Audio keeps
    /// going; only the bookkeeping moves. `generation` is the split's start: if that
    /// recording ended or was replaced meanwhile, nothing changes (or the reopen is undone).
    /// The rejoin queues behind the split-off meeting's own insert on `accessQueue`, so a tap
    /// before that row lands still works.
    private func keepTogether(earlierId: Int64, splitAt: Date, generation: Int) {
        guard generation == captureGeneration, Date().timeIntervalSince(splitAt) <= MeetingContinuation.continueWindow,
              let store = coreStore else { return }
        let partStartMs = Int64(splitAt.timeIntervalSince1970 * 1000)
        CoreMemoryStore.accessQueue.async {
            guard let rejoined = MeetingSplit.rejoin(store: store, meetingId: earlierId, partStartUnixMs: partStartMs) else {
                MeetingSplit.log.error("meeting \(earlierId): keep together could not add a part; left split")
                return
            }
            DispatchQueue.main.async { [weak self] in
                guard let self, generation == self.captureGeneration, !self.isStartingMeeting,
                      let splitId = self.activeMeetingId, splitId != earlierId else {
                    MeetingSplit.log.error("meeting \(earlierId): keep together lost to the recording ending; left split")
                    CoreMemoryStore.accessQueue.async { store.undoMeetingReopen(meetingId: earlierId, partIndex: rejoined.partIndex) }
                    return
                }
                self.finishKeepTogether(rejoined, splitId: splitId, store: store)
            }
        }
    }

    private func finishKeepTogether(_ rejoined: MeetingSplit.Rejoined, splitId: Int64, store: CoreMemoryStore) {
        let earlier = rejoined.meeting
        // Before the split-off row's draft is read below.
        NotificationCenter.default.post(name: ActiveNoteAutosaveController.flushRequest, object: nil)
        // Stop the split-off meeting's snapshots before its slides move.
        meetingSnapshotService?.stop()
        meetingSnapshotService = nil
        // Queued before `activeMeetingId` changes, so the live writes for the joined part land after.
        CoreMemoryStore.accessQueue.async { store.clearLiveSegments(meetingId: earlier.id) }
        let start = Date(timeIntervalSince1970: TimeInterval(earlier.startUnixMs) / 1000)
        let typedSinceSplit = meetingNotes
        let carried = MeetingContinuation.notes(stored: earlier.notes, lastEnded: lastEndedMeetingNotes, meetingId: earlier.id)
        meetingNotes = [carried, typedSinceSplit].filter { !$0.isEmpty }.joined(separator: "\n")
        activeMeetingId = earlier.id
        activeMeetingStartedAt = start
        activeMeetingTitle = earlier.title
        activeMeetingIsContinued = true
        activePartIndex = rejoined.partIndex
        // The event, end detector and check-in stay the split-off meeting's: they describe
        // the call now recording.
        // The split-off slides move into the earlier meeting (never deleted), then its row
        // goes. Behind the media retention work in flight, like the manual split. Snapshots
        // restart once the earlier meeting's folder is settled.
        let storage = makeSnapshotStorage()
        let appBundleID = activeMeetingBundleID, provider = activeCallLink?.provider
        MediaMover.queue.async {
            let (dir, splitTodayNotes): (String?, String?) = CoreMemoryStore.accessQueue.sync {
                // What was typed on Today since the split lives in the split-off row's draft, which
                // goes with the row: read it first and carry it into the notes of the joined recording.
                let splitNotes = store.getMeetingNoteDraft(meetingId: splitId)?.personalNotes
                switch MeetingSplit.absorb(store: store, into: earlier.id, from: splitId,
                                           makeFolder: { try storage.makeMeetingFolder(start: $0, title: $1) }) {
                case nil:
                    MeetingSplit.log.error("meeting \(splitId): keep together could not move its slides; row kept")
                case .some:
                    MeetingSplit.discard(store: store, meetingId: splitId)
                }
                return (store.meetingSnapshotsInfo(meetingId: earlier.id)?.dir, splitNotes)
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                MeetingLifecycle.postMeetingsChanged([earlier.id, splitId])
                guard self.activeMeetingId == earlier.id else { return }
                if let carried = splitTodayNotes {
                    self.meetingNotes = LiveNotesMerge.combined(library: self.meetingNotes, draft: carried)
                }
                let existingFolder = dir
                    .map { URL(fileURLWithPath: $0, isDirectory: true) }
                    .flatMap { FileManager.default.fileExists(atPath: $0.path) ? $0 : nil }
                self.startMeetingSnapshots(meetingId: earlier.id, start: start, title: earlier.title, appBundleID: appBundleID,
                                           provider: provider, existingFolder: existingFolder, browserWindowProvider: { nil })
            }
        }
    }

    /// docs/superpowers/specs/2026-08-07-items-schema-migration-design.md: persists
    /// calendar events into `items` whenever the merged calendar/Google Calendar poll
    /// changes — one integration point regardless of which calendar an event came from.
    /// `$upcomingMeetings`/`$oauthMeetings`, like `objectWillChange`, fire on `willSet` —
    /// *before* the new value lands — so reading the sources synchronously inside the
    /// sink would see the previous poll's data. The subscription above defers
    /// the call with `DispatchQueue.main.async` so it runs after both `@Published`
    /// properties have finished mutating, and the sources reflect the fresh
    /// poll by the time this reads them (what is synced is `syncMeetings`, not
    /// `allUpcomingMeetings`). The actual FFI call is dispatched onto
    /// `CoreMemoryStore.accessQueue` — the same shared queue every other coreStore
    /// caller in this file uses, per `CoreMemoryStore`'s not-thread-safe contract.
    private var lastPresenceCount: Int?
    private var presenceEmptyStreak = 0
    private var lastPresenceGeneration = 0

    private func persistCalendarEventItems() {
        let now = Date()
        let meetings = Self.syncMeetings(
            eventKit: calendar.upcomingMeetings, week: calendar.syncEvents, oauth: googleCalendarPolling.oauthMeetings, now: now
        )
        let inputs = meetings.compactMap { CoreMemoryStore.calendarEventItem(for: $0, deviceId: deviceId) }
        let confirmed = Self.confirmedPresence(
            current: Self.eventKitPresence(
                eventKit: calendar.upcomingMeetings, week: calendar.syncEvents, now: now, fetchSucceeded: calendar.lastFetchSucceeded
            ),
            previousCount: lastPresenceCount, emptyStreak: presenceEmptyStreak,
            generation: calendar.fetchGeneration, lastGeneration: lastPresenceGeneration
        )
        presenceEmptyStreak = confirmed.emptyStreak
        lastPresenceGeneration = confirmed.lastGeneration
        let present = confirmed.present
        if let present { lastPresenceCount = present.count }
        guard let store = coreStore, !inputs.isEmpty || present != nil else { return }
        CoreMemoryStore.accessQueue.async {
            store.upsertCalendarEventItems(inputs)
            // After the upsert, so a meeting never flickers absent. An empty list is a real answer.
            if let present {
                store.calendarPresenceReplace(
                    source: "apple_calendar", account: "eventkit",
                    windowStart: now, windowEnd: now.addingTimeInterval(Self.calendarSyncHorizon), present: present
                )
            }
        }
    }

    var statusSummary: String {
        if recordingPaused, let activeMeetingTitle { return "Recording paused — \(activeMeetingTitle)" }
        var parts: [String] = []
        if audio.systemAudioActive { parts.append("system audio") }
        if audio.micActive { parts.append("mic") }
        if screenText.isRunning { parts.append("screen text") }
        let suffix: String
        if parts.isEmpty {
            suffix = activityCaptureEnabled ? String(localized: "Activity capture on — waiting for permissions") : String(localized: "Activity capture paused")
        } else {
            suffix = "Capturing: \(parts.joined(separator: ", "))"
        }
        guard let activeMeetingTitle else { return suffix }
        return "\(suffix) — \(activeMeetingTitle)"
    }

    /// FR-ONB-2: capability -> reason it's currently inactive.
    var inactiveCapabilities: [(capability: String, reason: String)] {
        var reasons: [(String, String)] = []
        if !permissions.screenRecordingGranted {
            reasons.append(("System audio", "Screen & System Audio Recording permission not granted."))
        }
        if !permissions.microphoneGranted {
            reasons.append(("Microphone", "Microphone permission not granted."))
        }
        if !permissions.accessibilityGranted {
            reasons.append(("Screen text", "Accessibility permission not granted."))
        }
        if activeMeetingId != nil, let degradedReason = audio.degradedReason {
            reasons.append(("System audio", degradedReason))
        }
        if activeMeetingId != nil, let micDegradedReason = audio.micDegradedReason {
            reasons.append(("Microphone", micDegradedReason))
        }
        return reasons
    }

    /// Settings → Connectors → "Use your own Google Cloud project" saved or cleared it:
    /// both Google connectors switch client, and accounts the old client signed in are
    /// flagged for reconnect. Sync sign-in keeps the built-in client.
    func googleConnectorClientChanged() {
        calendarConnectorState.reloadClient()
        gmailConnectorState.reloadClient()
    }

    func toggleActivityCapture() {
        // With a timed pause in effect the toggle means "resume now"; the model decides the rest.
        switch CapturePauseModel.state(captureOn: activityCaptureEnabled, resumeAt: captureResumeAt) {
        case .on: applyCapturePause(.turnOff)
        case .paused: applyCapturePause(.resumeNow)
        case .off: applyCapturePause(.turnOn)
        }
    }

    /// FR-CAP-13: activity capture is independent of meeting state in both
    /// directions -- this never touches `activeMeetingId`/audio.
    private func resumeActivityCapture(accessibilityGranted: Bool? = nil) {
        // Without a store the captured text could never be stored (orphan files).
        guard !activityCaptureEnabled, recordingGate.allowsBackgroundCapture else { return }
        activityCaptureEnabled = true
        if accessibilityGranted ?? permissions.accessibilityGranted {
            screenText.start()
        }
    }

    private func pauseActivityCapture() {
        activityCaptureEnabled = false
        screenText.stop()
    }

    // MARK: Timed pause

    /// "Pause for 15 minutes", "Pause for 1 hour", "Pause until tomorrow". Does nothing with capture off.
    func pauseCapture(_ choice: CapturePauseChoice) { applyCapturePause(.pause(choice)) }

    func resumeCaptureNow() { applyCapturePause(.resumeNow) }

    /// Delete everything turns capture off for good and drops any stored pause time.
    func captureDidDeleteEverything() {
        applyCapturePause(.deleteEverything)
    }

    /// Runs one event through `CapturePauseModel` and does what it says. Returns true while a timed
    /// pause is still in effect. Everything that gates capture today (Accessibility, the recording gate,
    /// no-store mode) still gates it: a resume goes through `resumeActivityCapture`.
    @discardableResult
    private func applyCapturePause(_ event: CapturePauseEvent, now: Date = Date()) -> Bool {
        let state = CapturePauseModel.state(captureOn: activityCaptureEnabled, resumeAt: captureResumeAt)
        let result = CapturePauseModel.next(state: state, resumeAt: captureResumeAt, now: now, event: event)
        switch result.action {
        case .start: resumeActivityCapture()
        case .stop: pauseActivityCapture()
        case .none: break
        }
        if captureResumeAt != result.resumeAt {
            captureResumeAt = result.resumeAt
            if let at = result.resumeAt {
                UserDefaults.standard.set(at, forKey: Self.captureResumeAtKey)
            } else {
                UserDefaults.standard.removeObject(forKey: Self.captureResumeAtKey)
            }
        }
        scheduleCapturePauseTimer()
        return result.state == .paused
    }

    /// A timer wakes the check; the check compares the wall clock, so sleep cannot stretch or lose a pause.
    private func scheduleCapturePauseTimer() {
        capturePauseTimer?.invalidate()
        capturePauseTimer = nil
        guard let at = captureResumeAt else { return }
        let timer = Timer(timeInterval: CapturePauseModel.secondsUntil(at, now: Date()) + 0.5, repeats: false) { [weak self] _ in
            MainActor.assumeIsolated { self?.applyCapturePause(.timeReached) }
        }
        timer.tolerance = 1
        RunLoop.main.add(timer, forMode: .common)
        capturePauseTimer = timer
    }

    /// Away Mode couldn't post its recording notice (#1303): ends that meeting with `discardAudio`. False, and nothing
    /// ends, when it isn't the active recording or its start hasn't finished.
    func endActiveMeetingUnannounced(meetingId: Int64) -> Bool {
        guard activeMeetingId == meetingId, !isStartingMeeting else { return false }
        endMeeting(reason: nil, discardAudio: true)
        return true
    }

    static let awayDiscardLog = Logger(subsystem: Bundle.main.bundleIdentifier ?? "Whimbrel", category: "away-mode")

    /// The Away meeting whose chat notice isn't posted yet (#1303). A part of it that ends meanwhile is held, not
    /// transcribed, so nothing of it is transcribed or summarized unless the notice goes up.
    var awayNoticePendingMeetingId: Int64?
    struct HeldTranscription { let meetingId: Int64; let partIndex: Int64; let audioPath: String?; let recordedAudio: [URL]; let notes: String; let autoTrim: Bool }
    private(set) var heldAwayTranscription: HeldTranscription?

    /// The notice went up, or the recording is kept for another reason: a held part is transcribed as usual.
    func releaseAwayNoticeHold() {
        awayNoticePendingMeetingId = nil
        guard let held = heldAwayTranscription else { return }
        heldAwayTranscription = nil
        transcribePart(meetingId: held.meetingId, partIndex: held.partIndex, audioPath: held.audioPath, notes: held.notes, autoTrim: held.autoTrim)
    }

    /// The notice wasn't posted and the meeting had already ended: its held part is deleted, never transcribed.
    /// True when there was one for this meeting.
    func discardHeldAwayTranscription(meetingId: Int64) -> Bool {
        awayNoticePendingMeetingId = nil
        guard let held = heldAwayTranscription, held.meetingId == meetingId else { return false }
        heldAwayTranscription = nil
        // Every file the part recorded (system audio and, if any, the microphone), not only the transcribed one.
        let paths = Set(held.recordedAudio.map(\.path) + [held.audioPath].compactMap { $0 })
        for path in paths where FileManager.default.fileExists(atPath: path) {
            RecordingPausedSpans.remove(forAudioPath: path)
            do { try FileManager.default.removeItem(atPath: path) } catch {
                Self.awayDiscardLog.error("meeting \(meetingId, privacy: .public): couldn't delete held unannounced audio: \(error.localizedDescription, privacy: .public)")
            }
        }
        return true
    }

    /// FR-MTG-5: the single entry point for ending the active meeting — used by both
    /// the manual "End Meeting" button and `MeetingEndDetector`'s automatic heuristics.
    /// With no meeting row (e.g. the DB insert for a manual capture failed, leaving
    /// `activeMeetingId` nil per `startManualMeeting()`'s degrade-gracefully behavior)
    /// but audio still recording, it stops the recording rather than no-op; with an
    /// insert still in flight it waits for that. Independent of activity capture
    /// (FR-MTG-14) -- this never touches `activityCaptureEnabled`/`screenText`.
    /// `reason` is set only by `MeetingEndDetector`; a manual End passes none.
    ///
    /// With a start still waiting on its meeting row and its audio already on (a detected or calendar
    /// start), the audio stops at once and the meeting is finished through the normal end when the row
    /// lands (`requestStopDuringStart`); a second Stop meanwhile does nothing.
    func endActiveMeetingIfNeeded(reason: MeetingEndDetector.EndReason? = nil) {
        carryOutStop(StartStopRules.stopAction(
            hasRow: activeMeetingId != nil, isStarting: isStartingMeeting, audioStartedAhead: audioStartedAhead,
            stopRequested: startStopRequested,
            audioLive: audio.systemAudioActive || audio.micActive || meetingEndDetector.isRunning), reason: reason)
    }

    private func carryOutStop(_ action: StartStopRules.StopAction, reason: MeetingEndDetector.EndReason?) {
        switch action {
        case .endMeeting: endMeeting(reason: reason, autoTrim: reason?.endsWithAutoTrim ?? false)
        case .stopAudioAndEndWhenRowLands: requestStopDuringStart(reason: reason)
        case .stopRowlessRecording: stopRowlessRecording()
        case .nothing: break
        }
    }

    /// A Stop during a start whose audio runs ahead of its row. The audio goes off now (microphone and
    /// system audio, so the indicators and meters go off with it); `captureGeneration` is NOT bumped, so
    /// the start is not abandoned. `finishStartingCapture` sees the request, and once the row lands it
    /// attaches the audio captured so far and ends the meeting through `endMeeting`, the same end a
    /// short meeting gets. `isStartingMeeting` stays true meanwhile, so nothing else starts.
    private func requestStopDuringStart(reason: MeetingEndDetector.EndReason?) {
        startStopRequested = true
        startStopReason = reason
        audio.stop()
        objectWillChange.send()  // the menu reads plain vars
    }

    /// Resets the in-flight start's stop bookkeeping; every exit of a start calls it.
    private func clearStartInFlight() {
        audioStartedAhead = false
        pendingAudioStart = nil
        audioStartBegan = false
        startStopRequested = false
        startStopReason = nil
        startAudioSettled = false
        objectWillChange.send()
    }

    /// The detected-call and calendar bookkeeping a normal end does, for a stopped start that ended with
    /// no meeting to end (nothing was recorded, so its row was deleted or its reopen undone).
    private func tellStoppedStartEnded(_ meeting: QualifyingMeeting, inheritedEvent: MeetingContinuation.CalendarEvent?,
                                       reason: MeetingEndDetector.EndReason?) {
        // As endMeeting does. This start's completion has already landed and nothing after it compares
        // the old generation; the bump only retires a "Keep together" offered for this start.
        captureGeneration += 1
        meetingAlertPanel.hideKeepTogether()
        if let bundleID = meeting.appBundleID { meetingHeuristicDetector.meetingEnded(bundleID: bundleID) }
        let eventId = (meeting.source == .calendar || meeting.source == .googleCalendar) ? meeting.id : inheritedEvent?.id
        if let eventId { meetingTrigger.meetingEnded(eventId: eventId, reason: reason) }
    }

    /// Stops a recording that has no meeting row because its insert failed, and clears its state.
    /// Bumping the generation abandons any start still in flight. The audio stays on disk; the launch
    /// re-link can't match it (no row), so retention's orphan sweep is what eventually removes it.
    /// Never used for a start still waiting on its row: that is `requestStopDuringStart`, which keeps
    /// the audio and the meeting.
    private func stopRowlessRecording() {
        captureGeneration += 1
        finishRecordingPause(audioPath: audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path)
        audio.stop()
        meetingEndDetector.stop()
        stopCheckIn()
        participantCountEstimator?.stop()
        participantCountEstimator = nil
        if let bundleID = activeMeetingBundleID {
            meetingHeuristicDetector.meetingEnded(bundleID: bundleID)
        }
        activeMeetingBundleID = nil
        activeCalendarEvent = nil
        activeCallLink = nil
        activeMeetingTitle = nil
        activeMeetingStartedAt = nil
        activePartIndex = nil
        activeMeetingIsContinued = false
    }

    /// FR-MTG-14: an explicit "Start Meeting" action, independent of activity
    /// capture's state in either direction. Gives a manual meeting a real `meeting`
    /// row, mirroring `startCapture(for:)`'s async-insert-then-proceed pattern — but
    /// without a `QualifyingMeeting`, since a manual meeting has no calendar event or
    /// detected-app context to build one from.
    func startManualMeeting() {
        guard recordingGate.allow(.manual) else { return }
        guard activeMeetingId == nil, !isStartingMeeting, hasRoomToRecord() else { return }
        permissions.request(.notifications) // no-op once answered
        // Set immediately (synchronously, before the async insertMeeting round-trip
        // below) so a rapid second "Start Meeting" click during that gap is blocked —
        // `activeMeetingId` itself isn't set until the round-trip completes. Mirrors
        // `startCapture(for:)`'s identical synchronous set for the same reason.
        isStartingMeeting = true
        holdPendingPromptForSplit(startingId: nil)
        captureGeneration += 1
        let thisGeneration = captureGeneration
        let startDate = Date()
        let startMs = Int64(startDate.timeIntervalSince1970 * 1000)
        let newMeeting = CoreNewMeeting(
            deviceId: deviceId,
            startUnixMs: startMs,
            endUnixMs: nil,
            title: "Meeting",
            attendees: [],
            trigger: .manual,
            audioPath: nil,
            status: .recording
        )
        guard let store = coreStore else {
            finishStartingManualCapture(insertedMeetingId: nil, partIndex: nil, start: startDate, trigger: newMeeting.trigger, generation: thisGeneration)
            return
        }
        // Quitting waits for this insert (`AppTerminationGuard`), so it is not dropped with the queue.
        PendingRecordingStarts.shared.begin()
        CoreMemoryStore.accessQueue.async {
            let insertedId = store.insertMeeting(newMeeting)
            // Manual meetings have no continue key, so they never continue.
            let partIndex = insertedId.flatMap { store.beginMeetingPart(meetingId: $0, startUnixMs: startMs, continueKey: nil) }
            PendingRecordingStarts.shared.end()
            DispatchQueue.main.async { [weak self] in
                self?.finishStartingManualCapture(insertedMeetingId: insertedId, partIndex: partIndex, start: startDate, trigger: newMeeting.trigger, generation: thisGeneration)
            }
        }
    }

    /// The meeting row could not be written, so nothing starts: the refusal shows in the window and
    /// as a notification, as for a start with no store.
    private func refuseStartWithoutRow() {
        recordingGate.notify(LibraryCopyRedesign.map(EncryptionCopy.recordingNotSaved))
    }

    /// Mirrors `finishStartingCapture(for:insertedMeetingId:generation:)`'s exact
    /// race-guard shape: if a newer meeting-start happened during the async insert
    /// above (`generation != captureGeneration`), the just-inserted row (if any) is
    /// immediately completed with a null `audioPath` — no audio ever started for that
    /// already-cancelled session — rather than left stuck at `.recording` forever.
    private func finishStartingManualCapture(insertedMeetingId: Int64?, partIndex: Int64?, start: Date, trigger: CoreMeetingTrigger, generation: Int) {
        isStartingMeeting = false
        guard generation == captureGeneration else {
            completeAbandonedStart(meetingId: insertedMeetingId, partIndex: partIndex)
            return
        }
        // No row, no recording: say so instead of recording on with nothing to save it under.
        guard case .proceed = RecordingStartInsert.outcome(insertedMeetingId: insertedMeetingId) else {
            refuseStartWithoutRow()
            return
        }
        activeMeetingId = insertedMeetingId
        activeMeetingStartedAt = insertedMeetingId == nil ? nil : start
        activeMeetingTitle = "Meeting"
        activeMeetingIsContinued = false
        activePartIndex = partIndex
        activeMeetingBundleID = nil
        activeCalendarEvent = nil
        activeCallLink = nil
        meetingNotes = ""
        Task { await audio.start() }
        if let insertedMeetingId {
            startMeetingSnapshots(meetingId: insertedMeetingId, start: start, title: "Meeting",
                                  appBundleID: nil, provider: nil, browserWindowProvider: { nil })
            startCheckIn(startedAt: start)
            if StillInMeeting.applies(to: trigger) { stillInMeeting = (promptShownAt: nil, keptAt: nil, polledAt: nil) }
        }
        // No app, tab or schedule, and audio always "active" so a quiet room never trips the
        // silence rule: only max duration (4 h, core) ends a manual meeting here.
        meetingEndDetector.start(
            scheduledEndUnixMs: nil,
            appBundleID: nil,
            browserMeetingWindow: nil,
            isAudioActive: { true },
            suppressMaxDuration: checkInSuppressesMaxDuration,
            onEnded: { [weak self] reason in self?.endActiveMeetingIfNeeded(reason: reason) }
        )
    }

    /// Disk preflight (spec §4): below 5 GB free, refuse to start. Runs before any start
    /// state is set, so a refusal leaves nothing to undo.
    /// Sets `menuBarElapsed` now and every 30 s while a meeting records; clears it when none does.
    /// Publishes only when the text changes, so the menu bar redraws at most once a minute.
    private func restartMenuBarElapsedTimer() {
        menuBarElapsedTimer?.invalidate()
        menuBarElapsedTimer = nil
        guard activeMeetingStartedAt != nil else {
            menuBarElapsed = nil
            return
        }
        refreshMenuBarElapsed()
        let timer = Timer.coalescedTimer(timeInterval: 30, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.refreshMenuBarElapsed() }
        }
        RunLoop.main.add(timer, forMode: .common)
        menuBarElapsedTimer = timer
    }

    private func refreshMenuBarElapsed() {
        guard let startedAt = activeMeetingStartedAt else { return }
        // Recorded time: a paused stretch does not count
        let now = Date()
        let text = ElapsedLabel.text(now.timeIntervalSince(startedAt) - (recordingPause?.pausedSeconds(now: now) ?? 0))
        if text != menuBarElapsed { menuBarElapsed = text }
    }

    private func hasRoomToRecord() -> Bool {
        guard RecordingLimits.canStart(freeBytes: RecordingLimits.freeBytes()) else {
            recordingGate.notify(StatusMenuCopy.lowDiskStart)
            return false
        }
        return true
    }

    /// A plain notification, with no actions. It does not show while Whimbrel is in front; what must
    /// be seen there goes through `recordingGate.notify`.
    private func postRecordingNotice(_ body: String) {
        let content = UNMutableNotificationContent()
        content.title = "Whimbrel"
        content.body = body
        content.sound = .default
        let request = UNNotificationRequest(identifier: "recording-notice-\(UUID().uuidString)", content: content, trigger: nil)
        UNUserNotificationCenter.current().add(request) { error in
            if let error {
                Logger(subsystem: "com.mpointer.kestrel", category: "recording-failsafe")
                    .error("Failed to post recording notice: \(error.localizedDescription, privacy: .public)")
            }
        }
    }

    /// Passed to both detector starts: a showing prompt or a recent "Keep recording"
    /// holds off the 4 h max duration (ruling R0/R5).
    private var checkInSuppressesMaxDuration: () -> Bool {
        { [weak self] in self?.activeCheckIn?.suppressesMaxDuration(now: Date()) ?? false }
    }

    /// The "Still recording?" check-in (spec §2). `startedAt` is the meeting's start, the
    /// continued meeting's original one for a continuation. The 5 s poll decides; the
    /// panel and notification only display.
    /// `asks` false (an Away capture, #1324): no hourly prompt, only the silence warning.
    private func startCheckIn(startedAt: Date, asks: Bool = true) {
        stopCheckIn()
        activeCheckIn = asks ? recordingCheckInSettings.makeCheckIn(startedAt: startedAt) : nil
        _ = audio.micPeak.take(); _ = audio.systemPeak.take()   // drop stale peaks
        silenceWatch = SilenceWatch()
        let timer = Timer.coalescedTimer(timeInterval: 5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.pollCheckIn() }
        }
        RunLoop.main.add(timer, forMode: .common)
        checkInTimer = timer
    }

    private func stopCheckIn() {
        checkInTimer?.invalidate()
        checkInTimer = nil
        activeCheckIn = nil
        silenceWatch = nil
        silenceWarning = nil
        recordingCheckInPanel.hide()
        if stillInMeeting != nil { removeStillInMeetingNotice() }
        stillInMeeting = nil
        loggedQuietSince = nil
    }

    private func pollSilence() {
        // Held while paused; the silence clock starts over on resume (`resumeRecording`).
        guard RecordingPauseRules.checksRun(paused: recordingPaused) else {
            if silenceWarning != nil { silenceWarning = nil }
            return
        }
        guard var watch = silenceWatch else { return }
        let mic = SilenceWatch.decibels(fromPeak: audio.micPeak.take())
        let system = SilenceWatch.decibels(fromPeak: audio.systemPeak.take())
        // No system track (Room audio, or system capture degraded): the mic alone decides.
        let event = watch.feed(at: Date(), systemDB: audio.systemAudioActive ? system : nil, micDB: mic)
        silenceWatch = watch
        switch event {
        case .warn:
            let title = activeMeetingTitle ?? "Meeting"
            let body = String(localized: "\(title) has been silent for 3 minutes. Check that the meeting has started and your audio devices are right.")
            silenceWarning = body
            guard let id = activeMeetingId else { return }
            LiveAlertDelivery.postToNotificationCenter(.init(
                id: "silence-warning-\(id)", title: String(localized: "Whimbrel isn't hearing anything"), body: body,
                deepLink: DeepLink.meetingURL(id: id, atCs: 0)))
        case .clear:
            silenceWarning = nil
        case nil:
            break
        }
    }

    // MARK: Recording pause

    /// Pause or Resume, for the bar, the floating window, the menu and the shortcut.
    func toggleRecordingPause() {
        if recordingPaused { resumeRecording() } else { pauseRecording() }
    }

    /// Whether Pause is offered now: a meeting is recording, not stopping or starting.
    var canPauseRecording: Bool {
        activeMeetingId != nil && !isStartingMeeting && recordingPause?.state == .recording && processingMeetingId != activeMeetingId
    }

    func pauseRecording() {
        guard canPauseRecording, var model = recordingPause else { return }
        let now = Date()
        guard model.apply(.pause, now: now) == .stopCapture else { return }
        recordingPause = model
        refreshMenuBarElapsed()
        audio.pauseRecording()
        meetingSnapshotService?.stop()
        meetingEndDetector.setHeld(true)
        silenceWarning = nil
        silenceWatch = SilenceWatch()
        // An hourly prompt that was counting down is answered by the pause: it asks again in the hour, in its paused words.
        if activeCheckIn?.promptShownAt != nil {
            activeCheckIn?.keepRecording(now: now)
            recordingCheckInPanel.hide()
        }
        if stillInMeeting?.promptShownAt != nil { answerStillInMeeting(keep: true) }
        storePausedSpans()
    }

    func resumeRecording() {
        guard recordingPaused, !isResumingRecording else { return }
        isResumingRecording = true
        Task { @MainActor in
            let outcome = await audio.resumeRecording()
            isResumingRecording = false
            guard var model = recordingPause, model.isPaused else { return }
            let now = Date()
            switch outcome {
            case .notPaused:
                return
            case .resumed:
                model.apply(.resume, now: now)
                recordingPause = model
                refreshMenuBarElapsed()
                recordingProblem = nil
                if snapshotSettings.enabled { meetingSnapshotService?.start() }
                restartSilenceClocks(at: now)
            case .failed(let reason):
                model.apply(.resumeFailed, now: now)
                recordingPause = model
                refreshMenuBarElapsed()
                recordingProblem = reason
                if snapshotSettings.enabled { meetingSnapshotService?.start() }
                restartSilenceClocks(at: now)
            }
            storePausedSpans()
        }
    }

    @Published private(set) var isResumingRecording = false

    /// After a resume the held checks start from now: the silence meter and warning, the end detector's silence
    /// rule, "Still in a meeting?" and the hourly check-in.
    private func restartSilenceClocks(at now: Date) {
        meetingEndDetector.setHeld(false)
        silenceWatch = SilenceWatch()
        silenceWarning = nil
        _ = audio.micPeak.take(); _ = audio.systemPeak.take()
        if stillInMeeting != nil { stillInMeeting = (promptShownAt: nil, keptAt: now, polledAt: now) }
        activeCheckIn?.keepRecording(now: now)
        recordingCheckInPanel.hide()
    }

    /// The paused stretches are stored beside the recording's audio so the transcript can leave out text from them.
    private func storePausedSpans(closingAt now: Date? = nil) {
        guard let model = recordingPause, let path = audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path else { return }
        RecordingPausedSpans.write(now.map { model.spans(closingAt: $0) } ?? model.spans, forAudioPath: path)
    }

    /// Stop, quit, update and delete everything from a paused or recording meeting: the pause is closed and its
    /// spans kept. Safe when nothing is paused.
    private func finishRecordingPause(audioPath: String?) {
        guard var model = recordingPause else { return }
        let now = Date()
        model.apply(.stop, now: now)
        if let audioPath, !model.spans.isEmpty { RecordingPausedSpans.write(model.spans, forAudioPath: audioPath) }
        recordingPause = nil
        recordingProblem = nil
        isResumingRecording = false
        meetingEndDetector.setHeld(false)
        audio.stopLevelSampling()
        meetingBar.hide()
        liveMarks = []
    }

    /// Called when a meeting's row goes live: the pause model and the level sampling start.
    private func recordingDidStart() {
        guard recordingPause == nil else { return }
        let start = audio.recordingStartedAt ?? Date()
        recordingPause = RecordingPauseModel(startedAt: start)
        recordingProblem = nil
        liveMarks = []
        liveNotesLastLine = ""
        audio.startLevelSampling()
        meetingBar.show()
    }

    /// Mark this moment: stores the time on the meeting-absolute clock (the one transcript seek and alerts use, which
    /// includes paused time, not the recorded time on screen) and, if a notes line is being written, that line.
    func markMoment() {
        guard let model = recordingPause, model.state != .stopped, let id = activeMeetingId, let store = coreStore else { return }
        let now = Date()
        let clockCs = Int64(model.clockSeconds(now: now) * 100)
        let line = liveNotesLastLine.trimmingCharacters(in: .whitespacesAndNewlines)
        let label: String? = line.isEmpty ? nil : String(line.prefix(200))
        let createdMs = Int64(now.timeIntervalSince1970 * 1000)
        CoreMemoryStore.accessQueue.async { [weak self] in
            let offset = LiveQuestionWatcher.partOffsetCs(store.meetingParts(meetingId: id) ?? [])
            guard store.addMeetingMarker(meetingId: id, atCs: offset + clockCs, label: label, createdUnixMs: createdMs) != nil else { return }
            let all = store.meetingMarkers(meetingId: id) ?? []
            DispatchQueue.main.async { if self?.activeMeetingId == id { self?.liveMarks = all } }
        }
    }

    func removeMarker(_ markerId: Int64) {
        guard let store = coreStore else { return }
        liveMarks.removeAll { $0.id == markerId }
        CoreMemoryStore.accessQueue.async { store.deleteMeetingMarker(id: markerId) }
    }

    /// The hourly check-in while paused: its own words, Resume and Stop, and it never ends the recording.
    private func pollCheckInWhilePaused() {
        guard var checkIn = activeCheckIn else { return }
        let action = checkIn.poll(now: Date())
        activeCheckIn = checkIn
        switch action {
        case .none:
            break
        case .showPrompt:
            logCheckIn("prompt-shown", reason: "hourly-paused")
            recordingCheckInPanel.showPaused(
                onResume: { [weak self] in self?.resumeRecording() },
                onStop: { [weak self] in
                    self?.logCheckIn("stop", reason: "hourly-paused-answer")
                    self?.endActiveMeetingIfNeeded(reason: .checkInStop)
                })
            postRecordingNotice(String(localized: "This recording is still paused."))
        case .stop:
            // The countdown ran out. A pause is never ended by the app: the panel stays, and it asks again in an hour.
            if RecordingPauseRules.checkInMayEnd(paused: true) {
                logCheckIn("stop", reason: "hourly-timeout")
                endActiveMeetingIfNeeded(reason: .checkInTimeout)
            } else {
                logCheckIn("keep", reason: "hourly-paused-no-answer")
                activeCheckIn?.keepRecording(now: Date())
            }
        }
    }

    private func pollCheckIn() {
        pollSilence()
        if recordingPaused { return pollCheckInWhilePaused() }
        // Both due: "Still in a meeting?" shows and the hourly check-in waits (it is time-based,
        // so it only defers). An hourly prompt already showing goes first.
        if activeCheckIn?.promptShownAt == nil, pollStillInMeeting() { return }
        guard var checkIn = activeCheckIn else { return }
        let action = checkIn.poll(now: Date())
        activeCheckIn = checkIn
        switch action {
        case .none:
            break
        case .showPrompt(let deadline):
            logCheckIn("prompt-shown", reason: "hourly")
            recordingCheckInPanel.show(
                deadline: deadline,
                onKeep: { [weak self] in
                    self?.logCheckIn("keep", reason: "hourly-answer")
                    self?.activeCheckIn?.keepRecording(now: Date())
                },
                onStop: { [weak self] in
                    self?.logCheckIn("stop", reason: "hourly-answer")
                    self?.endActiveMeetingIfNeeded(reason: .checkInStop)
                }
            )
            postRecordingNotice(StatusMenuCopy.checkInWarning)
        case .stop:
            // No answer. `.checkInTimeout` ends with the auto-trim (`EndReason.endsWithAutoTrim`).
            logCheckIn("stop", reason: "hourly-timeout")
            recordingCheckInPanel.hide()
            endActiveMeetingIfNeeded(reason: .checkInTimeout)
        }
    }

    /// True while its prompt shows or it stopped the recording.
    private func pollStillInMeeting() -> Bool {
        guard let watch = stillInMeeting, let startedAt = activeMeetingStartedAt, activeMeetingId != nil else { return false }
        let now = Date()
        // A prompt whose answer window ran out while the Mac slept was never seen: ask again.
        let shown = StillInMeeting.promptShownAt(now: now, lastPollAt: watch.polledAt, promptShownAt: watch.promptShownAt)
        stillInMeeting?.polledAt = now
        if let shown, shown != watch.promptShownAt {
            stillInMeeting?.promptShownAt = shown
            logCheckIn("prompt-shown", reason: "quiet-after-sleep")
            showStillInMeetingPrompt(now: now)
        }
        // Late (backlogged) live lines count as speech when they arrive; off live, nothing does.
        let arrived = liveTranscript.status == .listening ? liveTranscript.lastSpeechArrivedAt : nil
        let action = StillInMeeting.state(now: now, recordingStartedAt: startedAt, lastSpeechAt: lastSpeechAt(startedAt: startedAt),
                                          speechArrivedAt: arrived, promptShownAt: shown, keptAt: watch.keptAt)
        let quiet = StillInMeeting.quietSince(recordingStartedAt: startedAt, lastSpeechAt: lastSpeechAt(startedAt: startedAt),
                                              speechArrivedAt: arrived, keptAt: watch.keptAt)
        if quiet != loggedQuietSince {
            let reason = loggedQuietSince == nil ? "recording-start" : "speech-or-keep"
            loggedQuietSince = quiet
            logCheckIn("quiet-clock-reset", reason: reason, quietSince: quiet)
        }
        switch action {
        case .none:
            if shown != nil {   // someone spoke while it asked
                logCheckIn("cancel", reason: "speech-while-asked", quietSince: quiet)
                stillInMeeting?.promptShownAt = nil
                recordingCheckInPanel.hide()
                removeStillInMeetingNotice()
            }
            return false
        case .prompt:
            guard shown == nil else { return true }
            stillInMeeting?.promptShownAt = now
            logCheckIn("prompt-shown", reason: "quiet", quietSince: quiet)
            showStillInMeetingPrompt(now: now)
            return true
        case .stop:
            logCheckIn("stop", reason: "quiet-timeout", quietSince: quiet)
            stopQuietRecording(reason: .checkInTimeout)
            return true
        }
    }

    private func showStillInMeetingPrompt(now: Date) {
        recordingCheckInPanel.show(
            deadline: now.addingTimeInterval(Double(StillInMeeting.answerSeconds)), stillInMeeting: true,
            onKeep: { [weak self] in self?.answerStillInMeeting(keep: true) },
            onStop: { [weak self] in self?.answerStillInMeeting(keep: false) })
        let content = UNMutableNotificationContent()
        content.title = String(localized: "Still in a meeting?")
        content.body = String(localized: "No one has spoken for 15 minutes.")
        content.sound = .default
        content.categoryIdentifier = StillInMeeting.notificationCategory
        UNUserNotificationCenter.current().add(UNNotificationRequest(identifier: Self.stillInMeetingNoticeId, content: content, trigger: nil))
    }

    private func lastSpeechAt(startedAt: Date) -> Date? {
        StillInMeeting.lastSpeechAt(recordingStartedAt: startedAt, liveListening: liveTranscript.status == .listening,
                                    liveSegments: liveTranscript.segments, lastNonSilentAt: audio.lastNonSilentAt)
    }

    /// The panel's or the notification's button. Only while its prompt shows, so a stale
    /// notification can't touch the hourly prompt or a later recording.
    private func answerStillInMeeting(keep: Bool) {
        guard stillInMeeting?.promptShownAt != nil else { return }
        if keep {
            logCheckIn("keep", reason: "quiet-answer")
            stillInMeeting?.promptShownAt = nil
            stillInMeeting?.keptAt = Date()   // re-arms only this timer
            recordingCheckInPanel.hide()
            removeStillInMeetingNotice()
        } else {
            logCheckIn("stop", reason: "quiet-answer")
            stopQuietRecording(reason: .checkInStop)
        }
    }

    /// One `check-in` log line with the state a "why did it run so long?" report needs.
    /// Counts and times only, never transcript text (`CheckInLog`).
    private func logCheckIn(_ event: String, reason: String, quietSince: Date? = nil) {
        let started = activeMeetingStartedAt
        let speech = started.flatMap { lastSpeechAt(startedAt: $0) }
        var quiet = quietSince
        if quiet == nil, let started {
            quiet = StillInMeeting.quietSince(recordingStartedAt: started, lastSpeechAt: speech,
                                              speechArrivedAt: liveTranscript.status == .listening ? liveTranscript.lastSpeechArrivedAt : nil,
                                              keptAt: stillInMeeting?.keptAt)
        }
        CheckInLog.record(event: event, reason: reason, lastSpeechAt: speech, quietSince: quiet,
                          liveStatus: liveTranscript.status.logName, engine: liveTranscript.engineName)
    }

    /// Stops untrimmed; the transcription queue trims it once the full transcript is stored.
    private func stopQuietRecording(reason: MeetingEndDetector.EndReason) {
        guard activeMeetingId != nil else { return }
        endMeeting(reason: reason, autoTrim: true)   // stopCheckIn hides the panel and notice
    }

    private static let stillInMeetingNoticeId = "still-in-meeting"

    private func removeStillInMeetingNotice() {
        UNUserNotificationCenter.current().removeDeliveredNotifications(withIdentifiers: [Self.stillInMeetingNoticeId])
    }

    /// Snapshots go to `<media>/Snapshots`, falling back to the data folder when the media folder
    /// is missing (`SnapshotStorage` only uses a root whose parent exists). The default
    /// `~/Pictures/Whimbrel` is created here so first use doesn't fall back; a chosen folder
    /// is never created, since it may be an unmounted drive.
    private func makeSnapshotStorage() -> SnapshotStorage {
        if mediaSettings.folderPath == nil {
            try? FileManager.default.createDirectory(at: mediaSettings.folderURL, withIntermediateDirectories: true)
        }
        return SnapshotStorage(root: mediaSettings.snapshotsURL,
                               fallbackRoot: SpikePaths.root.appendingPathComponent("Snapshots"))
    }

    /// Calendar, detected and manual meetings alike; a nil `appBundleID` makes the source pick
    /// the meeting window per tick (`WindowFrameSource.resolveTarget`). Stopped in `endMeeting`.
    private func startMeetingSnapshots(meetingId: Int64, start: Date, title: String, appBundleID: String?,
                                       provider: MeetingProvider?, existingFolder: URL? = nil,
                                       browserWindowProvider: @escaping () -> AXUIElement?) {
        guard let store = coreStore else { return }
        meetingSnapshotService?.stop()
        meetingSnapshotService = MeetingSnapshotService(
            meetingId: meetingId, meetingStart: start, meetingTitle: title,
            source: WindowFrameSource(appBundleID: appBundleID, provider: provider,
                                      browserWindowProvider: browserWindowProvider),
            storage: makeSnapshotStorage(),
            store: store, existingFolder: existingFolder
        )
        if snapshotSettings.enabled { meetingSnapshotService?.start() }
    }

    /// FR-MTG-14: ends the active meeting -- audio + completion/transcription only,
    /// independent of activity capture (never touches `activityCaptureEnabled`/
    /// `screenText`).
    /// `autoTrim` ("Still in a meeting?"): the transcription job trims the meeting back to its
    /// last stored speech once the full transcript is stored, before naming and the summary.
    /// `discardAudio` (#1303, Away Mode's notice wasn't posted): no transcription, naming or summary, the row is
    /// completed with no audio, its audio files are deleted at once, and nothing can continue into the meeting.
    private func endMeeting(reason: MeetingEndDetector.EndReason?, autoTrim: Bool = false, discardAudio: Bool = false) {
        captureGeneration += 1
        // A paused meeting stops cleanly without resuming first: close the pause, keep its span for the transcript.
        let pausedAudioPath = audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path
        finishRecordingPause(audioPath: pausedAudioPath)
        audio.stop()
        meetingEndDetector.stop()
        stopCheckIn()
        participantCountEstimator?.stop()
        participantCountEstimator = nil
        meetingSnapshotService?.stop()
        meetingSnapshotService = nil
        if let bundleID = activeMeetingBundleID {
            meetingHeuristicDetector.meetingEnded(bundleID: bundleID)
        }
        activeMeetingBundleID = nil
        if let event = activeCalendarEvent {
            meetingTrigger.meetingEnded(eventId: event.id, reason: reason)
            if let id = activeMeetingId, !discardAudio {
                lastEndedCalendarMeeting = .init(meetingId: id, event: event, endedAt: Date())
            }
        }
        activeCalendarEvent = nil
        activeCallLink = nil
        meetingAlertPanel.hideKeepTogether()
        let partIndex = activePartIndex
        let continued = activeMeetingIsContinued
        activePartIndex = nil
        activeMeetingIsContinued = false
        if let id = activeMeetingId {
            NotificationCenter.default.post(name: ActiveNoteAutosaveController.flushRequest, object: nil)
            let endMs = Int64(Date().timeIntervalSince1970 * 1000)
            let recordedAudio = [audio.systemAudioFileURL, audio.micAudioFileURL].compactMap { $0 }
            let audioPath = discardAudio ? nil : (audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path)
            let notes = meetingNotes
            if discardAudio {
                for url in recordedAudio where FileManager.default.fileExists(atPath: url.path) {
                    RecordingPausedSpans.remove(forAudioPath: url.path)
                    do { try FileManager.default.removeItem(at: url) } catch {
                        Self.awayDiscardLog.error("meeting \(id, privacy: .public): couldn't delete unannounced audio: \(error.localizedDescription, privacy: .public)")
                    }
                }
            } else {
                lastEndedMeetingNotes = (id, notes)
            }
            activeMeetingId = nil
            activeMeetingStartedAt = nil
            activeMeetingTitle = nil
            meetingNotes = ""
            if let store = coreStore {
                CoreMemoryStore.accessQueue.async {
                    MeetingContinuation.completeRecording(store: store, meetingId: id, partIndex: partIndex, continued: continued,
                                                          endUnixMs: endMs, audioPath: audioPath)
                }
            }
            if discardAudio { return }
            switch MeetingContinuation.partEnding(partIndex: partIndex, continued: continued, hasAudio: audioPath != nil) {
            case .transcribe(let index) where id == awayNoticePendingMeetingId:
                // Ended (the host ended it, a stop) while Away Mode's notice was still being posted: held until the
                // notice is posted, or deleted unheard (#1303).
                heldAwayTranscription = HeldTranscription(meetingId: id, partIndex: index, audioPath: audioPath, recordedAudio: recordedAudio, notes: notes, autoTrim: autoTrim)
            case .transcribe(let index):
                transcribePart(meetingId: id, partIndex: index, audioPath: audioPath, notes: notes, autoTrim: autoTrim)
            case .nothing:
                break
            case .unknownContinuedPart:
                MeetingContinuation.log.error("meeting \(id): ended a continued recording with no part index; not transcribed (Transcribe again can)")
            }
        }
    }

    private var callWaitTimer: Timer?

    /// Quit mid-recording (spec §6): stop the audio and complete the meeting and its part
    /// with the audio path, waiting (up to 5 s) since the process exits before an async block
    /// runs. No transcription here; the id is marked so the next launch transcribes it.
    private func endMeetingForQuit() {
        // A transcription cut short by the quit is picked up at launch too.
        var marks = Set(transcriptionQueue?.pendingMeetingIds ?? [])
        if let processingMeetingId { marks.insert(processingMeetingId) }
        let active = activeMeetingId
        var audioPath: String?
        if active != nil {
            captureGeneration += 1
            finishRecordingPause(audioPath: audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path)
            audio.stop()
            meetingEndDetector.stop()
            stopCheckIn()
            meetingSnapshotService?.stop()
            audioPath = audio.systemAudioFileURL?.path ?? audio.micAudioFileURL?.path
            if audioPath != nil, let active { marks.insert(active) }
        }
        // Marked first: if the process dies mid-write, the row stays `.recording` and the
        // launch re-link handles it; launch ignores a mark whose meeting isn't completed.
        if !marks.isEmpty {
            let pending = UserDefaults.standard.array(forKey: Self.pendingLaunchTranscriptionKey) as? [Int64] ?? []
            UserDefaults.standard.set(Array(marks.union(pending)), forKey: Self.pendingLaunchTranscriptionKey)
        }
        guard let id = active else { return }
        let partIndex = activePartIndex
        let continued = activeMeetingIsContinued
        let notes = meetingNotes
        NotificationCenter.default.post(name: ActiveNoteAutosaveController.flushRequest, object: nil)
        activeMeetingId = nil
        activeMeetingStartedAt = nil
        guard let store = coreStore else { return }
        // Bounded: a long job ahead on accessQueue must not hang the quit. On timeout the
        // row stays `.recording` and the launch re-link recovers it.
        let done = DispatchSemaphore(value: 0)
        CoreMemoryStore.accessQueue.async {
            // Typed notes are in the draft (flushed above, so queued ahead of this) and `notes` holds what a
            // continued meeting carried: both are stored, for the launch transcription and a meeting with no audio.
            let all = MeetingTranscriptionQueue.notesWithLiveDraft(store: store, meetingId: id, notes: notes)
            if !all.isEmpty { store.setMeetingNotes(meetingId: id, notes: all) }
            MeetingContinuation.completeRecording(store: store, meetingId: id, partIndex: partIndex, continued: continued,
                                                  endUnixMs: Int64(Date().timeIntervalSince1970 * 1000), audioPath: audioPath)
            done.signal()
        }
        if done.wait(timeout: .now() + 5) == .timedOut {
            MeetingContinuation.log.error("meeting \(id): quit before its row was completed (accessQueue busy); launch re-links it")
        }
    }

    /// Away Mode takes an eligible prompt instead of the alert panel and joins at the
    /// meeting's start (the prompt fires `leadMinutes` early). The prompt stays pending
    /// meanwhile. If the user turns out to be present (in the call during the lead window,
    /// or at the start) or Away Mode is off by then, the prompt goes back to the panel.
    private func scheduleAwayRun(for meeting: QualifyingMeeting) {
        Task { @MainActor [weak self] in
            while case let wait = meeting.startDate.timeIntervalSinceNow, wait > 0 {
                try? await Task.sleep(nanoseconds: UInt64(min(5, wait) * 1_000_000_000))
                guard let self else { return }
                if self.awayCoordinator.userIsPresent { break }
            }
            guard let self else { return }
            var result = AwayRunResult.stoodAside
            if !self.awayCoordinator.userIsPresent { result = await self.awayCoordinator.run(for: meeting) }
            guard self.meetingTrigger.pendingPrompt?.id == meeting.id else { return }
            if result.goesToPrompt {
                self.promptNormally(meeting)
            } else if result == .notHandled, self.awayCoordinator.owns(meeting.id) {
                // A repeat run for the meeting already in its grace or join: that run decides the prompt.
                return
            } else {
                self.meetingTrigger.dismissPrompt()
            }
        }
    }

    private func showMeetingAlert(for prompt: QualifyingMeeting, autoStart: Bool) {
        meetingAlertPanel.onOpenPrep = { [weak self] key in self?.showPrepBrief(key: key) }
        meetingAlertPanel.onToggleAwaySkip = { [weak self] meeting in self?.toggleAwaySkip(for: meeting) ?? false }
        defer {
            meetingAlertPanel.setAwaySkip(awaySkipResolver(inAlert: true)(prompt), forMeetingId: prompt.id)
            lookUpAlertPrep(for: prompt)
        }
        meetingAlertPanel.show(
            for: prompt,
            autoStart: autoStart,
            onAccept: {
                Task { @MainActor in self.meetingTrigger.acceptPrompt() }
            },
            onAcceptAndOpenTimeline: {
                Task { @MainActor in
                    self.meetingTrigger.acceptPrompt()
                    self.openTimeline?()
                }
            },
            onDismiss: {
                Task { @MainActor in self.meetingTrigger.dismissPrompt() }
            }
        )
    }

    /// Offers "Open brief" on the meeting-start pop-up when the meeting has a readable brief.
    private func lookUpAlertPrep(for meeting: QualifyingMeeting) {
        guard let coreStore else { return }
        nonisolated(unsafe) let store = coreStore
        let key = TodayLogic.prepKey(eventId: meeting.id, start: meeting.startDate)
        let meetingId = meeting.id
        CoreMemoryStore.accessQueue.async {
            let found = store.meetingPrep(key: key)?.brief != nil
            DispatchQueue.main.async { [weak self] in
                self?.meetingAlertPanel.setPrep(key: found ? key : nil, forMeetingId: meetingId)
            }
        }
    }

    /// A completed meeting with a part whose recording is still on disk but has no
    /// transcript, e.g. one whose transcription was cut short by the app quitting.
    /// Checked off main (`TranscribeAgainAvailability`); false until that check lands.
    func canTranscribeAgain(_ meeting: CoreMeeting) -> Bool {
        transcribeAgainAvailability?.canTranscribeAgain(meeting) ?? false
    }

    /// The last transcription of this meeting threw; the recording is still there.
    func transcriptionFailed(_ meeting: CoreMeeting) -> Bool {
        transcribeAgainAvailability?.failedIds.contains(meeting.id) ?? false
    }

    /// The last transcription ran and found no words.
    func noSpeechDetected(_ meeting: CoreMeeting) -> Bool {
        transcribeAgainAvailability?.noSpeechIds.contains(meeting.id) ?? false
    }

    /// Views read it through `canTranscribeAgain`; its changes re-render AppState's observers.
    private lazy var transcribeAgainAvailability: TranscribeAgainAvailability? = coreStore.map { store in
        let availability = TranscribeAgainAvailability(store: store)
        availability.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }.store(in: &cancellables)
        return availability
    }

    /// Re-transcribes every part with audio on disk; each part's segments are replaced.
    func transcribeAgain(_ meeting: CoreMeeting) {
        guard processingMeetingId == nil, canTranscribeAgain(meeting), let transcriptionQueue,
              mediaRetention.workingMeetingId != meeting.id else { return }  // its audio may be mid-move
        markProcessing(meeting.id)
        transcriptionQueue.transcribeAgain(meetingId: meeting.id, notes: meeting.notes ?? "")
    }

    /// Transcribes every part again in `language` (a whisper code; nil detects) and stores it.
    /// The caller has checked that a part's audio is on disk (`MeetingOptionsMenu`).
    func transcribeAgain(_ meeting: CoreMeeting, language: String?) {
        guard processingMeetingId == nil, meeting.status == .completed, let transcriptionQueue,
              mediaRetention.workingMeetingId != meeting.id else { return }
        markProcessing(meeting.id)
        transcriptionQueue.transcribeAgain(meetingId: meeting.id, notes: meeting.notes ?? "", language: .some(language))
    }

    /// FR-MTG-5: queues one part's transcription (`MeetingTranscriptionQueue`, one part at
    /// a time, in order); the last part to land summarizes the whole meeting.
    private func transcribePart(meetingId: Int64, partIndex: Int64, audioPath: String?, notes: String, autoTrim: Bool = false) {
        guard let transcriptionQueue else {
            // No queue means no store, so there is nothing to recover this launch. Marking the
            // meeting lets the next launch's reconcile pick it up (it checks for audio and status).
            Logger(subsystem: "com.mpointer.kestrel", category: "transcription-queue")
                .error("meeting \(meetingId) part \(partIndex): no transcription queue; marked for the next launch")
            let pending = UserDefaults.standard.array(forKey: Self.pendingLaunchTranscriptionKey) as? [Int64] ?? []
            UserDefaults.standard.set(Array(Set(pending).union([meetingId])), forKey: Self.pendingLaunchTranscriptionKey)
            return
        }
        if audioPath != nil { markProcessing(meetingId) }
        transcriptionQueue.enqueue(.init(meetingId: meetingId, partIndex: partIndex, audioPath: audioPath, notes: notes, autoTrim: autoTrim))
    }

    /// "Keep media" switch: exempts this device's own copy of the meeting from the
    /// retention media steps. `onFailure` runs on main when nothing was written.
    func setKeepMedia(_ meeting: CoreMeeting, keep: Bool, onFailure: @escaping () -> Void = {}) {
        guard let store = coreStore, let id = meeting.ownCopyId(deviceId: deviceId) else { return onFailure() }
        CoreMemoryStore.accessQueue.async {
            let ok = store.setKeepMedia(meetingId: id, keep: keep)
            DispatchQueue.main.async {
                if ok { MeetingLifecycle.postMeetingsChanged([id, meeting.id]) } else { onFailure() }
            }
        }
    }

    /// The new meeting from a split waits here until the original's summary finishes.
    private var pendingSplitSummary: Int64?

    /// "Split into separate meetings": the last part becomes its own meeting; both are
    /// summarized again, one after the other.
    func splitLastPart(of meeting: CoreMeeting, onSnapshotMoveFailed: @escaping () -> Void = {}) {
        guard processingMeetingId == nil, let store = coreStore, let transcriptionQueue else { return }
        markProcessing(meeting.id)
        processingStage = "Splitting…"
        let storage = makeSnapshotStorage()
        MeetingLifecycle.splitLastPart(store: store, meetingId: meeting.id, makeFolder: { try storage.makeMeetingFolder(start: $0, title: $1) }) { [weak self] outcome in
            guard let self else { return }
            guard let outcome else { self.clearProcessingState(for: meeting.id); return }
            if outcome.snapshotMoveFailed { onSnapshotMoveFailed() }
            self.pendingSplitSummary = outcome.newMeetingId
            transcriptionQueue.summarizeExisting(meetingId: meeting.id, notes: meeting.notes ?? "")
        }
    }

    /// "Merge with previous meeting": `ownId` (this device's copy) joins `previousId` as its
    /// next parts, then the merged meeting is transcribed and summarized again.
    func mergeWithPrevious(ownId: Int64, into previousId: Int64) {
        guard processingMeetingId == nil, let store = coreStore, let transcriptionQueue,
              ![ownId, previousId].contains(mediaRetention.workingMeetingId) else { return }
        markProcessing(previousId)
        processingStage = "Merging…"
        let storage = makeSnapshotStorage()
        MediaMover.queue.async {
            let notes: String? = CoreMemoryStore.accessQueue.sync {
                guard MeetingSplit.merge(store: store, into: previousId, from: ownId,
                                         makeFolder: { try storage.makeMeetingFolder(start: $0, title: $1) }) else { return nil }
                return store.getMeeting(id: previousId)?.notes ?? ""
            }
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                MeetingLifecycle.postMeetingsChanged([previousId, ownId])
                guard let notes else {
                    MeetingSplit.log.error("meeting \(ownId): merge into \(previousId) failed; left as is")
                    self.clearProcessingState(for: previousId)
                    return
                }
                transcriptionQueue.transcribeAgain(meetingId: previousId, notes: notes)
            }
        }
    }

    /// "Trim recording": keeps the first `keepMs` (transcript clock) of a meeting this Mac
    /// recorded. Core trims the rows and syncs the trim; then the spanning part's audio is cut,
    /// the removed parts' and snapshots' files go, and the summary is regenerated as the
    /// Regenerate action does it, with the routing defaults.
    /// `onFailure` runs on main when the store couldn't trim, `onNothingToTrim` when it had
    /// nothing to cut (`keepMs` not inside the meeting, or the meeting changed meanwhile).
    func trimMeeting(_ meeting: CoreMeeting, keepMs: Int64, onFailure: @escaping () -> Void = {},
                     onNothingToTrim: @escaping () -> Void = {}) {
        let id = meeting.id
        guard processingMeetingId == nil, meeting.deviceId == deviceId, let store = coreStore,
              mediaRetention.workingMeetingId != id else { return }
        markProcessing(id)
        processingStage = "Trimming…"
        CoreMemoryStore.accessQueue.async { [weak self] in
            let trim: AudioTrimmer.CoreTrim?
            do { trim = try AudioTrimmer.trimStored(store: store, meetingId: id, keepMs: keepMs) } catch {
                DispatchQueue.main.async { onFailure(); self?.clearProcessingState(for: id) }
                return
            }
            let hasTranscript = trim != nil
                && !(store.meetingTranscriptText(meetingId: id) ?? "").trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            Task { @MainActor in
                if let trim { await trim.applyToFiles() } else { onNothingToTrim() }
                guard let self else { return }
                MeetingLifecycle.postMeetingsChanged([id])
                guard hasTranscript else { return self.clearProcessingState(for: id) }
                self.processingStage = "Summarizing…"
                self.regenerateMeetingSummary(
                    meetingId: id, notes: meeting.notes ?? "", transcript: "",
                    ollamaModel: self.routing.ollamaDefaultModel,
                    routing: self.routing.routingConfig(preferredProvider: self.routing.preferredProvider,
                                                        preferredModel: self.routing.preferredModel),
                    customInstructions: self.promptLibrary.instructions[.meetingSummary] ?? ""
                ) { [weak self] _ in self?.clearProcessingState(for: id) }
            }
        }
    }

    private func markProcessing(_ meetingId: Int64) {
        guard processingMeetingId == nil else { return }
        processingMeetingId = meetingId
        processingStage = "Transcribing…"
    }

    /// The most summaries one import starts, newest first, so a long history can't run up a bill.
    static let importSummaryLimit = 25

    /// Imports off the main thread, then summarizes the newest new meetings.
    func runImport(_ work: @escaping (CoreMemoryStore) -> CoreImportOutcome?, done: @escaping (CoreImportOutcome?) -> Void) {
        guard let coreStore else { return done(nil) }
        CoreMemoryStore.accessQueue.async { [weak self] in
            let outcome = work(coreStore)
            // The job writes its notes back, so it carries what the import stored.
            let jobs = (outcome?.meetingIds.prefix(Self.importSummaryLimit) ?? []).map {
                MeetingTranscriptionQueue.Job(meetingId: $0, partIndex: 1, audioPath: nil, notes: coreStore.getMeeting(id: $0)?.notes ?? "")
            }
            DispatchQueue.main.async {
                jobs.forEach { self?.transcriptionQueue?.enqueue($0) }
                done(outcome)
            }
        }
    }

    /// Summaries run on the slow lane with the routing defaults read on main at that moment.
    private lazy var transcriptionQueue: MeetingTranscriptionQueue? = coreStore.map { store in
        MeetingTranscriptionQueue(
            store: store,
            summarize: { [weak self] meetingId, notes, transcript in
                DispatchQueue.main.async { [weak self] in
                    guard let self else { return }
                    self.transcribeAgainAvailability?.refresh(meetingId)
                    self.processingMeetingId = meetingId
                    self.processingStage = "Summarizing…"
                    self.queueSummaryRuns[meetingId, default: 0] += 1
                    let ollamaModel = self.routing.ollamaDefaultModel
                    let routingConfig = self.routing.routingConfig(preferredProvider: self.routing.preferredProvider, preferredModel: self.routing.preferredModel)
                    let instructions = self.promptLibrary.instructions[.meetingSummary] ?? ""
                    let slow = self.slowStore
                    let gateToken = UserModelGate.shared.enter()
                    CoreMemoryStore.slowLaneQueue.async { [weak self] in
                        defer { UserModelGate.shared.leave(gateToken) }
                        let slides = slow?.meetingSlidesText(meetingId: meetingId) ?? ""
                        let outcome = slow?.summarizeMeeting(meetingId: meetingId, notes: notes, transcript: transcript, slides: slides, model: ollamaModel, routing: routingConfig.withTypesafeKey(self?.freshTitleCheckKey()), customInstructions: instructions, wantSources: true)
                        DispatchQueue.main.async {
                            guard let self else { return }
                            if let runs = self.queueSummaryRuns[meetingId], runs > 1 {
                                self.queueSummaryRuns[meetingId] = runs - 1
                            } else {
                                self.queueSummaryRuns[meetingId] = nil
                            }
                            self.recordSummaryOutcome(outcome, meetingId: meetingId)
                            self.clearProcessingState(for: meetingId)
                        }
                    }
                }
            },
            // The summary's model and routing. A failure names nobody and the summary still runs.
            nameSpeakers: { [weak self] meetingId, voices in
                typealias Naming = (store: CoreMemoryStore, model: String, routing: CoreRoutingConfig, remember: Bool)
                let naming = DispatchQueue.main.sync { () -> Naming? in
                    guard let self, let slow = self.slowStore else { return nil }
                    let routing = self.routing.routingConfig(preferredProvider: self.routing.preferredProvider, preferredModel: self.routing.preferredModel)
                    return (slow, self.routing.ollamaDefaultModel, routing, self.speakerNamesSettings.rememberVoices)
                }
                guard let naming else { return }
                let gateToken = UserModelGate.shared.enter()
                defer { UserModelGate.shared.leave(gateToken) }
                let named = CoreMemoryStore.slowLaneQueue.sync {
                    naming.store.assignMeetingSpeakers(meetingId: meetingId, voices: voices, model: naming.model, routing: naming.routing, remember: naming.remember)
                }
                if named == nil {
                    Logger(subsystem: "com.mpointer.kestrel", category: "transcription-queue").error("meeting \(meetingId): speakers not named")
                }
            },
            // "Still in a meeting?": the rows, then the files, before naming and the summary.
            trim: { meetingId, keepMs in
                let trim = CoreMemoryStore.accessQueue.sync { try? AudioTrimmer.trimStored(store: store, meetingId: meetingId, keepMs: keepMs) }
                guard let trim = trim ?? nil else { return }
                let done = DispatchSemaphore(value: 0)
                Task.detached { await trim.applyToFiles(); done.signal() }
                done.wait()
                DispatchQueue.main.async { MeetingLifecycle.postMeetingsChanged([meetingId]) }
            },
            onStage: { [weak self] meetingId, stage in
                guard let self else { return }
                if let stage {
                    self.processingMeetingId = meetingId
                    self.processingStage = stage
                } else {
                    self.clearProcessingState(for: meetingId)
                    self.transcribeAgainAvailability?.refresh(meetingId)
                }
            },
            onFailure: { [weak self] meetingId in self?.transcribeAgainAvailability?.markFailed(meetingId) },
            modelsDownloading: { [weak self] in
                DispatchQueue.main.sync {
                    if case .downloading = self?.modelBootstrap.phase { return true }
                    return false
                }
            }
        )
    }

    /// Turns Reply Priorities on or off. Turning it on queues scoring for the threads
    /// already waiting on the user.
    func setReplyPriorityEnabled(_ on: Bool) {
        replyPriority.enabled = on
        guard on, let store = coreStore else { return }
        CoreMemoryStore.accessQueue.async { _ = store.seedThreadPriorityJobs() }
    }

    /// Turns topic judging on or off. Turning it on shows the estimate for the user to
    /// confirm; turning it off stops judging and deletes nothing.
    func setTopicSortEnabled(_ on: Bool) {
        if on, topicSort.overBudget { topicSort.requireStart() }
        topicSort.enabled = on
        refreshTopicSortEstimate()
    }

    /// Fetches the judging estimate while the switch is on and Start was not pressed. Also
    /// the "Try again" button, and re-run by `scheduleTopicsStep` until sorting is done.
    func refreshTopicSortEstimate() {
        guard topicSort.awaitingStart, let store = coreStore else { return }
        CoreMemoryStore.accessQueue.async { [weak self] in
            let e = store.topicJudgeEstimate(usdPerMillion: TopicSortSettings.usdPerMillion)
            DispatchQueue.main.async { self?.topicSort.setEstimate(e) }
        }
    }

    /// The user pressed Start on the estimate: allow judging up to 1.5x the estimated tokens.
    func startTopicSort() {
        guard let store = coreStore, let e = topicSort.estimate else { return }
        let budget = Int64((Double(e.tokens) * 1.5).rounded(.up))
        CoreMemoryStore.accessQueue.async { [weak self] in
            let ok = store.topicJudgeStart(budgetTokens: budget)
            DispatchQueue.main.async {
                if ok { self?.topicSort.markStarted() } else { self?.topicSort.setStartFailed(true) }
            }
        }
    }

    /// Turns "Find steps with TypeSafe" on or off. On shows the estimate to confirm; off
    /// sends the next batches to the local model.
    func setTopicStepsEnabled(_ on: Bool) {
        if on, topicSteps.overBudget { topicSteps.requireStart() }
        topicSteps.enabled = on
        refreshTopicStepsEstimate()
    }

    /// Fetches the steps estimate while the switch is on and Start was not pressed.
    func refreshTopicStepsEstimate() {
        guard topicSteps.awaitingStart, let store = coreStore else { return }
        CoreMemoryStore.accessQueue.async { [weak self] in
            let e = store.topicStepsEstimate(usdPerMillion: TopicSortSettings.usdPerMillion)
            DispatchQueue.main.async { self?.topicSteps.setEstimate(e) }
        }
    }

    /// The user pressed Start on the steps estimate: allow up to 1.5x the estimated tokens.
    func startTopicSteps() {
        guard let store = coreStore, let e = topicSteps.estimate else { return }
        let budget = Int64((Double(e.tokens) * 1.5).rounded(.up))
        CoreMemoryStore.accessQueue.async { [weak self] in
            let ok = store.topicStepsStart(budgetTokens: budget)
            DispatchQueue.main.async {
                if ok { self?.topicSteps.markStarted() } else { self?.topicSteps.setStartFailed(true) }
            }
        }
    }

    // MARK: - Live question alerts

    private func feedLiveQuestionWatcher(_ rows: [CoreLiveSegment]) {
        guard let id = activeMeetingId, let first = rows.first, first.meetingId == id else { return }
        if liveQuestionWatcher?.meetingId != id {
            let names = profile.liveQuestionNames
            guard LiveQuestionWatcher.shouldRun(settings: liveQuestionSettings, names: names) else { return }
            liveQuestionWatcher = makeLiveQuestionWatcher(meetingId: id, names: names)
        }
        liveQuestionWatcher?.ingest(rows)
    }

    /// Detection and drafting use Ask's model and routing (local-only mode, spend cap) and run on
    /// the slow lane; the alert rows go through `accessQueue`.
    private func makeLiveQuestionWatcher(meetingId: Int64, names: [String]) -> LiveQuestionWatcher {
        let log = Logger(subsystem: "com.mpointer.kestrel", category: "live-question")
        let store = coreStore
        return LiveQuestionWatcher(
            meetingId: meetingId, meetingTitle: activeMeetingTitle ?? String(localized: "Meeting"), names: names,
            detect: { [weak self] lines, index in
                guard let (slow, model, routing) = self?.liveQuestionModel() else { return nil }
                let gateToken = UserModelGate.shared.enter()
                defer { UserModelGate.shared.leave(gateToken) }
                return await AppState.run(on: CoreMemoryStore.slowLaneQueue) {
                    switch slow.detectLiveQuestion(lines: lines, index: index, names: names, model: model, routing: routing, meetingId: meetingId) {
                    case .success(let verdict): return verdict
                    case .failure(let error): log.error("live question detect failed: \(String(describing: error), privacy: .public)")
                    case nil: log.error("live question detect: invalid arguments")
                    }
                    return nil
                }
            },
            draft: { [weak self] verdict, recent in
                guard let (slow, model, routing) = self?.liveQuestionModel() else { return nil }
                let gateToken = UserModelGate.shared.enter()
                defer { UserModelGate.shared.leave(gateToken) }
                return await AppState.run(on: CoreMemoryStore.slowLaneQueue) {
                    switch slow.draftLiveAnswer(verdict: verdict, recent: recent, model: model, routing: routing, meetingId: meetingId) {
                    case .success(let answer): return answer
                    case .failure(let error): log.error("live question draft failed: \(String(describing: error), privacy: .public)")
                    case nil: log.error("live question draft: invalid arguments")
                    }
                    return nil
                }
            },
            deliver: liveAlertDelivery, now: Date.init,
            insert: { alert in
                guard let store else { return nil }
                return await AppState.run(on: CoreMemoryStore.accessQueue) { store.insertLiveAlert(alert) }
            },
            saveDraft: { id, answer in
                guard let store else { return }
                _ = await AppState.run(on: CoreMemoryStore.accessQueue) { store.setLiveAlertDraft(id: id, draft: answer) }
            },
            seed: {
                guard let store else { return ([], 0) }
                return await AppState.run(on: CoreMemoryStore.accessQueue) {
                    (store.listLiveAlerts(meetingId: meetingId), LiveQuestionWatcher.partOffsetCs(store.meetingParts(meetingId: meetingId) ?? []))
                }
            }
        )
    }

    /// Sends a meeting recap from the default connected Gmail account (`RecapSender`).
    func makeRecapSender() -> RecapSender {
        let gmail = gmailConnectorState
        let log = Logger(subsystem: "com.mpointer.kestrel", category: "recap")
        return RecapSender(
            connectedAccount: { [weak gmail] in gmail?.defaultEmail },
            token: { [weak gmail] email in
                await RoutineScheduler.fetchAccessToken(from: gmail?.oauthHelper(forEmail: email), requiredScope: RoutineScheduler.gmailWriteScope, log: log)
            },
            transport: { plan, token in await RoutineScheduler.performToolCall(plan: plan, accessToken: token) }
        )
    }

    /// The user's own addresses (connected Gmail and Google Calendar accounts), left out of a recap.
    var recapSelfEmails: [String] {
        gmailConnectorState.accounts.map(\.email) + calendarConnectorState.accounts.map(\.email)
    }

    /// The email goes only to the default connected Gmail account (`GmailSelfSend`); status,
    /// evidence and context lookups go through `accessQueue`.
    private func makeLiveAlertDelivery() -> LiveAlertDelivery {
        let store = coreStore
        let gmail = gmailConnectorState
        let settings = liveQuestionSettings
        let deviceId = deviceId
        let log = Logger(subsystem: "com.mpointer.kestrel", category: "live-question")
        let selfSend = GmailSelfSend(
            connectedAccount: { [weak gmail] in gmail?.defaultEmail },
            token: { [weak gmail] email in
                await RoutineScheduler.fetchAccessToken(from: gmail?.oauthHelper(forEmail: email), requiredScope: RoutineScheduler.gmailWriteScope, log: log)
            },
            transport: { plan, token in await RoutineScheduler.performToolCall(plan: plan, accessToken: token) }
        )
        return LiveAlertDelivery(
            deviceId: deviceId,
            alertsEnabled: { settings.enabled },
            post: LiveAlertDelivery.postToNotificationCenter,
            sendEmail: { subject, body in await selfSend.send(subject: subject, body: body) },
            setEmailStatus: { id, status in
                guard let store else { return }
                _ = await AppState.run(on: CoreMemoryStore.accessQueue) { store.setLiveAlertEmailStatus(id: id, status: status) }
            },
            emailEnabled: { settings.emailEnabled },
            localOnly: { [weak self] in self?.routing.localOnlyMode ?? true },
            userAway: { [weak self] in
                LiveAlertDelivery.isAway(
                    awayModeRunning: self?.awayCoordinator.isRunning ?? false,
                    idleSeconds: CGEventSource.secondsSinceLastEventType(.hidSystemState, eventType: .null)
                )
            },
            evidence: { refs in
                guard let store, !refs.isEmpty else { return [] }
                return await AppState.run(on: CoreMemoryStore.accessQueue) { LiveAlertDelivery.evidenceLines(refs, store: store, origin: deviceId) }
            },
            context: { alert in
                guard let store, let meetingId = alert.meetingId else { return [] }
                return await AppState.run(on: CoreMemoryStore.accessQueue) {
                    let offset = LiveQuestionWatcher.partOffsetCs(store.meetingParts(meetingId: meetingId) ?? [])
                    return LiveAlertDelivery.contextLines(store.listLiveSegments(meetingId: meetingId), atCs: alert.atCs, partOffsetCs: offset)
                }
            }
        )
    }

    /// The slow store, Ask's Ollama model and a fresh routing config (keys read per call).
    private func liveQuestionModel() -> (CoreMemoryStore, String, CoreRoutingConfig)? {
        guard let slow = slowStore else { return nil }
        return (slow, routing.ollamaDefaultModel, routing.routingConfig(preferredProvider: routing.preferredProvider, preferredModel: routing.preferredModel))
    }

    private nonisolated static func run<T>(on queue: DispatchQueue, _ body: @escaping () -> T) async -> T {
        await withCheckedContinuation { continuation in queue.async { continuation.resume(returning: body()) } }
    }

    /// Drives the shared jobs-queue mechanism (`Store::run_jobs_batch`: `reindex_sweep`
    /// and `thread_state_sync`) forward, one job per turn on
    /// `CoreMemoryStore.accessQueue`, gated on `PowerIdleGate` before each call into
    /// Rust -- Rust itself stays completely unaware of power/idle state
    /// (docs/superpowers/specs/2026-08-07-job-queue-design.md). Replaces the previous
    /// `scheduleEmbeddingReindexStep`, which called `reindexBatch` directly with no
    /// gating -- the `reindex_sweep` job type wraps that same `reindex_batch` call
    /// unchanged, so real backfill behavior (throughput, per-row timing) is identical;
    /// only the scheduling/gating wrapper around it changed. Also drives
    /// `thread_summarize` forward each turn via `runThreadSummarizeBatch` -- it needs a
    /// live Ollama call, so unlike `reindex_sweep`/`thread_state_sync` it isn't
    /// dispatched through `run_jobs_batch` itself
    /// (docs/superpowers/specs/2026-08-12-l2-episodes-design.md).
    ///
    /// `episode_segment`/`episode_summarize` are deliberately NOT driven here --
    /// see `scheduleEpisodeSegmentStep()` (#52): gating episode processing behind the
    /// same AC+idle check as `reindex_sweep`'s heavier embedding-compute work left
    /// Episodes barely functional for anyone working unplugged or rarely idle.
    ///
    /// Two distinct reschedule paths: if the power/idle gate isn't satisfied, recheck
    /// after 30s (conditions like "user went idle" or "got plugged in" change slowly,
    /// no need to poll every 100ms). If the gate passes and there's more work
    /// (`processed > 0`), continue at the same 0.1s cadence the pre-migration loop
    /// used. If nothing was eligible to run, drop to that same slower 30s cadence
    /// rather than stopping -- Whimbrel is a long-running menubar app and this work must
    /// keep picking up indefinitely, so going dormant after the first catch-up would
    /// stall it until the next relaunch.
    /// Tells core whether a meeting is recording, so background jobs (here and in core) wait
    /// for it to end. Runs on every change of `activeMeetingId` / `isStartingMeeting`, which
    /// covers manual, calendar and detected starts, a start that fails or is superseded, and
    /// every stop. Core's flag is a lease, so while recording a timer renews it; if this app
    /// died mid-meeting the lease would lapse on its own.
    private func syncRecordingGate() {
        // A meeting that starts while the Mac counts as idle keeps everything running; one that
        // ends while it is still idle lets the pause begin.
        applySystemPause()
        let recording = PowerIdleGate.isRecording(activeMeetingId: activeMeetingId, isStartingMeeting: isStartingMeeting)
        whimbrel_set_recording_active(recording)
        guard recording else {
            recordingGateTimer?.invalidate()
            recordingGateTimer = nil
            return
        }
        guard recordingGateTimer == nil else { return }
        recordingGateTimer = Timer.scheduledCoalescedTimer(withTimeInterval: PowerIdleGate.recordingRenewSeconds, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.syncRecordingGate() }
        }
    }

    // MARK: Pause while the Mac is not in use

    /// Pauses or resumes background work to match `systemActivity`. Never pauses during a recording
    /// (or an Away Mode join, which holds the mic before its capture starts).
    private func applySystemPause() {
        let recording = PowerIdleGate.isRecording(activeMeetingId: activeMeetingId, isStartingMeeting: isStartingMeeting)
            || awayCoordinator.isRunning
        let park = SystemPausePolicy.shouldParkLoops(asleep: systemActivity.state.asleep, recording: recording)
        if park != loopsParked {
            loopsParked = park
            if !park { for resume in parkedLoops.takeAll() { resume() } }
        }
        let pause = SystemPausePolicy.shouldPause(idle: systemActivity.state.isIdle, recording: recording)
        guard pause != systemPaused else { return }
        systemPaused = pause
        if pause { pauseForIdleSystem() } else { resumeFromIdleSystem() }
    }

    /// Stops the pollers and ambient capture (job loops park separately, only for sleep). The
    /// meeting trigger keeps its 15 s check (memory only), so a scheduled meeting still prompts.
    private func pauseForIdleSystem() {
        calendar.stop()
        googleCalendarPolling.stop()
        meetingHeuristicDetector.stop()
        screenTextPausedBySystem = screenText.isRunning
        screenText.stop()
    }

    private func resumeFromIdleSystem() {
        calendar.start()
        googleCalendarPolling.start(calendarConnectorState: calendarConnectorState, coreStore: coreStore)
        if meetingTrigger.heuristicDetectionEnabled, recordingGate.allowsMeetingDetection { meetingHeuristicDetector.start() }
        if screenTextPausedBySystem {
            screenTextPausedBySystem = false
            if activityCaptureEnabled, recordingGate.allowsBackgroundCapture, permissions.accessibilityGranted, !screenText.isRunning,
               CapturePauseModel.state(captureOn: activityCaptureEnabled, resumeAt: captureResumeAt) == .on {
                screenText.start()
            }
        }
        // The content sync loop keeps its own cadence and its own wake handling.
    }

    /// For a job loop at the top of its turn: while paused, remember how to resume and stop here,
    /// so a locked or sleeping Mac has no timer ticking for it.
    private func parkLoopIfSystemPaused(_ name: String, _ resume: @escaping () -> Void) -> Bool {
        guard loopsParked else { return false }
        parkedLoops.park(name, resume)
        return true
    }

    /// Where background maintenance runs: the background store on `backgroundQueue`; the main store on
    /// `accessQueue` (as before this lane existed) when the background connection could not be opened.
    private var backgroundLane: (store: CoreMemoryStore, queue: DispatchQueue)? {
        if let backgroundStore { return (backgroundStore, CoreMemoryStore.backgroundQueue) }
        return coreStore.map { ($0, CoreMemoryStore.accessQueue) }
    }

    /// Where a background model job runs: its own connection on `backgroundModelQueue`, or the slow
    /// lane when that connection could not be opened. Never the user's question's lane when avoidable.
    var backgroundModelLane: (store: CoreMemoryStore, queue: DispatchQueue)? {
        let lane = BackgroundModelLane.choose(dedicatedOpened: backgroundModelStore != nil)
        switch lane {
        case .dedicated: return backgroundModelStore.map { ($0, lane.queue) }
        case .slowFallback: return slowStore.map { ($0, lane.queue) }
        }
    }

    private func scheduleJobsBatchStep() {
        if parkLoopIfSystemPaused("jobs", { [weak self] in self?.scheduleJobsBatchStep() }) { return }
        guard let lane = backgroundLane else { return }
        let store = lane.store
        // Read on the main thread and capture -- `routing`/`promptLibrary` (@Published)
        // aren't safe to read from the background queue below, same precedent as
        // `transcriptionQueue`'s summary, which reads `routing.ollamaDefaultModel` on main.
        let ollamaModel = routing.ollamaDefaultModel
        let threadSummaryInstructions = promptLibrary.instructions[.threadSummary] ?? ""
        let modelLane = backgroundModelLane
        let slow = modelLane?.store
        // No lane means no store at all, so nothing runs; the queue is then never the user's question lane.
        let modelQueue = modelLane?.queue ?? CoreMemoryStore.backgroundModelQueue
        lane.queue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            guard PowerIdleGate.isEligibleForBackgroundWork() else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                    self?.scheduleJobsBatchStep()
                }
                return
            }
            let processed = store.runJobsBatch(maxJobs: 1)
            modelQueue.async { [weak self] in
                // "Use local model" off keeps Ollama idle; read on main right before the call
                // (the model lane never waits on main, so this cannot deadlock). A question the
                // user is waiting on goes first: no new request starts while one is queued.
                let localAllowed: Bool = DispatchQueue.main.sync { [weak self] in
                    self.map { RoutingSettings.localSummariesAllowed(useLocalModel: $0.routing.useLocalModel, localOnlyMode: $0.routing.localOnlyMode) } ?? false
                }
                let threadsSummarized = localAllowed && BackgroundModelLane.start(userBusy: UserModelGate.shared.isBusy()) == .run
                    ? (slow?.runThreadSummarizeBatch(model: ollamaModel, maxJobs: 1, customInstructions: threadSummaryInstructions) ?? 0)
                    : 0
                guard processed > 0 || threadsSummarized > 0 else {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                        self?.scheduleJobsBatchStep()
                    }
                    return
                }
                DispatchQueue.main.async { [weak self] in
                    self?.scheduleJobsBatchStep()
                }
            }
        }
    }

    /// Drives `episode_segment` (`Store::run_episode_segment_batch`) and
    /// `episode_summarize` (`runEpisodeSummarizeBatch`) forward every turn, same
    /// throttled 0.1s-when-busy/30s-when-idle cadence as `scheduleJobsBatchStep()`.
    /// Segmenting runs WITHOUT the `PowerIdleGate` check (#52); the summary waits for it. Episodes are meant to be a
    /// reliable, always-on record of the day's activity; gating them behind AC power +
    /// 60s of continuous idle meant they only ever processed during idle-while-plugged-in
    /// moments -- rare for a laptop used unplugged, and rare during genuinely focused
    /// work -- so real activity went unsegmented for hours while the few windows that DID
    /// open were disproportionately populated by low-value content (e.g. the lock screen,
    /// itself an idle-triggering event). Segmenting is SQL grouping on the background lane
    /// (`backgroundLane`: `backgroundQueue`, or `accessQueue` when the background connection
    /// could not be opened); the summary is a local Ollama call that can take minutes, so it
    /// runs on the background model lane (`backgroundModelLane`), where it can't hold up UI reads
    /// or a question the user types, and it starts only while no user request is queued.
    private func scheduleEpisodeSegmentStep() {
        if parkLoopIfSystemPaused("episodes", { [weak self] in self?.scheduleEpisodeSegmentStep() }) { return }
        guard let lane = backgroundLane else { return }
        let store = lane.store
        let ollamaModel = routing.ollamaDefaultModel
        let episodeSummaryInstructions = promptLibrary.instructions[.episodeSummary] ?? ""
        let modelLane = backgroundModelLane
        let slow = modelLane?.store
        // No lane means no store at all, so nothing runs; the queue is then never the user's question lane.
        let modelQueue = modelLane?.queue ?? CoreMemoryStore.backgroundModelQueue
        lane.queue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            let segmented = PowerIdleGate.recordingPausesBackgroundWork() ? 0 : store.runEpisodeSegmentBatch(maxJobs: 1)
            modelQueue.async { [weak self] in
                // Segmenting stays always-on (#52); the Ollama summary waits for the same
                // AC-power + idle gate as thread summaries, as on Windows, so a backlog
                // doesn't load the summary model while the user is working.
                // Also skipped while "Use local model" is off; read on main right before the call
                // (the slow lane never waits on main, so this cannot deadlock).
                let localAllowed: Bool = DispatchQueue.main.sync { [weak self] in
                    self.map { RoutingSettings.localSummariesAllowed(useLocalModel: $0.routing.useLocalModel, localOnlyMode: $0.routing.localOnlyMode) } ?? false
                }
                let summarized = PowerIdleGate.isEligibleForBackgroundWork() && localAllowed
                    && BackgroundModelLane.start(userBusy: UserModelGate.shared.isBusy()) == .run
                    ? (slow?.runEpisodeSummarizeBatch(model: ollamaModel, maxJobs: 1, customInstructions: episodeSummaryInstructions) ?? 0)
                    : 0
                guard segmented > 0 || summarized > 0 else {
                    DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                        self?.scheduleEpisodeSegmentStep()
                    }
                    return
                }
                DispatchQueue.main.async { [weak self] in
                    self?.scheduleEpisodeSegmentStep()
                }
            }
        }
    }

    /// Scores `waiting_on_me` threads with TypeSafe (`runThreadPriorityBatch`). Ungated by
    /// `PowerIdleGate`: it is a ~1s HTTPS request, not an Ollama job, so new mail must be
    /// ranked within minutes even on battery or while the user works. The opt-in/Local-only
    /// gate is re-read on the main queue right before each call, so a toggle-off takes
    /// effect on the very next call. Nothing on main waits on a model lane (never call
    /// `.sync` on one from main), so this `main.sync` cannot deadlock.
    private func scheduleReplyPriorityStep() {
        if parkLoopIfSystemPaused("replyPriority", { [weak self] in self?.scheduleReplyPriorityStep() }) { return }
        guard let (slow, modelQueue) = backgroundModelLane else { return }
        modelQueue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            let key: String? = DispatchQueue.main.sync { [weak self] in
                self?.replyPriority.activeKey(localOnly: self?.routing.localOnlyMode ?? true)
            }
            var prioritized: Int64 = 0
            if let key, !PowerIdleGate.recordingPausesBackgroundWork() {
                let result = slow.runThreadPriorityBatch(apiKey: key, maxJobs: 1)
                DispatchQueue.main.async { [weak self] in
                    if result == -2 { self?.replyPriority.markKeyRejected(true) }
                    else if result > 0 { self?.replyPriority.markKeyRejected(false) }
                }
                prioritized = max(result, 0)
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + (prioritized > 0 ? 0 : 30)) { [weak self] in
                self?.scheduleReplyPriorityStep()
            }
        }
    }

    /// Topics: the alias/index batch always runs (free, local); TypeSafe judging runs after
    /// it only when the switch is on and Start was pressed. Same background model lane and main.sync
    /// key read as `scheduleReplyPriorityStep`.
    private func scheduleTopicsStep() {
        if parkLoopIfSystemPaused("topics", { [weak self] in self?.scheduleTopicsStep() }) { return }
        guard let (slow, modelQueue) = backgroundModelLane else { return }
        modelQueue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            let more = slow.runTopicsBatch()
            let key: String? = DispatchQueue.main.sync { [weak self] in
                self?.topicSort.activeKey(localOnly: self?.routing.localOnlyMode ?? true)
            }
            var judged: Int64 = 0
            if let key, !PowerIdleGate.recordingPausesBackgroundWork() {
                let result = slow.runTopicJudgeBatch(apiKey: key, max: 8, usdPerMillion: TopicSortSettings.usdPerMillion)
                judged = result
                DispatchQueue.main.async { [weak self] in
                    if result == -2 { self?.topicSort.markKeyRejected(true) }
                    else if result == -3 { self?.topicSort.setOverBudget(true) }
                    else if result == -5 {
                        // Core has no budget (database replaced): show the estimate and Start.
                        self?.topicSort.requireStart()
                        self?.refreshTopicSortEstimate()
                    }
                    // -4: today's allowance is used up; retried on the idle cadence below.
                    else if result > 0 { self?.topicSort.markKeyRejected(false) }
                }
            } else if more == 0 {
                // Waiting on Start: once the batch is idle, refresh an estimate that was
                // still sorting (or empty).
                DispatchQueue.main.async { [weak self] in
                    guard let self, self.topicSort.awaitingStart,
                          self.topicSort.estimate.map({ $0.indexing || $0.sources == 0 }) ?? false else { return }
                    self.refreshTopicSortEstimate()
                }
            }
            DispatchQueue.main.asyncAfter(deadline: .now() + (more == 1 || judged > 0 ? 0.1 : 60)) { [weak self] in
                self?.scheduleTopicsStep()
            }
        }
    }

    /// Publishes topic pages for the phone, once this launch has finished a content-sync
    /// round, then refreshes the Obsidian vault when it is switched on and a folder is chosen.
    /// Every 300 s, first run about 60 s after launch; a failure is stored for Settings and
    /// waits for the next tick. The vault settings live in UserDefaults (see `VaultSettings`),
    /// so the slow lane reads them directly.
    private func scheduleTopicVaultStep(after delay: Double = 300) {
        if parkLoopIfSystemPaused("vault", { [weak self] in self?.scheduleTopicVaultStep(after: 5) }) { return }
        guard let (slow, modelQueue) = backgroundModelLane else { return }
        modelQueue.asyncAfter(deadline: .now() + delay) { [weak self] in
            // A computer that was off publishes only after it has pulled what the others did
            // meanwhile: its build is the newest, so a stale page would win on every device.
            // `lastSyncedAt` is set by this launch's first good round. The vault is local only.
            let pulled = DispatchQueue.main.sync { self?.contentSyncCoordinator.lastSyncedAt != nil }
            // 0 is expected until the store has its own device id.
            if pulled, slow.publishTopicSnapshots(builtBy: Host.current().localizedName ?? "Mac") < 0 {
                Logger(subsystem: "com.mpointer.kestrel", category: "topics")
                    .error("Publishing topic pages for the phone failed")
            }
            let defaults = UserDefaults.standard
            let path = defaults.string(forKey: VaultSettings.pathKey) ?? ""
            if defaults.bool(forKey: VaultSettings.enabledKey), !path.isEmpty {
                switch slow.updateVault(root: URL(fileURLWithPath: path)) {
                case .success:
                    defaults.set(Date().timeIntervalSince1970, forKey: VaultSettings.lastUpdatedKey)
                    defaults.set(false, forKey: VaultSettings.failedKey)
                case .failure(let error):
                    Logger(subsystem: "com.mpointer.kestrel", category: "vault")
                        .error("Vault update failed: \(error.message, privacy: .private)")
                    defaults.set(true, forKey: VaultSettings.failedKey)
                }
            }
            DispatchQueue.main.async { self?.scheduleTopicVaultStep() }
        }
    }

    /// Finds steps in topic sources, under the AC + idle gate. Switch off: the local model
    /// (never a hosted one). Switch on: TypeSafe, only once Start was pressed, a key is saved
    /// and Local-only mode is off; until then nothing runs, so the queue the estimate covers
    /// is left for TypeSafe. Inputs are read in one `main.sync`, as in `scheduleTopicsStep`.
    private func scheduleTopicStepsStep(after delay: Double = 0.1) {
        if parkLoopIfSystemPaused("topicSteps", { [weak self] in self?.scheduleTopicStepsStep() }) { return }
        guard let (slow, modelQueue) = backgroundModelLane else { return }
        modelQueue.asyncAfter(deadline: .now() + delay) { [weak self] in
            guard PowerIdleGate.isEligibleForBackgroundWork() else {
                DispatchQueue.main.async { self?.scheduleTopicStepsStep(after: 60) }
                return
            }
            // A question the user is waiting on goes first: start no new model request meanwhile.
            if case .retryLater(let seconds) = BackgroundModelLane.start(userBusy: UserModelGate.shared.isBusy()) {
                DispatchQueue.main.async { self?.scheduleTopicStepsStep(after: seconds) }
                return
            }
            typealias Inputs = (routing: CoreRoutingConfig, model: String, key: String?, wait: Bool)
            let inputs = DispatchQueue.main.sync { () -> Inputs? in
                guard let self else { return nil }
                let key = self.topicSteps.enabled ? self.topicSteps.activeKey(localOnly: self.routing.localOnlyMode) : nil
                return (
                    self.routing.routingConfig(preferredProvider: self.routing.preferredProvider, preferredModel: self.routing.preferredModel),
                    self.routing.ollamaDefaultModel,
                    key,
                    // Switch on without a usable key (no Start, no key, Local-only): wait, never local.
                    self.topicSteps.enabled && key == nil
                )
            }
            guard let inputs else { return }
            let result: Int64 = inputs.wait || PowerIdleGate.recordingPausesBackgroundWork() ? 0 : slow.runTopicStepsBatch(
                routing: inputs.routing, ollamaModel: inputs.model, apiKey: inputs.key,
                max: 4, usdPerMillion: TopicSortSettings.usdPerMillion
            )
            DispatchQueue.main.async { [weak self] in
                guard let self else { return }
                switch result {
                case -2: self.topicSteps.markKeyRejected(true)
                case -3: self.topicSteps.setOverBudget(true)
                case -5:
                    // Core has no budget (database replaced): show the estimate and Start.
                    self.topicSteps.requireStart()
                    self.refreshTopicStepsEstimate()
                case -6: self.topicStepsNoModel = true
                // -4: today's allowance is used up; -1: error. Both retry on the idle cadence.
                case 0...:
                    if inputs.key != nil { self.topicSteps.markKeyRejected(false) } else if !inputs.wait { self.topicStepsNoModel = false }
                default: break
                }
                if result <= 0, self.topicSteps.awaitingStart,
                   self.topicSteps.estimate.map({ $0.indexing || $0.sources == 0 }) ?? false {
                    self.refreshTopicStepsEstimate()
                }
                self.scheduleTopicStepsStep(after: result > 0 ? 0.1 : 60)
            }
        }
    }

    /// Names suggested topics with the user's AI model (a few per run), under the AC + idle gate,
    /// through the routing and spend limits of other background model tasks. Core tries a
    /// placeholder-named topic at most once a day after a failure, so an idle poll is cheap.
    /// Inputs are read in one `main.sync`, as in `scheduleTopicStepsStep`.
    /// Topics named per run. Small, because the user-question gate is read once per run: a local model
    /// can take minutes a name, and a question typed mid-run waits for the rest of it.
    private static let topicNamingBatchLimit = 3

    private func scheduleTopicNamingStep(after delay: Double = 120) {
        if parkLoopIfSystemPaused("topicNaming", { [weak self] in self?.scheduleTopicNamingStep(after: 5) }) { return }
        guard let (slow, modelQueue) = backgroundModelLane else { return }
        modelQueue.asyncAfter(deadline: .now() + delay) { [weak self] in
            guard PowerIdleGate.isEligibleForBackgroundWork() else {
                DispatchQueue.main.async { self?.scheduleTopicNamingStep(after: 60) }
                return
            }
            // A question the user is waiting on goes first: start no new model request meanwhile.
            if case .retryLater(let seconds) = BackgroundModelLane.start(userBusy: UserModelGate.shared.isBusy()) {
                DispatchQueue.main.async { self?.scheduleTopicNamingStep(after: seconds) }
                return
            }
            typealias Inputs = (routing: CoreRoutingConfig, model: String)
            let inputs = DispatchQueue.main.sync { () -> Inputs? in
                guard let self else { return nil }
                return (
                    self.routing.routingConfig(preferredProvider: self.routing.preferredProvider, preferredModel: self.routing.preferredModel),
                    self.routing.ollamaDefaultModel
                )
            }
            guard let inputs else { return }
            // Only names a model wrote earn the fast cadence: placeholders from a failing model do not.
            let named = slow.runTopicNamingBatch(routing: inputs.routing, ollamaModel: inputs.model, limit: Self.topicNamingBatchLimit)?.modelNamed ?? 0
            DispatchQueue.main.async { [weak self] in
                self?.scheduleTopicNamingStep(after: named > 0 ? 2 : 300)
            }
        }
    }

    /// Drives `CoreSelfTest.ingestNewScreenTextLines` forward on its own periodic
    /// cadence -- same throttled shape as `scheduleEpisodeSegmentStep()`. Before this,
    /// screen-text ingestion (the ONLY path real ambient capture reaches the database --
    /// `ScreenTextCaptureService` only appends to a JSONL log, it doesn't ingest) ran
    /// exclusively from two manual/incidental triggers: the Settings "Run Core Self-Test"
    /// button, or `TimelineView`'s once-per-launch `.onAppear` -- meaning a user whose
    /// daily workflow never opens the Library/Timeline tab got NO new capture data in the
    /// database at all, silently, indefinitely (confirmed: three weeks of a real user's
    /// capture_item rows with zero ingested past the last manual/Timeline trigger).
    private func scheduleScreenTextIngestStep() {
        if parkLoopIfSystemPaused("screenTextIngest", { [weak self] in self?.scheduleScreenTextIngestStep() }) { return }
        guard let lane = backgroundLane else { return }
        let store = lane.store
        let deviceId = deviceId
        lane.queue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            let outcome = CoreSelfTest.ingestNewScreenTextLines(into: store, deviceId: deviceId)
            guard outcome.hasMoreWork else {
                DispatchQueue.main.asyncAfter(deadline: .now() + 30) { [weak self] in
                    self?.scheduleScreenTextIngestStep()
                }
                return
            }
            DispatchQueue.main.async { [weak self] in
                self?.scheduleScreenTextIngestStep()
            }
        }
    }

    /// Drives LB0-6's transcript-segment backfill to completion in the background, a
    /// few meetings per turn on the background lane with a short pause between turns --
    /// same throttled-loop shape as `scheduleJobsBatchStep()`, so other background work
    /// queued on that lane still gets its turn between steps. Stops rescheduling once the batch returns 0 (caught
    /// up) or a negative value (shouldn't happen outside a null handle, but treated
    /// the same as "stop" rather than looping on an error).
    private func scheduleTranscriptBackfillStep() {
        guard let lane = backgroundLane else { return }
        let store = lane.store
        lane.queue.asyncAfter(deadline: .now() + 0.1) { [weak self] in
            let processed = store.backfillTranscriptSegments(maxMeetings: 5)
            guard processed > 0 else { return }
            DispatchQueue.main.async { [weak self] in
                self?.scheduleTranscriptBackfillStep()
            }
        }
    }

    /// Only clears the shared processing indicator if it still refers to THIS meeting —
    /// guards against a later job (a different, later
    /// meeting) clobbering its own in-flight state if this one somehow finishes after it.
    private func clearProcessingState(for meetingId: Int64) {
        guard processingMeetingId == meetingId else { return }
        processingMeetingId = nil
        processingStage = nil
        MeetingLifecycle.postMeetingsChanged([meetingId])
        if let next = pendingSplitSummary {
            pendingSplitSummary = nil
            markProcessing(next)
            processingStage = "Summarizing…"
            transcriptionQueue?.summarizeExisting(meetingId: next, notes: "")
        }
        // The post-meeting trigger: moves the finished recording to the media folder.
        mediaRetention.run(mode: .daily)
    }

    /// Whether this Mac has a real device identity. Without one (`ensureLocalDeviceIdentity` failed and the
    /// legacy fallback id is in use) core refuses a client delete, and the page offers none.
    var hasClientDeviceIdentity: Bool {
        !deviceId.isEmpty && deviceId != "spike-device"
    }

    /// The client controls' core calls; nil until the store opens.
    func clientControlsBridge() -> CoreClientControlsBridge? {
        guard let coreStore else { return nil }
        return CoreClientControlsBridge(store: coreStore, slow: slowStore, deviceId: deviceId) { [weak self] ids in
            self?.resummarizeMeetings(ids)
        }
    }

    /// Summarises these meetings again through the usual pipeline (routing defaults). Core keeps an excluded
    /// client's meeting on this Mac: made by a local model, or not made.
    func resummarizeMeetings(_ ids: [Int64]) {
        guard let store = coreStore, let queue = transcriptionQueue else { return }
        for id in ids {
            CoreMemoryStore.accessQueue.async {
                let notes = store.getMeeting(id: id)?.notes ?? ""
                DispatchQueue.main.async { queue.summarizeExisting(meetingId: id, notes: notes) }
            }
        }
    }

    /// FR-MTG-5 follow-on: regenerates a meeting's summary against its full transcript
    /// using an explicit, one-off provider/model choice (`MeetingDetailView`'s
    /// regenerate control) — distinct from `transcriptionQueue`'s automatic
    /// pipeline, which always uses the routing defaults. The caller already has the
    /// transcript text loaded (the detail view loads it for display), so there's no
    /// background transcription step here — just the same accessQueue-serialized FFI
    /// call every other coreStore caller uses.
    /// The calendar title check's key, re-read at the moment of the core call (the routing
    /// config was built earlier): a toggle-off, removed key or Local-only switch since then
    /// must stop it. Called from the slow lane; nothing on main waits on that queue.
    func freshTitleCheckKey() -> String? {
        let read = { self.meetingTitleCheck.activeKey(localOnly: self.routing.localOnlyMode) }
        return Thread.isMainThread ? read() : DispatchQueue.main.sync(execute: read)
    }

    func regenerateMeetingSummary(
        meetingId: Int64,
        notes: String,
        transcript: String,
        ollamaModel: String,
        routing: CoreRoutingConfig,
        customInstructions: String,
        completion: @escaping (Result<CoreMeetingSummary, CoreLLMError>?) -> Void
    ) {
        guard let slow = slowStore else {
            completion(nil)
            return
        }
        regeneratingSummaryIds.insert(meetingId)
        let gateToken = UserModelGate.shared.enter()
        CoreMemoryStore.slowLaneQueue.async { [weak self] in
            defer { UserModelGate.shared.leave(gateToken) }
            let slides = slow.meetingSlidesText(meetingId: meetingId)
            // The stored segments with speaker names (as the first summary used); the caller's text without them.
            let named = slow.meetingTranscriptText(meetingId: meetingId) ?? ""
            let text = named.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? transcript : named
            // Regenerate also sees what was typed on Today (a meeting stored before that was merged in).
            let withToday = LiveNotesMerge.combined(library: notes, draft: slow.getMeetingNoteDraft(meetingId: meetingId)?.personalNotes)
            let outcome = slow.summarizeMeeting(meetingId: meetingId, notes: withToday, transcript: text, slides: slides, model: ollamaModel, routing: routing.withTypesafeKey(self?.freshTitleCheckKey()), customInstructions: customInstructions, wantSources: true)
            DispatchQueue.main.async {
                self?.regeneratingSummaryIds.remove(meetingId)
                self?.recordSummaryOutcome(outcome, meetingId: meetingId)
                completion(outcome)
            }
        }
    }

    /// "Re-summarize with Whimbrel": `regenerateMeetingSummary` through Whimbrel AI alone, so a
    /// failure says why (the second value, a core `fallback_reason` code) instead of a local model
    /// answering. `routing` must name Whimbrel as the preferred provider.
    func resummarizeMeetingWithWhimbrel(
        meetingId: Int64,
        notes: String,
        transcript: String,
        ollamaModel: String,
        routing: CoreRoutingConfig,
        customInstructions: String,
        completion: @escaping (Result<CoreMeetingSummary, CoreLLMError>?, String?) -> Void
    ) {
        guard let slow = slowStore else {
            completion(nil, nil)
            return
        }
        regeneratingSummaryIds.insert(meetingId)
        let gateToken = UserModelGate.shared.enter()
        CoreMemoryStore.slowLaneQueue.async { [weak self] in
            defer { UserModelGate.shared.leave(gateToken) }
            let slides = slow.meetingSlidesText(meetingId: meetingId)
            let named = slow.meetingTranscriptText(meetingId: meetingId) ?? ""
            let text = named.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? transcript : named
            // Regenerate also sees what was typed on Today (a meeting stored before that was merged in).
            let withToday = LiveNotesMerge.combined(library: notes, draft: slow.getMeetingNoteDraft(meetingId: meetingId)?.personalNotes)
            let outcome = slow.summarizeMeetingPreferred(meetingId: meetingId, notes: withToday, transcript: text, slides: slides, model: ollamaModel, routing: routing.withTypesafeKey(self?.freshTitleCheckKey()), customInstructions: customInstructions, wantSources: true)
            DispatchQueue.main.async {
                self?.regeneratingSummaryIds.remove(meetingId)
                // Only a success is recorded: a failure is shown by the notice's own line, with its reason.
                if case .success? = outcome?.result { self?.recordSummaryOutcome(outcome?.result, meetingId: meetingId) }
                completion(outcome?.result, outcome?.reason)
            }
        }
    }

    /// The trigger of the last `startCapture(for:trigger:)`, read when its start finishes to pick the end rules.
    private var startingCaptureTrigger: CoreMeetingTrigger = .calendar

    /// FR-MTG-1/2: starts capture for a specific calendar-triggered or heuristically
    /// detected meeting (accepted prompt, or auto-start) and records a `meeting` row —
    /// tagged with the matching trigger — so the session can be completed (end time +
    /// audio path) when the meeting ends. A no-op if a meeting is already active — this
    /// doesn't retroactively attach the in-progress session to the meeting. Independent
    /// of activity capture's state (FR-MTG-14). Only `.away` overrides the row's trigger;
    /// otherwise it follows the meeting's source (calendar or detected).
    /// `resumingId` is a "Resume recording" on that meeting: it gets a new part however long ago it ended.
    func startCapture(for meeting: QualifyingMeeting, trigger: CoreMeetingTrigger = .calendar, resumingId: Int64? = nil) {
        guard recordingGate.allow(RecordingStartGate.Source(trigger: trigger)) else { return }
        guard activeMeetingId == nil, !isStartingMeeting, hasRoomToRecord() else { return }
        if AwayAttendingWriter.recordingMarks(source: meeting.source, trigger: trigger),
           AwayAttendingWriter.recordingInWindow(now: Date(), start: meeting.startDate, end: meeting.endDate, synced: false) {
            noteAttending(meeting)
        }
        // The first thing Whimbrel may need to warn about, so this is when it asks. No-op once answered.
        permissions.request(.notifications)
        InstallCounts.markRecorded(.standard)
        // Set immediately (synchronously, before the async insertMeeting round-trip
        // below) so this guard still blocks a rapid second call during that gap —
        // `activeMeetingId` itself isn't set until the round-trip completes.
        isStartingMeeting = true
        startingCaptureTrigger = trigger
        holdPendingPromptForSplit(startingId: meeting.id)
        captureGeneration += 1
        let thisGeneration = captureGeneration
        // Start recording immediately rather than waiting on the DB round-trip below —
        // `insertMeeting` shares a serial queue with meeting-summary generation, which
        // can run for minutes on a long transcript, and the audio has no dependency
        // on the meeting row or its id. A Stop that lands before the row lands is
        // `requestStopDuringStart`: it stops this audio at once and the start finishes
        // through the normal end when the row lands (`finishStartingCapture`). A stop
        // that came before the audio began keeps it from starting at all.
        audioStartedAhead = true
        startStopRequested = false
        startAudioSettled = false
        audioStartBegan = false
        pendingAudioStart = Task {
            guard !startStopRequested else { return }
            audioStartBegan = true
            await audio.start(includeMicrophone: CaptureTracks.includesMicrophone(trigger: trigger))
        }
        let startMs = Int64(meeting.startDate.timeIntervalSince1970 * 1000)
        // The new part starts now, even for a calendar meeting whose row keeps the scheduled start.
        let partStartMs = Int64(Date().timeIntervalSince1970 * 1000)
        let continueKey = MeetingContinuation.key(for: meeting)
        let calendarFallback = lastEndedCalendarMeeting.flatMap {
            MeetingContinuation.calendarFallbackMatches(lastEnded: $0, detected: meeting, now: Date()) ? $0 : nil
        }
        let newMeeting = CoreNewMeeting(
            deviceId: deviceId,
            startUnixMs: startMs,
            endUnixMs: nil,
            title: meeting.title,
            attendees: meeting.attendees,
            trigger: trigger == .away ? .away : (meeting.source == .calendar || meeting.source == .googleCalendar) ? .calendar : .detected,
            audioPath: nil,
            status: .recording
        )
        guard let store = coreStore else {
            finishStartingCapture(for: meeting, insertedMeetingId: nil, partIndex: nil, partStartMs: partStartMs, generation: thisGeneration)
            return
        }
        PendingRecordingStarts.shared.begin()
        CoreMemoryStore.accessQueue.async {
            // A restart of the same meeting within the window continues it (reads only here).
            var previous: MeetingContinuation.Previous?
            if let resumingId {
                previous = MeetingContinuation.previousToResume(meetingId: resumingId, deviceId: newMeeting.deviceId, store: store)
                guard previous != nil else {
                    // Gone or taken since the button was drawn: refuse (this stops the audio) rather than add a second meeting.
                    PendingRecordingStarts.shared.end()
                    DispatchQueue.main.async { [weak self] in
                        self?.finishStartingCapture(for: meeting, insertedMeetingId: nil, partIndex: nil, partStartMs: partStartMs, generation: thisGeneration)
                    }
                    return
                }
            } else {
                previous = MeetingContinuation.findPrevious(key: continueKey, nowUnixMs: partStartMs, store: store)
            }
            var inheritedEvent: MeetingContinuation.CalendarEvent?
            if previous == nil, let calendarFallback,
               let found = MeetingContinuation.findPrevious(key: "cal:\(calendarFallback.event.id)", nowUnixMs: partStartMs, store: store) {
                previous = found
                inheritedEvent = calendarFallback.event
            }
            if let previous {
                // Not ended here: the pending start continues in `continueCapture`, which ends it
                // (or here, when the app state is gone, so quitting never waits for it).
                DispatchQueue.main.async { [weak self] in
                    guard let self else {
                        PendingRecordingStarts.shared.end()
                        return
                    }
                    self.continueCapture(for: meeting, previous: previous, calendarEvent: inheritedEvent,
                                         partStartMs: partStartMs, newMeeting: newMeeting, continueKey: continueKey,
                                         generation: thisGeneration)
                }
                return
            }
            let insertedId = store.insertMeeting(newMeeting)
            if let insertedId, let source = meeting.source.confirmedCalendarSource { store.setMeetingCalendarSource(meetingId: insertedId, source: source) }
            if let insertedId, !meeting.attendeeDetails.isEmpty { store.setMeetingAttendeeDetails(meetingId: insertedId, attendees: meeting.attendeeDetails) }
            let partIndex = insertedId.flatMap { store.beginMeetingPart(meetingId: $0, startUnixMs: partStartMs, continueKey: continueKey) }
            PendingRecordingStarts.shared.end()
            DispatchQueue.main.async { [weak self] in
                self?.finishStartingCapture(for: meeting, insertedMeetingId: insertedId, partIndex: partIndex, partStartMs: partStartMs, generation: thisGeneration)
            }
        }
    }

    /// The "Resume recording" offer for a meeting, on its card on Home and on its note. Nil when there is none.
    func resumable(_ meeting: CoreMeeting, now: Date = Date()) -> MeetingContinuation.Resumable? {
        guard !isStartingMeeting else { return nil }
        return MeetingContinuation.resumable(meeting: meeting, events: todayPanelMeetings, activeMeetingId: activeMeetingId, deviceId: deviceId, now: now)
    }

    /// Records the meeting again as its next part, with the microphone, whatever ended the last recording.
    func resumeRecording(_ meeting: CoreMeeting) {
        guard let resumable = resumable(meeting) else { return }
        startCapture(for: resumable.event, resumingId: resumable.meetingId)
    }

    /// The continue branch of `startCapture(for:)`. The lookup only read, so a start that
    /// lost the race has nothing to undo and the old meeting stays completed. Otherwise
    /// reopen it and add the next part (its leftover live rows are dropped once the start
    /// wins, in `finishStartingCapture`). If the part row can't be written, the reopen is
    /// undone and this start becomes a new meeting (`newMeeting`, `continueKey`), so the
    /// recording never lands without a part index on the old meeting.
    /// `calendarEvent` is set when a detected start continues a calendar meeting, so that
    /// meeting's next end is again remembered against its event.
    private func continueCapture(for meeting: QualifyingMeeting, previous: MeetingContinuation.Previous,
                                 calendarEvent: MeetingContinuation.CalendarEvent?, partStartMs: Int64,
                                 newMeeting: CoreNewMeeting, continueKey: String?, generation: Int) {
        guard generation == captureGeneration, let store = coreStore else {
            isStartingMeeting = false
            clearStartInFlight()
            PendingRecordingStarts.shared.end()
            return
        }
        let id = previous.meeting.id
        CoreMemoryStore.accessQueue.async {
            store.reopenMeeting(id: id)
            // The key is only stored with part 1: a meeting Away Mode never got into has no part yet.
            guard let partIndex = store.beginMeetingPart(meetingId: id, startUnixMs: partStartMs, continueKey: continueKey) else {
                store.undoMeetingReopen(meetingId: id, partIndex: 0)
                MeetingContinuation.log.error("meeting \(id): could not add a part; starting a new meeting instead")
                let insertedId = store.insertMeeting(newMeeting)
                if let insertedId, let source = meeting.source.confirmedCalendarSource { store.setMeetingCalendarSource(meetingId: insertedId, source: source) }
                if let insertedId, !meeting.attendeeDetails.isEmpty { store.setMeetingAttendeeDetails(meetingId: insertedId, attendees: meeting.attendeeDetails) }
                let newPart = insertedId.flatMap { store.beginMeetingPart(meetingId: $0, startUnixMs: partStartMs, continueKey: continueKey) }
                PendingRecordingStarts.shared.end()
                DispatchQueue.main.async { [weak self] in
                    self?.finishStartingCapture(for: meeting, insertedMeetingId: insertedId, partIndex: newPart, partStartMs: partStartMs, generation: generation)
                }
                return
            }
            PendingRecordingStarts.shared.end()
            DispatchQueue.main.async { [weak self] in
                self?.finishStartingCapture(for: meeting, insertedMeetingId: id, partIndex: partIndex,
                                            continuing: previous, calendarEvent: calendarEvent, partStartMs: partStartMs, generation: generation)
            }
        }
    }

    /// A start abandoned after its row was written (a stop or newer start came in during the
    /// round-trip): complete the row and its part with no audio so neither sits at recording.
    private func completeAbandonedStart(meetingId: Int64?, partIndex: Int64?) {
        guard let meetingId, let store = coreStore else { return }
        let endMs = Int64(Date().timeIntervalSince1970 * 1000)
        CoreMemoryStore.accessQueue.async {
            if let partIndex {
                store.completeMeetingPart(meetingId: meetingId, partIndex: partIndex, endUnixMs: endMs, audioPath: nil)
            }
            store.completeMeeting(id: meetingId, endUnixMs: endMs, audioPath: nil)
        }
    }

    /// `generation` is the value `captureGeneration` held at the moment this specific
    /// `startCapture` call began. If a stop (or a newer start) happened during the
    /// async `insertMeeting` round-trip above, `captureGeneration` will have moved on
    /// by the time this runs — in that case this continuation must NOT resume capture
    /// or overwrite state a later call already owns. If it did insert a meeting row for
    /// this now-abandoned start, mark that row complete immediately (no audio was ever
    /// attached to it) so it doesn't linger stuck at `.recording` forever.
    /// `continuing` is the earlier meeting this start continues: its stored title, notes,
    /// start and snapshots folder are kept.
    private func finishStartingCapture(for meeting: QualifyingMeeting, insertedMeetingId: Int64?, partIndex: Int64?,
                                       continuing previous: MeetingContinuation.Previous? = nil,
                                       calendarEvent inheritedEvent: MeetingContinuation.CalendarEvent? = nil,
                                       partStartMs: Int64, generation: Int) {
        // A Stop arrived during the start: the audio is off already. Let the audio start settle (it may
        // still have been opening its streams), close anything it opened late, then come back here with
        // `isStartingMeeting` still set so nothing else starts meanwhile.
        if StartStopRules.mustSettleAudioFirst(stopRequested: startStopRequested, alreadySettled: startAudioSettled) {
            let settling = pendingAudioStart
            Task { @MainActor in
                // Bounded: a start that never returns must not keep every later start blocked.
                let once = OneShot()
                await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
                    Task { @MainActor in
                        await settling?.value
                        once.fire { done.resume() }
                    }
                    Task { @MainActor in
                        try? await Task.sleep(nanoseconds: StartStopRules.settleTimeoutNanoseconds)
                        once.fire { done.resume() }
                    }
                }
                self.audio.stop()
                // The audio never started: the service still holds the last recording's paths, which must not
                // be attached to this meeting.
                if !self.audioStartBegan { self.audio.forgetLastRecording() }
                self.startAudioSettled = true
                self.finishStartingCapture(for: meeting, insertedMeetingId: insertedMeetingId, partIndex: partIndex, continuing: previous,
                                           calendarEvent: inheritedEvent, partStartMs: partStartMs, generation: generation)
            }
            return
        }
        let stopped = startStopRequested
        let stopReason = startStopReason
        isStartingMeeting = false
        clearStartInFlight()
        // What this completion does, from what is true now (`StartStopRules.finishAction`): the guards below
        // are the existing abandon and refuse rules; a stop that waited for its row adds the one new action.
        let insertLanded: Bool
        if case .proceed = RecordingStartInsert.outcome(insertedMeetingId: insertedMeetingId) { insertLanded = true } else { insertLanded = false }
        let finish = StartStopRules.finishAction(generationCurrent: generation == captureGeneration, stopRequested: stopped, insertLanded: insertLanded)
        guard finish != .abandon else {
            if let previous, let store = coreStore {
                // Lost after reopening: put the earlier meeting back exactly as it was.
                let id = previous.meeting.id
                CoreMemoryStore.accessQueue.async { store.undoMeetingReopen(meetingId: id, partIndex: partIndex ?? 0) }
            } else {
                completeAbandonedStart(meetingId: insertedMeetingId, partIndex: partIndex)
            }
            return
        }
        // No row, no recording (audio was started ahead of the insert to lose no speech): stop it and
        // refuse, instead of recording on with nothing to save it under.
        guard finish != .refuse else {
            stopRowlessRecording()
            // A stopped call is over: tell the detector, as the normal end would.
            if stopped, let bundleID = meeting.appBundleID { meetingHeuristicDetector.meetingEnded(bundleID: bundleID) }
            refuseStartWithoutRow()
            return
        }
        if finish == .endThroughNormalEnd {
            let audioURL = [audio.systemAudioFileURL, audio.micAudioFileURL].compactMap { $0 }.first { FileManager.default.fileExists(atPath: $0.path) }
            switch StartStopRules.stoppedStartOutcome(continued: previous != nil, audioFileExists: audioURL != nil) {
            case .endNormally:
                break
            case .deleteEmptyNewMeeting:
                if let id = insertedMeetingId, let store = coreStore {
                    CoreMemoryStore.accessQueue.async {
                        MeetingSplit.discard(store: store, meetingId: id)
                        DispatchQueue.main.async { MeetingLifecycle.postMeetingsChanged([id]) }
                    }
                }
                tellStoppedStartEnded(meeting, inheritedEvent: inheritedEvent, reason: stopReason)
                return
            case .undoReopenOfContinued:
                if let previous, let store = coreStore {
                    let id = previous.meeting.id
                    CoreMemoryStore.accessQueue.async {
                        store.undoMeetingReopen(meetingId: id, partIndex: partIndex ?? 0)
                        DispatchQueue.main.async { MeetingLifecycle.postMeetingsChanged([id]) }
                    }
                }
                tellStoppedStartEnded(meeting, inheritedEvent: inheritedEvent, reason: stopReason)
                return
            }
        }
        if let previous, let store = coreStore {
            // The start won: drop the continued meeting's leftover live rows. Queued before
            // `activeMeetingId` is set, so the new part's live writes land after this.
            let id = previous.meeting.id
            CoreMemoryStore.accessQueue.async { store.clearLiveSegments(meetingId: id) }
        }
        let title = previous?.meeting.title ?? meeting.title
        endingStoppedStart = stopped
        activeMeetingId = insertedMeetingId
        endingStoppedStart = false
        activeMeetingStartedAt = insertedMeetingId == nil ? nil : previous.map { Date(timeIntervalSince1970: TimeInterval($0.meeting.startUnixMs) / 1000) }
            ?? Date(timeIntervalSince1970: TimeInterval(partStartMs) / 1000)
        activeMeetingTitle = title
        activeMeetingIsContinued = previous != nil
        activePartIndex = partIndex
        activeMeetingBundleID = meeting.appBundleID
        activeCalendarEvent = (meeting.source == .calendar || meeting.source == .googleCalendar)
            ? .init(id: meeting.id, conferenceLink: meeting.conferenceLink, scheduledEnd: meeting.endDate)
            : inheritedEvent
        activeCallLink = meeting.conferenceLink ?? activeCalendarEvent?.conferenceLink
        meetingNotes = previous.map {
            MeetingContinuation.notes(stored: $0.meeting.notes, lastEnded: lastEndedMeetingNotes, meetingId: $0.meeting.id)
        } ?? ""
        // A Stop was waiting for this row: no snapshots, participant count, check-in or end detector for a
        // recording that is already over. The normal end attaches the audio captured so far, completes the
        // meeting and its part, tells the detected-call and calendar bookkeeping, and transcribes.
        if finish == .endThroughNormalEnd {
            endMeeting(reason: stopReason)
            return
        }
        // Heuristically-detected meetings only — a calendar meeting already has a real
        // attendee list, and a manual meeting has no app/browser context to poll at all.
        // `isGoogleMeet` comes from the detected meeting's own conference link, which
        // `MeetingHeuristicDetector` sets only on its browser path, from the URL it
        // matched. It is stable for the meeting's life, unlike
        // `browserMeetingWindow(forMeetingId:)`, a live snapshot that `poll()` clears and
        // re-sets during grace-period churn. A Teams or Zoom web meeting has no browser
        // participant reader yet, so it gets no participant count.
        if meeting.source == .detected, let insertedMeetingId, let store = coreStore {
            let isGoogleMeet = meeting.conferenceLink?.provider == .googleMeet
            let meetingKey = meeting.id
            participantCountEstimator = ParticipantCountEstimator(
                meetingId: insertedMeetingId,
                appBundleID: meeting.appBundleID,
                isGoogleMeet: isGoogleMeet,
                browserWindowProvider: { [detector = meetingHeuristicDetector] in
                    // Falls back to a fresh resolve if the id-keyed lookup has gone
                    // stale (a >15s tab switch let `poll()`'s grace period clear the
                    // tracked window and mint a new meetingId this closure's captured
                    // `meetingKey` can no longer match) — see
                    // `MeetingHeuristicDetector.resolveFrontmostGoogleMeetWindow()`.
                    detector.browserMeetingWindow(forMeetingId: meetingKey)
                        ?? MeetingHeuristicDetector.resolveFrontmostGoogleMeetWindow()
                },
                permissions: permissions,
                store: store
            )
            participantCountEstimator?.start()
        }
        if let insertedMeetingId {
            let meetingKey = meeting.id
            let isGoogleMeet = meeting.conferenceLink?.provider == .googleMeet
            // A continued meeting keeps its folder (if it still exists) and the name inputs it had.
            let existingFolder = previous?.snapshotsDir
                .map { URL(fileURLWithPath: $0, isDirectory: true) }
                .flatMap { FileManager.default.fileExists(atPath: $0.path) ? $0 : nil }
            let start = previous.map { Date(timeIntervalSince1970: TimeInterval($0.meeting.startUnixMs) / 1000) } ?? meeting.startDate
            // The check-in counts this recording's time (a late-accepted calendar meeting must
            // not prompt early), except a continuation, which counts from the original start.
            startCheckIn(startedAt: previous == nil ? Date(timeIntervalSince1970: TimeInterval(partStartMs) / 1000) : start,
                         asks: AwayEndRules.asksCheckIn(trigger: startingCaptureTrigger))
            startMeetingSnapshots(
                meetingId: insertedMeetingId, start: start, title: title,
                appBundleID: meeting.appBundleID, provider: meeting.conferenceLink?.provider,
                existingFolder: existingFolder,
                browserWindowProvider: { [detector = meetingHeuristicDetector] in
                    detector.browserMeetingWindow(forMeetingId: meetingKey)
                        ?? (isGoogleMeet ? MeetingHeuristicDetector.resolveFrontmostGoogleMeetWindow() : nil)
                }
            )
        }
        let scheduledEndUnixMs = (meeting.source == .calendar || meeting.source == .googleCalendar) ? Int64(meeting.endDate.timeIntervalSince1970 * 1000) : nil
        // An Away capture: sound always "there", so the silence rules never end it (Away Mode reads Zoom itself).
        let endsOnSilence = AwayEndRules.endsOnSilence(trigger: startingCaptureTrigger)
        meetingEndDetector.start(
            scheduledEndUnixMs: scheduledEndUnixMs,
            appBundleID: meeting.appBundleID,
            browserMeetingWindow: meetingHeuristicDetector.browserMeetingWindow(forMeetingId: meeting.id),
            isAudioActive: { [weak self] in
                guard let self else { return false }
                guard endsOnSilence else { return true }
                return Date().timeIntervalSince(self.audio.lastNonSilentAt) < 2
            },
            suppressMaxDuration: checkInSuppressesMaxDuration,
            onEnded: { [weak self] reason in self?.endActiveMeetingIfNeeded(reason: reason) }
        )
    }

    /// FR-MTG-5: a meeting can be left stuck at `.recording` forever if the app quit,
    /// crashed, or was replaced (a fresh build copied over /Applications) mid-session —
    /// the in-memory `activeMeetingId` that would normally drive `stopCapture()` is
    /// gone once that process is gone, so nothing else ever marks the row complete.
    /// Runs once at launch, before this process has created any meeting row of its
    /// own, so it can never touch a session this launch is about to start — anything
    /// still `.recording` at this point is unconditionally from a prior process life.
    /// The recording is usually still on disk (spec §6): a meeting whose open part has no
    /// audio is re-linked to the unreferenced `system-`/`mic-audio-<stamp>.caf` stamped
    /// within 30 min of that part's start, completed, and transcribed. Meetings the quit
    /// path completed (`endMeetingForQuit`) are transcribed here too, once.
    ///
    /// The transcription hop to main runs after `init` returns, so `transcriptionQueue`
    /// (lazy) is created on that first use; nothing else enqueues these meetings at launch.
    private func reconcileOrphanedRecordingMeetings() {
        guard let store = coreStore else { return }
        // Consumed now, so a meeting whose transcription fails is not retried every launch
        // ("Transcribe again" still offers it).
        let quitEnded = Set(UserDefaults.standard.array(forKey: Self.pendingLaunchTranscriptionKey) as? [Int64] ?? [])
        UserDefaults.standard.removeObject(forKey: Self.pendingLaunchTranscriptionKey)
        CoreMemoryStore.accessQueue.async { [weak self] in
            // Provisional live-transcript rows nothing can use any more (older than a day,
            // orphaned, or replaced by the real rows).
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            store.purgeStaleLiveSegments(nowUnixMs: nowMs)
            let recent = store.recentMeetings(limit: 200)
            var jobs: [MeetingTranscriptionQueue.Job] = []
            var referenced: Set<String>?
            let files = (try? FileManager.default.contentsOfDirectory(atPath: SpikePaths.root.path)) ?? []
            for meeting in recent where meeting.status == .recording {
                let open = StrandedAudioMatch.openPart(store.meetingParts(meetingId: meeting.id) ?? [])
                // A continued meeting keeps part 1's path on the row, so ask the open part.
                let hasAudio = (open.map(\.audioPath) ?? meeting.audioPath) != nil
                if referenced == nil, !hasAudio {
                    referenced = StrandedAudioMatch.referencedNames(paths: recent.flatMap { m in
                        [m.audioPath] + (store.meetingParts(meetingId: m.id) ?? []).map(\.audioPath)
                    })
                }
                let start = Date(timeIntervalSince1970: Double(open?.startUnixMs ?? meeting.startUnixMs) / 1000)
                guard !hasAudio, let name = StrandedAudioMatch.audioFileName(meetingStart: start, fileNames: files,
                                                                              referenced: referenced ?? []) else {
                    store.completeMeeting(id: meeting.id, endUnixMs: nowMs, audioPath: meeting.audioPath)
                    // Audio already linked: transcribe it unless that part already landed.
                    if let linked = open?.audioPath ?? meeting.audioPath, !(open?.transcribed ?? false) {
                        MeetingContinuation.log.notice("meeting \(meeting.id): completed interrupted recording, transcribing its linked audio")
                        jobs.append(.init(meetingId: meeting.id, partIndex: open?.partIndex ?? 1, audioPath: linked, notes: meeting.notes ?? ""))
                    } else {
                        MeetingContinuation.log.notice("meeting \(meeting.id): completed interrupted recording with no audio to transcribe")
                    }
                    continue
                }
                let url = SpikePaths.audioFile(name: name)
                referenced?.formUnion(StrandedAudioMatch.referencedNames(paths: [url.path]))
                let endMs = StrandedAudioMatch.recordingEnd(of: url).map { Int64($0.timeIntervalSince1970 * 1000) } ?? nowMs
                MeetingContinuation.completeRecording(store: store, meetingId: meeting.id, partIndex: open?.partIndex,
                                                      continued: false, endUnixMs: endMs, audioPath: url.path)
                MeetingContinuation.log.notice("meeting \(meeting.id): re-linked stranded recording \(name, privacy: .public)")
                jobs.append(.init(meetingId: meeting.id, partIndex: open?.partIndex ?? 1, audioPath: url.path, notes: meeting.notes ?? ""))
            }
            for id in quitEnded where !jobs.contains(where: { $0.meetingId == id }) {
                guard let meeting = store.getMeeting(id: id), meeting.status == .completed,
                      let end = meeting.endUnixMs, nowMs - end < 86_400_000 else {
                    MeetingContinuation.log.notice("meeting \(id): quit-marked but not completed or older than a day; not transcribed (Transcribe again can)")
                    continue
                }
                let open = StrandedAudioMatch.openPart(store.meetingParts(meetingId: id) ?? [])
                let transcribed = open.map(\.transcribed) ?? (meeting.transcriptPath != nil)
                guard !transcribed, let path = open.map(\.audioPath) ?? meeting.audioPath else {
                    MeetingContinuation.log.notice("meeting \(id): quit-marked; already transcribed or no audio, nothing to do")
                    continue
                }
                jobs.append(.init(meetingId: id, partIndex: open?.partIndex ?? 1, audioPath: path, notes: meeting.notes ?? ""))
            }
            guard !jobs.isEmpty else { return }
            DispatchQueue.main.async {
                guard let self else { return }
                for job in jobs where job.meetingId != self.processingMeetingId {
                    self.transcribePart(meetingId: job.meetingId, partIndex: job.partIndex, audioPath: job.audioPath, notes: job.notes)
                }
            }
        }
    }
}

extension AppState {
    /// Which device a row came from (docs/superpowers/specs/2026-07-30-timeline-device-attribution-design.md).
    /// Content sync merges peer devices' rows into the same store, so every surface
    /// that shows a row labels it the same way: the device's synced name, "This Mac",
    /// or a short id for a device this Mac hasn't seen a name for.
    func deviceLabel(for deviceId: String) -> String {
        if let matched = syncState.devices.first(where: { $0.publicKey == deviceId }),
           let name = DeviceDisplayName.name(matched.name, platform: matched.platform) {
            return name
        }
        if deviceId == self.deviceId {
            return String(localized: "This Mac")
        }
        if deviceId == "spike-device" {
            return String(localized: "Unknown device")
        }
        return String(localized: "Device \(deviceId.prefix(6))")
    }
}

// MARK: - Away Mode

extension AppState {
    /// Approved sync devices' ids. Empty until the device list loads.
    var approvedDeviceIds: Set<String> {
        Set(syncState.devices.filter { $0.status == "approved" }.map(\.publicKey))
    }

    private var awayDeviceRole: AwayDeviceRole {
        AwayDevice.role(awayId: awaySync.deviceId, ownId: deviceId, approved: approvedDeviceIds)
    }

    /// Sync is running, or was set up on this Mac (its group key is kept while sync is signed out,
    /// offline or not yet resumed at launch, so a brief non-ready status never lifts the gate).
    /// The keychain is read at most this often (`syncEnrolledCache`).
    static let syncEnrolledCacheSeconds: TimeInterval = 5

    private var isSyncEnrolled: Bool {
        if case .ready = syncState.status { return true }
        let now = Date()
        if let cached = syncEnrolledCache, now.timeIntervalSince(cached.at) < Self.syncEnrolledCacheSeconds {
            return cached.enrolled
        }
        let enrolled = (try? SyncKeychain.loadGroupKey()) != nil
        syncEnrolledCache = (enrolled, now)
        return enrolled
    }

    /// Away Mode takes prompts and joins on this Mac: on, and this is the Away device, no device holds the
    /// choice yet (until the claim settles), or sync isn't set up here (a lone Mac keeps today's behavior).
    var awayRunsHere: Bool {
        AwayDevice.runsHere(enabled: awayMode.enabled, enrolled: isSyncEnrolled, role: awayDeviceRole, removed: syncState.removedFromSync)
    }

    /// Tells the Away device this Mac is attending `m`: adds this Mac's marker and pushes it soon.
    /// Does nothing on the Away device itself, which has no one to stand aside for, nor on any Mac
    /// that runs Away Mode (a lone Mac, or one before the claim): its own join's call would mark it.
    func noteAttending(_ m: QualifyingMeeting) {
        guard AwayDevice.writesAttendingMark(runsHere: awayRunsHere, role: awayDeviceRole) else { return }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        awaySync.addMark(AwayMark(title: m.title, startMs: Int64(m.startDate.timeIntervalSince1970 * 1000), atMs: nowMs),
                         ownId: deviceId, nowMs: nowMs)
        settingsSyncCoordinator.requestRoundSoon()
    }

    /// Decides, for one meeting, whether "Don't join this one for me" is offered and which way it reads:
    /// nil hides it, false offers the skip, true offers the undo. Reads the sync role once, so a list of
    /// rows asks the keychain once. `inAlert` is the meeting alert, which offers it only off the Away device.
    /// Never for a detected meeting, nor one that has ended (a synced one counts until two hours after its start).
    func awaySkipResolver(inAlert: Bool = false, now: Date = Date()) -> (QualifyingMeeting) -> Bool? {
        let enrolled = isSyncEnrolled
        let role = awayDeviceRole
        let shown = inAlert ? AwayDevice.showsSkipInAlert(enrolled: enrolled, role: role) : AwayDevice.showsSkip(enrolled: enrolled, role: role)
        guard shown else { return { _ in nil } }
        let syncedIds = Set(syncedMeetings.map(\.id))
        let own = deviceId
        let nowMs = Int64(now.timeIntervalSince1970 * 1000)
        return { [awaySync] m in
            guard m.source != .detected,
                  AwayDevice.skipOffered(start: m.startDate, end: m.endDate, synced: syncedIds.contains(m.id), now: now) else { return nil }
            return awaySync.isSkipped(title: m.title, startMs: Int64(m.startDate.timeIntervalSince1970 * 1000), ownId: own, nowMs: nowMs)
        }
    }

    /// Flips "Don't join this one for me" for `m` and pushes it soon. Returns the new state (true: skipped).
    /// The other devices read it on their next settings round, so the Away device stands aside for `m`.
    @discardableResult
    func toggleAwaySkip(for m: QualifyingMeeting) -> Bool {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let skipped = awaySync.toggleSkip(title: m.title, startMs: Int64(m.startDate.timeIntervalSince1970 * 1000), ownId: deviceId, nowMs: nowMs)
        settingsSyncCoordinator.requestRoundSoon()
        return skipped
    }

    /// A meeting that another device synced, started from Today: the Mac records it as a plain meeting
    /// (a synced row never starts a calendar recording), but this Mac is attending it all the same.
    func noteSyncedMeetingStarted(id: String) {
        guard activeMeetingId == nil, !isStartingMeeting,
              !allUpcomingMeetings.contains(where: { $0.id == id }),
              let m = syncedMeetings.first(where: { $0.id == id }),
              AwayAttendingWriter.recordingInWindow(now: Date(), start: m.startDate, end: m.endDate, synced: true) else { return }
        noteAttending(m)
    }

    /// A detected Zoom call: find its meeting now, and while the call is live with no marker written
    /// (the call began more than 10 minutes early, or the calendar has not loaded) look again every 30 s.
    /// Nothing on a Mac that runs Away Mode: the call may be its own Away join (`noteAttending`).
    func trackZoomCallForAway(_ detected: QualifyingMeeting) {
        zoomCallMarkTask?.cancel()
        guard AwayDevice.writesAttendingMark(runsHere: awayRunsHere, role: awayDeviceRole) else { return }
        let bundleID = detected.appBundleID
        zoomCallMarkTask = Task { @MainActor [weak self] in
            var written = false
            while !Task.isCancelled {
                guard let self, AwayDevice.writesAttendingMark(runsHere: self.awayRunsHere, role: self.awayDeviceRole) else { return }
                if let m = AwayAttendingWriter.meetingForZoomCall(now: Date(), local: self.allUpcomingMeetings, synced: self.syncedMeetings) {
                    self.noteAttending(m)
                    written = true
                }
                guard AwayAttendingWriter.shouldKeepTrying(markWritten: written, callLive: self.meetingHeuristicDetector.isCallLive(bundleID: bundleID)) else { return }
                try? await Task.sleep(nanoseconds: UInt64(AwayAttendingWriter.retryInterval * 1_000_000_000))
            }
        }
    }

    /// The other Mac that runs Away Mode, for the line in Settings. Nil on a Mac not enrolled in sync and
    /// when no other device holds the choice.
    var awayRunsOnLabel: String? {
        // A Mac removed from sync shows why Away Mode is paused instead; its idea of the other Mac is stale.
        guard isSyncEnrolled, !syncState.removedFromSync, case let .other(id) = awayDeviceRole else { return nil }
        return deviceLabel(for: id)
    }

    /// What turning Away Mode on from Settings needs first. Nil on a Mac not enrolled in sync, which just turns on.
    var awayEnableDecision: AwayEnableDecision? {
        AwayDevice.enableDecision(enrolled: isSyncEnrolled, roundCompleted: awaySettingsRoundCompleted,
                                  awayId: awaySync.deviceId, ownId: deviceId, approved: approvedDeviceIds)
    }

    /// Turning Away Mode on waits for a settings round first (`awayEnableDecisionAfterPull`).
    var awayEnablePullsFirst: Bool {
        AwayDevice.pullsBeforeEnable(enrolled: isSyncEnrolled, roundCompleted: awaySettingsRoundCompleted)
    }

    /// `awayEnableDecision`, after pulling the current choice first on an enrolled Mac that has not completed a
    /// settings round this launch (up to `LiveAwayEnvironment.syncLimitSeconds`), so turning Away Mode on never
    /// takes the Away device from a choice this Mac has not seen.
    func awayEnableDecisionAfterPull() async -> AwayEnableDecision? {
        if awayEnablePullsFirst {
            _ = await syncSettingsWithinLimit()
        }
        return awayEnableDecision
    }

    /// The Away Mode switch in Settings. Turning on asks first only when another Mac runs Away Mode; turning off never
    /// changes the choice. On an enrolled Mac with no settings round yet this launch, the current choice is pulled
    /// first (up to 15 s). Each change starts a new attempt, so switching off during the pull wins over the pending
    /// switch-on, and clears an unanswered move question.
    func setAwayFromSettings(_ on: Bool) {
        awayEnableAttempt += 1
        guard on else {
            awayMoveAsk = nil
            awayMode.enabled = false
            return
        }
        // Removed from sync (#1328): keep the user's switch, but claim nothing. A claim made here would reach the other
        // devices only after this Mac is approved again, and could then take the choice from the Mac that holds it.
        guard !syncState.removedFromSync else {
            awayMoveAsk = nil
            awayMode.enabled = true
            return
        }
        guard awayEnablePullsFirst else { return enableAwayFromSettings(awayEnableDecision) }
        let attempt = awayEnableAttempt
        Task { @MainActor [weak self] in
            guard let self else { return }
            let decision = await self.awayEnableDecisionAfterPull()
            guard attempt == self.awayEnableAttempt else { return }
            self.enableAwayFromSettings(decision)
        }
    }

    private func enableAwayFromSettings(_ decision: AwayEnableDecision?) {
        switch decision {
        case nil, .alreadyThis?: awayMode.enabled = true
        case .claim?:
            claimAwayDevice()
            awayMode.enabled = true
        case .askToMove(let id)?: awayMoveAsk = id
        }
    }

    /// The answer to "Move it to this Mac?". Move claims the Away device and turns Away Mode on; Cancel leaves it off.
    func answerAwayMove(_ move: Bool) {
        guard awayMoveAsk != nil else { return }
        awayMoveAsk = nil
        guard move else { return }
        claimAwayDevice()
        awayMode.enabled = true
    }

    /// `syncNow()`, or false after `LiveAwayEnvironment.syncLimitSeconds`. A round past the limit finishes in the background.
    func syncSettingsWithinLimit() async -> Bool {
        let sync = settingsSyncCoordinator
        let once = AwayResumeOnce()
        let limit = LiveAwayEnvironment.syncLimitSeconds
        return await withCheckedContinuation { (continuation: CheckedContinuation<Bool, Never>) in
            // Unstructured on purpose: a task group would wait for the round however long it hangs.
            Task { @MainActor in
                let ok = await sync.syncNow()
                if once.claim() { continuation.resume(returning: ok) }
            }
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: UInt64(limit * 1_000_000_000))
                if once.claim() {
                    LiveAwayEnvironment.log.notice("away settings round timed out; continuing")
                    continuation.resume(returning: false)
                }
            }
        }
    }

    /// The first caller wins; main actor only.
    @MainActor final class AwayResumeOnce {
        private var done = false
        func claim() -> Bool {
            guard !done else { return false }
            done = true
            return true
        }
    }

    /// Makes this Mac the Away device (a chosen move, or the first choice) and pushes it soon. Turning
    /// Away Mode off never clears the choice.
    func claimAwayDevice() {
        awayMoveAsk = nil
        // Removed from sync: see `setAwayFromSettings`.
        guard !syncState.removedFromSync else { return }
        awaySync.claim(by: deviceId)
        settingsSyncCoordinator.requestRoundSoon()
    }

    /// Claims the Away device for this Mac when Away Mode is on and no device holds it, once a
    /// settings round has pulled the current choice. Two Macs claiming at once settle on the next
    /// round's pulled value (last writer wins); the other one then reads `.other`.
    func claimAwayDeviceIfNeeded() {
        guard AwayDevice.shouldClaim(enabled: awayMode.enabled, roundCompleted: awaySettingsRoundCompleted, role: awayDeviceRole,
                                     removed: syncState.removedFromSync) else { return }
        awayMoveAsk = nil
        awaySync.claim(by: deviceId)
        settingsSyncCoordinator.requestRoundSoon()
    }

    /// Joining reads Zoom's window (`ZoomMeetingReader`) to confirm the mic and camera are off.
    /// On in all builds since the manual pass (docs/superpowers/plans/2026-10-27-away-mode-manual-pass.md).
    static let awayZoomJoinEnabled = true

    /// The live `AwayEnvironment`: this Mac, Zoom, and AppState's own capture.
    final class LiveAwayEnvironment: AwayEnvironment {
        private unowned let app: AppState
        private let reader: ZoomStateReading = LiveZoomStateReader()
        let chat: ZoomChatPosting = ZoomChatPoster()
        let leaver: ZoomLeaving = ZoomLeaver()
        /// The meeting this environment started, so `endCapture` never ends another recording.
        private var meetingId: Int64?

        init(app: AppState) { self.app = app }

        var now: Date { Date() }
        var isScreenLocked: Bool {
            let session = CGSessionCopyCurrentDictionary() as? [String: Any]
            return session?["CGSSessionScreenIsLocked"] as? Bool ?? false
        }
        var isAccessibilityTrusted: Bool { AXIsProcessTrusted() }
        var isMicInUse: Bool { MeetingHeuristicDetector.isMicrophoneInUse() }
        var isRecording: Bool {
            app.isRecordingNow
        }
        var profileName: String { app.profile.name }
        var deviceStatus: AwayDeviceStatus { AwayDeviceStatus.of(enrolled: app.isSyncEnrolled, role: app.awayDeviceRole) }

        func open(_ url: URL) -> Bool {
            guard AppState.awayZoomJoinEnabled else { return false }
            return NSWorkspace.shared.open(url)
        }

        func zoomState() -> ZoomWindowState { reader.currentState() }

        /// `startCapture(for:)` returns before its row lands; wait for this start to finish.
        /// A refused or superseded start (the generation moved on) is nil.
        func startCapture(_ m: QualifyingMeeting) async -> Int64? {
            let generation = app.captureGeneration + 1
            app.startCapture(for: m, trigger: .away)
            while app.isStartingMeeting, app.captureGeneration == generation {
                try? await Task.sleep(nanoseconds: 250_000_000)
            }
            guard app.captureGeneration == generation else { return nil }
            meetingId = app.activeMeetingId
            // Continued into an existing meeting (an earlier recording of it): that row is never Away's to forget.
            continuedExisting = app.activeMeetingIsContinued
            app.awayNoticePendingMeetingId = meetingId
            return meetingId
        }

        /// Whether this capture continued an existing meeting row.
        private var continuedExisting = false

        func noticePosted() {
            app.releaseAwayNoticeHold()
        }

        func captureAudio() -> AwayCaptureAudio {
            AwayCaptureAudio.of(
                ours: meetingId != nil && app.activeMeetingId == meetingId,
                startBegan: app.audioStartBegan,
                startFinished: !app.isStartingMeeting,
                systemActive: app.audio.systemAudioActive,
                arrived: app.audio.systemAudioArrived,
                degraded: app.audio.degradedReason != nil,
                paused: app.audio.isPaused
            )
        }

        func captureEnded() -> Bool {
            guard let meetingId else { return false }
            return app.activeMeetingId != meetingId
        }

        func endCapture() {
            if let meetingId, app.activeMeetingId == meetingId { app.endActiveMeetingIfNeeded() }
            meetingId = nil
            // A capture kept for any other reason (its audio failed, it was removed) is transcribed as usual.
            app.releaseAwayNoticeHold()
        }

        func endCaptureUnannounced() -> Bool {
            guard let meetingId else { return false }
            self.meetingId = nil
            if app.endActiveMeetingUnannounced(meetingId: meetingId) {
                app.awayNoticePendingMeetingId = nil
                return true
            }
            // Already ended while the notice was posted: its part was held, so delete it unheard.
            if app.discardHeldAwayTranscription(meetingId: meetingId) { return true }
            // Neither: still starting, or a part that never had audio.
            app.releaseAwayNoticeHold()
            return false
        }

        func forgetCapture(meetingId: Int64) async -> Bool {
            // An earlier recording's row that Away continued into, or a recording that continued into it since: the
            // user's, never forgotten here.
            guard let store = app.coreStore, !continuedExisting, app.activeMeetingId != meetingId else { return false }
            if app.lastEndedCalendarMeeting?.meetingId == meetingId { app.lastEndedCalendarMeeting = nil }
            if app.lastEndedMeetingNotes?.id == meetingId { app.lastEndedMeetingNotes = nil }
            let result = await withCheckedContinuation { (done: CheckedContinuation<MeetingLifecycle.ForgetResult, Never>) in
                MeetingLifecycle.forgetMeeting(store: store, meetingId: meetingId) { done.resume(returning: $0) }
            }
            guard result != .failed else {
                Self.log.error("away couldn't forget unannounced capture: meeting \(meetingId, privacy: .public); kept with no audio")
                return false
            }
            Self.log.notice("away forgot unannounced capture: meeting \(meetingId, privacy: .public) result=\(String(describing: result), privacy: .public)")
            app.clearSummaryFailure(meetingId: meetingId)
            MeetingLifecycle.postMeetingsChanged([meetingId])
            return true
        }

        func insertMissedMeeting(_ m: QualifyingMeeting) async -> Int64? {
            guard let store = app.coreStore else { return nil }
            let row = CoreNewMeeting(
                deviceId: app.deviceId,
                startUnixMs: Int64(m.startDate.timeIntervalSince1970 * 1000),
                endUnixMs: Int64(m.endDate.timeIntervalSince1970 * 1000),
                title: m.title,
                attendees: m.attendees,
                trigger: .away,
                audioPath: nil,
                status: .completed
            )
            let details = m.attendeeDetails
            return await AppState.onAccessQueue {
                let id = store.insertMeeting(row)
                if let id, !details.isEmpty { store.setMeetingAttendeeDetails(meetingId: id, attendees: details) }
                return id
            }
        }

        func setOutcome(meetingId: Int64, outcome: AwayOutcome, at: Date) async {
            guard let store = app.coreStore else { return }
            _ = await AppState.onAccessQueue { store.setMeetingAwayOutcome(meetingId: meetingId, outcome: outcome, at: at) }
        }

        func recordFollowup(_ req: AwayFollowupRequest) async {
            guard let store = app.coreStore else { return }
            _ = await AppState.onAccessQueue { store.recordAwayFollowup(req) }
        }

        func sleep(seconds: Double) async {
            try? await Task.sleep(nanoseconds: UInt64(seconds * 1_000_000_000))
        }

        /// The longest a forced round holds up the grace, join or in-meeting loop.
        static let syncLimitSeconds: Double = 15
        /// How long a discard waits (in the background) for the capture to stop and its processing to finish.
        static let discardWaitSeconds: Double = 10 * 60
        /// How long the meeting must stay idle in a row before it is forgotten.
        static let discardSettleSeconds: Double = 2
        static let log = Logger(subsystem: Bundle.main.bundleIdentifier ?? "Whimbrel", category: "away-mode")

        /// `syncNow()`, or false after `syncLimitSeconds`. A round past the limit finishes in the background.
        func syncSettings() async -> Bool {
            await app.syncSettingsWithinLimit()
        }

        func standAside(_ m: QualifyingMeeting) -> AwayStandAside? {
            app.awaySync.standAside(
                title: m.title, startMs: Int64(m.startDate.timeIntervalSince1970 * 1000),
                ownId: app.deviceId, nowMs: Int64(Date().timeIntervalSince1970 * 1000)
            )
        }

        /// Schedules the forget and returns at once (true), so the coordinator is free for the next meeting. In the
        /// background: waits for the capture to stop and its transcription, naming and summary to finish, then forgets
        /// the meeting as "Forget meeting" does (a tombstone, so other devices drop the row; its files go too). Still
        /// busy at the limit, a new recording continued into the row meanwhile, or the forget fails: keeps the
        /// recording, marked left-for-another-device.
        /// Never for a capture that continued an earlier meeting entry (#1327): forgetting it would delete that
        /// recording, its transcript and summary, on every device. Kept; the coordinator marks it left for another device.
        func discardCapture(meetingId: Int64) async -> Bool {
            guard let store = app.coreStore, !continuedExisting else {
                if continuedExisting { Self.log.notice("away discard skipped: meeting \(meetingId, privacy: .public) continued an earlier one; kept") }
                return false
            }
            // At once, so a recording started meanwhile (the user in the meeting here) never continues into this row.
            if app.lastEndedCalendarMeeting?.meetingId == meetingId { app.lastEndedCalendarMeeting = nil }
            if app.lastEndedMeetingNotes?.id == meetingId { app.lastEndedMeetingNotes = nil }
            Task { @MainActor [weak app = self.app] in
                // `endMeeting` clears `activeMeetingId` and queues the transcription (`mediaBusyMeetingIds`) in one
                // main-actor turn, and a stop during a start keeps `isStartingMeeting` set, so there is no gap there.
                // Naming and the summary run after the queue drops the meeting; `processingMeetingId` covers them,
                // set again on a main-queue hop, so the meeting must stay idle for `discardSettleSeconds` in a row.
                let deadline = Date().addingTimeInterval(Self.discardWaitSeconds)
                var idleSince: Date?
                var settled = false
                var reused = false
                while Date() < deadline {
                    guard let app else { return }
                    if app.activeMeetingId == meetingId {
                        // A new recording continued into this meeting (`MeetingContinuation`): it is the user's now.
                        reused = true
                        break
                    }
                    if app.isStartingMeeting || app.mediaBusyMeetingIds.contains(meetingId) {
                        idleSince = nil
                    } else if let since = idleSince {
                        if Date().timeIntervalSince(since) >= Self.discardSettleSeconds { settled = true; break }
                    } else {
                        idleSince = Date()
                    }
                    try? await Task.sleep(nanoseconds: 250_000_000)
                }
                guard let app else { return }
                guard settled else {
                    let why = reused ? "continued by a new recording" : "still recording or processing"
                    Self.log.error("away discard skipped: meeting \(meetingId, privacy: .public) \(why, privacy: .public); kept")
                    _ = await AppState.onAccessQueue { store.setMeetingAwayOutcome(meetingId: meetingId, outcome: .userJoinedElsewhere, at: Date()) }
                    return
                }
                if app.lastEndedCalendarMeeting?.meetingId == meetingId { app.lastEndedCalendarMeeting = nil }
                if app.lastEndedMeetingNotes?.id == meetingId { app.lastEndedMeetingNotes = nil }
                MeetingLifecycle.forgetMeeting(store: store, meetingId: meetingId) { [weak app] result in
                    Self.log.notice("away discard: meeting \(meetingId, privacy: .public) result=\(String(describing: result), privacy: .public)")
                    if result == .failed {
                        CoreMemoryStore.accessQueue.async {
                            _ = store.setMeetingAwayOutcome(meetingId: meetingId, outcome: .userJoinedElsewhere, at: Date())
                        }
                    } else {
                        // As the Library and the options menu do: a forgotten meeting keeps no summary failure.
                        app?.clearSummaryFailure(meetingId: meetingId)
                        MeetingLifecycle.postMeetingsChanged([meetingId])
                    }
                }
            }
            return true
        }
    }
}

enum RestartBlock { case recording, missing }

extension AppState {
    /// Shared by the "Update ready" banner and Settings → General. Returns why it did not
    /// restart, or nil when the relaunch helper was started (or a failure was only logged).
    func restartIntoUpdate(_ update: UpdateChecker.DownloadedUpdate) -> RestartBlock? {
        guard activeMeetingId == nil else { return .recording }
        // The staged update lives under FileManager.default.temporaryDirectory (see
        // UpdateChecker.download()), which macOS's periodic cleaner can reap during a
        // long-running session. A user could click "Restart Now" days after seeing
        // "Later" on a path that no longer exists, which would otherwise make the
        // relaunch helper's `ditto` fail mid-swap, after the old app is already renamed
        // aside. Bail out before spawning anything or terminating this process.
        guard FileManager.default.fileExists(atPath: update.appPath.path) else {
            Logger(subsystem: "com.mpointer.kestrel", category: "shell").error("restartIntoUpdate: staged update at \(update.appPath.path, privacy: .public) no longer exists, aborting restart")
            return .missing
        }
        guard let helperPath = Bundle.main.path(forResource: "RelaunchHelper", ofType: "sh") else { return nil }
        let process = Process()
        process.executableURL = URL(fileURLWithPath: "/bin/sh")
        process.arguments = [
            helperPath,
            String(ProcessInfo.processInfo.processIdentifier),
            update.appPath.path,
            Bundle.main.bundleURL.path,
        ]
        do {
            try process.run()
            NSApp.terminate(nil)
        } catch {
            Logger(subsystem: "com.mpointer.kestrel", category: "shell").error("restartIntoUpdate: failed to launch RelaunchHelper: \(error.localizedDescription, privacy: .public)")
        }
        return nil
    }
}

/// Recording notices shown in notifications, from the String Catalog.
enum StatusMenuCopy {
    static var lowDiskStart: String { String(localized: "Whimbrel didn't start recording: less than 5 GB free on this Mac.") }
    static var checkInWarning: String { String(localized: "Still recording? Whimbrel stops in 5 minutes unless you choose Keep recording.") }
    static func forcedStop(durationCap: Bool, saved: Bool) -> String {
        switch (durationCap, saved) {
        case (true, true): String(localized: "Whimbrel stopped recording: 6-hour limit reached. The recording was saved.")
        case (true, false): String(localized: "Whimbrel stopped recording: 6-hour limit reached.")
        case (false, true): String(localized: "Whimbrel stopped recording: less than 2 GB free. The recording was saved.")
        case (false, false): String(localized: "Whimbrel stopped recording: less than 2 GB free.")
        }
    }
}

// MARK: - Storage (Settings → Storage, low-disk notice)

extension AppState {
    /// Settings → Capture & privacy, where Storage lives, with Free up space showing.
    func openFreeUpSpace() {
        pendingSettingsSection = .capture
        showFreeUpSpace = true
        NSApp.activate(ignoringOtherApps: true)
        openSettingsWindow?()
    }

    /// At launch, then daily: warns (once a day) when the data folder's or the media folder's
    /// volume has under 10 GB free. Warns only; recording isn't blocked.
    func startLowDiskChecks() {
        let check = { [weak self] in
            guard let self else { return }
            let media = self.mediaSettings.folderURL
            DispatchQueue.global(qos: .utility).async {
                let low = StorageFootprint.lowDiskVolumes(dataRoot: SpikePaths.root, mediaFolder: media)
                guard !low.isEmpty else { return }
                Self.lowDiskLog.notice("low disk: \(low.map { "\($0.name) \($0.freeBytes)" }.joined(separator: ", "), privacy: .public)")
                LowDiskNotice.postIfDue(low)
            }
        }
        check()
        lowDiskTimer = Timer.scheduledCoalescedTimer(withTimeInterval: 24 * 60 * 60, repeats: true) { _ in check() }
    }

    fileprivate static let lowDiskLog = Logger(subsystem: "com.mpointer.kestrel", category: "storage")
}

// MARK: - Hosted model defaults (core/api::model_defaults)

extension AppState {
    /// Puts the store's cached defaults in force and re-reads the hosted models against
    /// them, then fetches defaults.json a minute after launch and once a day. The fetch
    /// holds a store for up to about 20 s, so it runs on a connection of its own, off both
    /// store lanes. A user's pick clears core's "isn't available" note for that provider.
    func startModelDefaults() {
        guard let store = coreStore else { return }
        routing.hostedModelChosen = { [weak self] provider in
            CoreMemoryStore.accessQueue.async {
                store.clearModelUnavailable(provider: provider)
                DispatchQueue.main.async { self?.refreshModelNotes() }
            }
        }
        CoreMemoryStore.accessQueue.async { [weak self] in
            store.loadModelDefaults()
            let notes = store.modelUnavailableNotes()
            DispatchQueue.main.async {
                self?.routing.resolveHostedDefaults()
                self?.routing.modelUnavailableNotes = notes
            }
        }
        modelDefaultsTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(60))
            while !Task.isCancelled {
                let refreshed = await Self.refreshModelDefaultsOffLanes(primary: store)
                if refreshed { self?.routing.resolveHostedDefaults() }
                try? await Task.sleep(for: .seconds(24 * 60 * 60))
            }
        }
    }

    /// Re-reads core's "isn't available" notes for Settings → AI Providers.
    func refreshModelNotes() {
        guard let store = coreStore else { return }
        CoreMemoryStore.accessQueue.async { [weak self] in
            let notes = store.modelUnavailableNotes()
            DispatchQueue.main.async { self?.routing.modelUnavailableNotes = notes }
        }
    }

    /// One defaults.json fetch on a short-lived connection of its own, so neither store
    /// lane waits on the network. True when a usable file was cached and put in force.
    private nonisolated static func refreshModelDefaultsOffLanes(primary: CoreMemoryStore) async -> Bool {
        let own = CoreMemoryStore.accessQueue.sync { CoreMemoryStore(secondaryTo: primary, path: SpikePaths.database) }
        guard let own else { return false }
        return await Task.detached(priority: .utility) { own.refreshModelDefaults() }.value
    }
}


/// What Home's Apps and Dates chips narrow a Library search to. A bound of 0 means none; an app with no
/// bounds searches the last 30 days (the core's rule). `appName` and `dateLabel` are for the line that shows it.
struct LibraryCaptureFilter: Equatable {
    var appId: String?
    var startUnixMs: Int64 = 0
    var endUnixMs: Int64 = 0
    /// A person from recent meetings: meetings they attended, and captures whose text mentions the name.
    var person: String?
    var appName: String?
    var dateLabel: String?
}
