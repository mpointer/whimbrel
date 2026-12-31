import SwiftUI
import WhimbrelUI

enum MeetingPageTab: String, CaseIterable, Identifiable {
    case notes = "Notes"
    case transcript = "Transcript"
    var id: String { rawValue }
    var title: String { self == .notes ? String(localized: "Notes") : String(localized: "Transcript") }
}

/// Next `order_index` for a newly-inserted action item. `list_meeting_action_items`
/// orders by `order_index ASC` with no secondary tiebreaker, and `delete_meeting_action_item`
/// never resequences the rows left behind -- so reusing `existing.count` after a
/// mid-list delete can collide with a surviving row's `order_index` (e.g. rows at
/// [0,1,2], delete the one at 1, survivors are [0,2] but `.count` is 2 -- colliding with
/// the surviving row already at 2, an undefined SQLite tie-break on next reload). Pure
/// and testable, same reasoning as `regenerationNeedsConflictPrompt`.
func nextActionItemOrderIndex(existing: [CoreMeetingActionItem]) -> Int64 {
    (existing.map(\.orderIndex).max() ?? -1) + 1
}

/// Merges a persisted `meeting_note_draft` with local editable-field state that hasn't
/// autosaved yet. Local state (`summaryDraftText`/etc.) updates synchronously on every
/// keystroke; only the STORE WRITE that mirrors it into `persisted` is debounced
/// (~1.5s). Without this, a fast "type an edit, immediately click Regenerate" sequence
/// could land inside that debounce window: `regenerationNeedsConflictPrompt` would see
/// a stale `persisted` (still nil, or without the newest keystrokes) and silently skip
/// the conflict prompt, letting the regeneration overwrite the just-typed edit with no
/// prompt and no way to recover it. Comparing local values against the pre-regeneration
/// generated content (rather than trusting `persisted` alone) closes that race
/// regardless of timing. Pure and testable.
func mergeUnsavedEditsIntoDraft(
    persisted: CoreMeetingNoteDraft?,
    meetingId: Int64,
    localSummary: String, generatedSummary: String?,
    localDecisions: [String], generatedDecisions: [String],
    localOpenQuestions: [String], generatedOpenQuestions: [String]
) -> CoreMeetingNoteDraft? {
    let summaryOverride = localSummary != (generatedSummary ?? "") ? localSummary : persisted?.summaryEdited
    let decisionsOverride = localDecisions != generatedDecisions ? localDecisions : persisted?.decisionsEdited
    let openQuestionsOverride = localOpenQuestions != generatedOpenQuestions ? localOpenQuestions : persisted?.openQuestionsEdited
    guard summaryOverride != nil || decisionsOverride != nil || openQuestionsOverride != nil else { return persisted }
    return CoreMeetingNoteDraft(
        meetingId: meetingId, summaryEdited: summaryOverride, decisionsEdited: decisionsOverride,
        openQuestionsEdited: openQuestionsOverride, personalNotes: persisted?.personalNotes,
        lastEditedUnixMs: persisted?.lastEditedUnixMs ?? 0, lastRegeneratedSeenUnixMs: persisted?.lastRegeneratedSeenUnixMs
    )
}

/// True when at least one action item shows evidence of real user interaction -- a
/// user-added item, one marked complete, or one whose text/order was touched after
/// creation (a freshly-seeded `source == "generated"` row has `updatedUnixMs ==
/// createdUnixMs`; any text edit, completion toggle, or reorder bumps `updatedUnixMs`).
/// Mirrors `regenerationNeedsConflictPrompt`'s "is there anything a silent regeneration
/// could actually clobber" reasoning, but for action items rather than the summary/
/// decisions/open-questions draft -- see `regenerate()`'s use of this alongside that
/// function to decide whether a regeneration needs the conflict prompt. Deliberately
/// over-triggers on a pure reorder with no other change (nothing in the row model
/// distinguishes "reordered only" from "text edited") -- conservative by design, since
/// the alternative risks silently dropping real user work, which must never happen
/// silently. Pure and testable.
func actionItemsHaveUserInteraction(existing: [CoreMeetingActionItem]) -> Bool {
    existing.contains { $0.source == "user" || $0.completed || $0.updatedUnixMs != $0.createdUnixMs }
}

/// FR-MTG-5: the window shown when opening a meeting from Timeline. Fetches the
/// meeting fresh by id (see `CoreMemoryStore.getMeeting(id:)`) rather than relying on
/// a value passed in at window-open time — this is what lets returning to this window
/// later show a summary regenerated in the meantime, and what lets an old meeting well
/// outside any "recent" window still be opened directly. Degrades to a plain "not
/// available" message if the meeting can't be found (deleted via retention, or a bad
/// id) rather than a blank or crashing view.
struct MeetingDetailView: View {
    @EnvironmentObject var appState: AppState
    @Environment(\.dismiss) private var dismiss
    @Environment(\.openSettings) var openSettings
    let meetingId: Int64

    @State private var loadedMeeting: CoreMeeting?
    @State private var loadedDraft: CoreMeetingNoteDraft?
    @State private var loadedActionItems: [CoreMeetingActionItem] = []
    @State private var loadedTopic: TopicRef?
    @State private var loadFailed = false

    var body: some View {
        Group {
            if let loadedMeeting {
                MeetingDetailContentView(meeting: loadedMeeting, initialDraft: loadedDraft, initialActionItems: loadedActionItems, topic: loadedTopic, onForgotten: { dismiss() })
            } else if loadFailed {
                Text("This meeting is no longer available.")
                    .font(.whimbrelBody(.callout))
                    .foregroundStyle(Color.whimbrelTextSecondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ProgressView()
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .frame(minWidth: 480, idealWidth: 560, minHeight: 400, idealHeight: 560)
        .navigationTitle(loadedMeeting?.title ?? "Meeting")
        .background(Color.whimbrelBackgroundPage)
        .onAppear { loadMeetingIfNeeded() }
        .onChange(of: appState.processingMeetingId) { old, new in
            guard old == meetingId, new == nil else { return }
            loadedMeeting = nil
            loadMeetingIfNeeded()
        }
        // Forgotten on another device (or otherwise deleted) while open: show "no longer available".
        .onReceive(NotificationCenter.default.publisher(for: MeetingLifecycle.meetingsDidChange)) { _ in
            closeIfMeetingGone()
        }
    }

    private func closeIfMeetingGone() {
        guard loadedMeeting != nil, let store = appState.coreStore else { return }
        let id = meetingId
        CoreMemoryStore.accessQueue.async {
            let gone = store.getMeeting(id: id) == nil
            DispatchQueue.main.async {
                guard gone else { return }
                loadedMeeting = nil
                loadFailed = true
            }
        }
    }

    private func loadMeetingIfNeeded() {
        guard loadedMeeting == nil, !loadFailed else { return }
        guard let store = appState.coreStore else {
            loadFailed = true
            return
        }
        let id = meetingId
        CoreMemoryStore.accessQueue.async {
            let result = store.getMeeting(id: id)
            let draft = store.getMeetingNoteDraft(meetingId: id)
            var items = store.listMeetingActionItems(meetingId: id)
            // Idempotent seed: only inserts rows when none exist yet, so it's safe to
            // run on every load rather than gating on "first time we've seen this meeting".
            if let result, items.isEmpty, !result.summaryActionItems.isEmpty {
                let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
                _ = store.seedMeetingActionItems(meetingId: id, texts: result.summaryActionItems, nowUnixMs: nowMs)
                items = store.listMeetingActionItems(meetingId: id)
            }
            let topic = result == nil ? nil : store.topicForMeeting(meetingId: id)
            DispatchQueue.main.async {
                if let result {
                    loadedMeeting = result
                    loadedDraft = draft
                    loadedActionItems = items
                    loadedTopic = topic
                } else {
                    loadFailed = true
                }
            }
        }
    }
}

/// The actual meeting-detail content, once `meeting` has been loaded — see
/// `MeetingDetailView` above (the window's real, id-based view) for the fetch/loading/
/// not-found wrapper around this. Task 7 (v0.4.0) turned the read-only summary/
/// decisions/open-questions/action-items section into an editable note backed by
/// Task 2's `meeting_note_draft`/`meeting_action_item` tables, with a conflict-resolution
/// prompt when a Regenerate would otherwise clobber structured edits -- everything else
/// here (transcript rendering/reconstruction, copy controls, the existing
/// `regenerate()`/`appState.regenerateMeetingSummary` call itself) is unchanged.
struct MeetingDetailContentView: View {
    @EnvironmentObject var appState: AppState
    let meeting: CoreMeeting
    /// The topic this meeting belongs to, shown as a chip above the title.
    let topic: TopicRef?
    /// The redesigned page's own header carries these; both are nil where the page has no back or no list to return to.
    var onBack: (() -> Void)? = nil
    var onForgotten: (() -> Void)? = nil
    /// This page visit's Ask, torn down when the bar leaves.
    @StateObject var askSession = MeetingAskSession()
    @StateObject var snapshotsModel: MeetingSnapshotsModel

    @State var transcriptText: String?
    @State var transcriptLoadFailed = false
    /// What the library knows about the computer that recorded this meeting, read only when that is not this Mac.
    @State var authorStanding: DeviceStanding?

    /// Whether a summary written here reaches the other devices (#1445).
    var summarySyncs: Bool {
        MeetingSummaryReach.syncs(author: meeting.deviceId, own: appState.deviceId, standing: authorStanding)
    }

    /// Regenerate, Re-summarize and the names banner's update are offered only with a transcript, and only where the
    /// new summary syncs.
    var canRegenerateSummary: Bool { transcriptText != nil && summarySyncs }

    func loadAuthorStanding() {
        let author = meeting.deviceId
        guard author != appState.deviceId, let store = appState.coreStore else { return }
        CoreMemoryStore.accessQueue.async {
            let standing = store.deviceStanding(author)
            DispatchQueue.main.async { authorStanding = standing }
        }
    }

    @State var regeneratedSummary: CoreMeetingSummary?
    @State var selectedProvider: RoutingSettings.Provider = .ollama
    @State var ollamaModel: String = "gemma4:12b"
    @State var selectedHostedModel: String = HostedModelDefaults.resolve(provider: "anthropic", stored: nil)
    @State var isRegenerating = false
    @State var regenerateError: String?
    /// The stored notice that Whimbrel AI was meant to write this summary (loaded from core).
    @State var storedSummaryFallback: CoreSummaryFallback?
    /// A summary would be refused now: the meeting names an excluded client and no local model is on.
    @State var summaryRefusedForExclusion = false
    @State var showRecapSheet = false
    @State var recapSent: CoreRecapSent?
    @State var resummarizeError: String?

    // Task 2's editable-overlay draft + action items (FR-MTG editable-note work), loaded
    // by `MeetingDetailView` alongside the meeting fetch and handed in here as the
    // starting point for this view's own mutable copies below.
    @State var draft: CoreMeetingNoteDraft?
    @State var actionItems: [CoreMeetingActionItem]
    @State var summaryDraftText: String
    @State var decisionsDraftItems: [String]
    @State var openQuestionsDraftItems: [String]

    // Debounced-autosave bookkeeping. Not `ActiveNoteAutosaveController` (Task 6) --
    // that class's `onSave: (String, Int64) -> Bool` closure has to return synchronously
    // from inside a MainActor `Task`, which forces either a main-thread store call or a
    // semaphore block, either way violating the accessQueue.async + main.async
    // requirement below. This reuses its actual pattern instead (cancel-then-debounce via
    // Task, direct state assignment with no extra `MainActor.run` hop per Task 6's fix)
    // adapted to fire real async store writes. Kept as three independent tasks, one per
    // field, so an edit to one section never sends the others' current values back to
    // `saveNoteOverrides` as if they'd also just been edited (see that function's "nil
    // means untouched" contract) -- passing all three every time would wrongly flip
    // sections the user never touched into "edited" state.
    @State var summarySaveTask: Task<Void, Never>?
    @State var decisionsSaveTask: Task<Void, Never>?
    @State var openQuestionsSaveTask: Task<Void, Never>?
    @State var actionItemTextSaveTasks: [Int64: Task<Void, Never>] = [:]

    // Guards `summaryDraftText`'s `.onChange` from re-scheduling a save when THIS view
    // (not the user's keyboard) is the one assigning the value -- e.g. applying a
    // regenerated summary, or "Replace" resetting the draft back to generated content.
    // Without this, that programmatic assignment still fires `.onChange`, which schedules
    // a debounced save that ~1.5s later writes the just-applied generated text back into
    // `summary_edited` as if the user had typed it -- silently undoing "Replace" and
    // minting a spurious "Edited by you" on every regeneration. Decisions/open-questions
    // don't need the same guard: unlike `summaryDraftText`, they have no `.onChange`
    // modifier on the array itself -- their save only fires from inside `editableList`'s
    // per-row `Binding.set`, which a bulk `decisionsDraftItems = ...` reassignment never
    // goes through. See `setSummaryDraftTextProgrammatically(_:)` below, the only
    // sanctioned way to assign `summaryDraftText` from code rather than the TextEditor.
    @State var suppressSummaryAutosave = false

    @State var pendingConflict: PendingRegenerationConflict?

    @State var tab: MeetingPageTab = .notes
    // The redesigned note page: this device's line sources, the marked moments and the selected source.
    @State var noteSources: CoreNoteSources?
    @State var markers: [CoreMeetingMarker] = []
    /// The `id` of the selected source, which stays put when the numbers shift after an edit or a Regenerate.
    @State var noteSelectedSource: String?
    /// The note feedback log, read once when the page opens (nil until then: no question is drawn).
    @State var noteFeedbackLog: WNoteFeedbackLog?
    /// The person answered on this page just now: the thanks shows until the page is opened again.
    @State var noteFeedbackJustAnswered = false
    /// What the line after an answer offers, and the text of the optional email about that answer (kept in the core).
    @State var noteFeedbackFollowUp: WNoteFollowUp?
    @State var noteFeedbackEmail: CoreSummaryFeedbackEmail?
    /// What the redesigned page keeps between passes of its body (see `NoteTranscriptCache`).
    @State var noteCache = NoteTranscriptCache()
    @State var isEditing = false
    @State var segments: [CoreMeetingTranscriptSegment] = []
    /// Raw speaker label ("Speaker 1") -> how it shows (a name, maybe a guess), per loaded page.
    @State var speakerNames: [String: CoreDisplayLabel] = [:]
    @State var invitees: [CoreAttendee] = []
    @State var namesChanged = false
    /// Set once the user has confirmed or fixed a speaker; the first-time tip then never shows again (per device).
    @AppStorage(MeetingDetailLogic.speakerTipDoneKey) var speakerTipDone = false
    @State var parts: [CoreMeetingPart] = []
    /// Until the parts load, a continued meeting can't be told apart: no speaker menu yet.
    @State var partsLoaded = false
    @State var highlightedSegmentId: Int64?
    @State var liveAlerts: [LiveAlertsSection.Row] = []
    @State var liveStatus: LiveTranscriptionService.Status = .idle

    /// Key of the Decisions/Open-questions/Action-item row currently under the mouse --
    /// its reorder/delete buttons fade in only for that row (macOS Mail/Notes-style
    /// row-hover), rather than every row permanently showing three bare icon buttons.
    @State var hoveredRowKey: String?

    /// Setting `hoveredRowKey` directly from `.onHover`'s closure can re-enter AppKit's
    /// active layout pass (this view sits in a `NavigationSplitView` detail pane) and
    /// crash with `_postWindowNeedsUpdateConstraints`. Deferring to the next runloop
    /// tick breaks the reentrancy.
    func setHoveredRow(_ hovering: Bool, key: String) {
        DispatchQueue.main.async {
            hoveredRowKey = hovering ? key : (hoveredRowKey == key ? nil : hoveredRowKey)
        }
    }

    struct PendingRegenerationConflict: Identifiable {
        let id = UUID()
        let summary: CoreMeetingSummary
        let newGenerationUnixMs: Int64
    }

    init(meeting: CoreMeeting, initialDraft: CoreMeetingNoteDraft?, initialActionItems: [CoreMeetingActionItem], topic: TopicRef? = nil, onBack: (() -> Void)? = nil, onForgotten: (() -> Void)? = nil) {
        self.meeting = meeting
        self.topic = topic
        self.onBack = onBack
        self.onForgotten = onForgotten
        _snapshotsModel = StateObject(wrappedValue: MeetingSnapshotsModel(meetingId: meeting.id, store: nil))
        _draft = State(initialValue: initialDraft)
        _actionItems = State(initialValue: initialActionItems)
        _summaryDraftText = State(initialValue: initialDraft?.summaryEdited ?? meeting.summaryTldr ?? "")
        _decisionsDraftItems = State(initialValue: initialDraft?.decisionsEdited ?? meeting.summaryDecisions)
        _openQuestionsDraftItems = State(initialValue: initialDraft?.openQuestionsEdited ?? meeting.summaryOpenQuestions)
    }

    var currentModelLabel: String {
        selectedProvider == .ollama ? ollamaModel : selectedHostedModel
    }

    /// `meeting` overlaid with a freshly-regenerated summary, if any -- same overlay
    /// pattern `transcriptText` already uses for the transcript. Exists so `noteModel`
    /// (which needs a `CoreMeeting`) sees the latest generated content even though
    /// `meeting` itself is a `let` snapshot from whenever this view was constructed.
    var effectiveMeeting: CoreMeeting {
        guard let regeneratedSummary else { return meeting }
        return CoreMeeting(
            id: meeting.id, deviceId: meeting.deviceId, startUnixMs: meeting.startUnixMs, endUnixMs: meeting.endUnixMs,
            title: meeting.title, attendees: meeting.attendees, trigger: meeting.trigger, audioPath: meeting.audioPath,
            status: meeting.status, transcriptPath: meeting.transcriptPath, notes: meeting.notes,
            summaryTldr: regeneratedSummary.tldr, summaryDecisions: regeneratedSummary.decisions,
            summaryActionItems: regeneratedSummary.actionItems, summaryOpenQuestions: regeneratedSummary.openQuestions,
            summaryProvider: regeneratedSummary.provider, summaryModel: regeneratedSummary.model,
            estimatedSpeakerCount: meeting.estimatedSpeakerCount
        )
    }

    /// Task 4's convenience model -- the one place "does the user's edit win over the
    /// generated content" is decided (`displaySummary`/`summaryIsUserEdited`/etc.).
    var noteModel: EditableMeetingNoteModel {
        EditableMeetingNoteModel(meeting: effectiveMeeting, draft: draft, actionItems: actionItems, isProcessing: false, processingStage: nil)
    }

    /// `draft` folded together with any local edit that hasn't autosaved yet -- what
    /// `regenerate()`'s conflict check must evaluate against, not `draft` alone (see
    /// `mergeUnsavedEditsIntoDraft`'s doc comment for the race this closes).
    var draftReflectingUnsavedEdits: CoreMeetingNoteDraft? {
        let baseline = effectiveMeeting
        return mergeUnsavedEditsIntoDraft(
            persisted: draft, meetingId: meeting.id,
            localSummary: summaryDraftText, generatedSummary: baseline.summaryTldr,
            localDecisions: decisionsDraftItems, generatedDecisions: baseline.summaryDecisions,
            localOpenQuestions: openQuestionsDraftItems, generatedOpenQuestions: baseline.summaryOpenQuestions
        )
    }

    var currentProvider: String? { regeneratedSummary?.provider ?? meeting.summaryProvider }
    var currentModel: String? { regeneratedSummary?.model ?? meeting.summaryModel }

    /// The notice for the summary on screen: a fresh result's own, else the stored one, and only
    /// while a summary exists and a local or other model wrote it (not Whimbrel itself).
    var shownSummaryFallback: CoreSummaryFallback? {
        guard meeting.summaryTldr != nil || regeneratedSummary != nil else { return nil }
        let fallback = regeneratedSummary != nil ? regeneratedSummary?.fallback : storedSummaryFallback
        return fallback?.used == currentProvider ? fallback : nil
    }

    /// Core's check, run again whenever the page loads or the local-model setting changes, so the
    /// note clears itself once a local model is on.
    func loadSummaryRefusal() {
        // On the slow lane: the check reads the whole transcript, and the screens' queue must stay free (#850).
        guard let store = appState.slowStore else { return }
        let meetingId = meeting.id
        let model = appState.routing.ollamaDefaultModel
        let routing = appState.routing.routingConfig(preferredProvider: appState.routing.preferredProvider, preferredModel: appState.routing.preferredModel)
        CoreMemoryStore.slowLaneQueue.async {
            let refused = store.summaryRefusedForExclusion(meetingId: meetingId, model: model, routing: routing)
            DispatchQueue.main.async { if summaryRefusedForExclusion != refused { summaryRefusedForExclusion = refused } }
        }
    }

    func loadStoredSummaryFallback() {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        CoreMemoryStore.accessQueue.async {
            let fallback = store.summaryFallback(meetingId: meetingId)
            DispatchQueue.main.async { if storedSummaryFallback != fallback { storedSummaryFallback = fallback } }
        }
    }

    /// The notice's button: "Re-summarize with Whimbrel" through Whimbrel alone (no fallback), with the
    /// user's own Whimbrel model pick. Success replaces the summary like Regenerate does; a failure says why.
    func resummarizeWithWhimbrel() {
        guard summarySyncs, let transcriptText, !isRegenerating else { return }
        isRegenerating = true
        regenerateError = nil
        resummarizeError = nil
        let routingConfig = appState.routing.routingConfig(preferredProvider: .whimbrel, preferredModel: appState.routing.whimbrelDefaultModel)
        appState.resummarizeMeetingWithWhimbrel(
            meetingId: meeting.id,
            notes: meeting.notes ?? "",
            transcript: transcriptText,
            ollamaModel: ollamaModel,
            routing: routingConfig,
            customInstructions: appState.promptLibrary.instructions[.meetingSummary] ?? ""
        ) { outcome, reason in
            isRegenerating = false
            if case .some(.failure(let error)) = outcome {
                resummarizeError = reason.map(SummaryFallbackNotice.failureMessage(reason:)) ?? error.userFacingMessage
                return
            }
            finishRegeneration(outcome)
        }
    }

    /// Plain-text rendering of the summary for the "Copy" button — mirrors the editable
    /// section's own structure (TL;DR, then each non-empty bullet list with its heading)
    /// so what gets copied matches what's on screen, including any user edits.
    var summaryPlainText: String {
        var parts: [String] = []
        if let summary = noteModel.displaySummary, !summary.isEmpty {
            parts.append(summary)
        }
        func bulletBlock(title: String, items: [String]) -> String? {
            guard !items.isEmpty else { return nil }
            return "\(title):\n" + items.map { "• \($0)" }.joined(separator: "\n")
        }
        if let block = bulletBlock(title: String(localized: "Decisions"), items: noteModel.displayDecisions) { parts.append(block) }
        if let block = bulletBlock(title: String(localized: "Action items"), items: actionItems.map(\.text)) { parts.append(block) }
        if let block = bulletBlock(title: String(localized: "Open questions"), items: noteModel.displayOpenQuestions) { parts.append(block) }
        return parts.joined(separator: "\n\n")
    }

    /// The summary as shown, for the recap and the Copy as formats.
    var recapSummary: CoreRecapSummary {
        CoreRecapSummary(
            title: meeting.title,
            tldr: noteModel.displaySummary ?? "",
            decisions: noteModel.displayDecisions,
            actionItems: actionItems.map(\.text),
            openQuestions: noteModel.displayOpenQuestions
        )
    }

    /// Copy (plain text, as before) with Markdown and Slack in its menu, and Send recap.
    @ViewBuilder
    var summaryShareButtons: some View {
        HStack(spacing: Spacing.sm) {
            if let recapSent {
                Text(recapSentText(recapSent)).font(.whimbrelBody(.caption)).foregroundStyle(Color.whimbrelTextSecondary)
            }
            Menu {
                Button("Copy as Markdown") { copyRecap(format: "markdown") }
                Button("Copy as Slack") { copyRecap(format: "slack") }
            } label: {
                Text("Copy")
            } primaryAction: {
                copyToClipboard(summaryPlainText)
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            .controlSize(.small)
            if meeting.status == .completed {
                Button("Send recap") { showRecapSheet = true }
                    .buttonStyle(.whimbrelSecondary)
                    .controlSize(.small)
            }
        }
    }

    func copyRecap(format: String) {
        if let text = CoreMemoryStore.recapRender(recapSummary, labels: .localized, format: format), !text.isEmpty {
            copyToClipboard(text)
        }
    }

    func recapSentText(_ sent: CoreRecapSent) -> String {
        sent.recipientCount == 1
            ? String(localized: "Sent the recap to 1 person")
            : String(localized: "Sent the recap to \(sent.recipientCount) people")
    }

    func loadRecapSent() {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        CoreMemoryStore.accessQueue.async {
            let sent = store.recapSent(meetingId: meetingId)
            DispatchQueue.main.async { if recapSent != sent { recapSent = sent } }
        }
    }

    /// Replaces the clipboard's entire contents with `text` — matches the existing
    /// copy-to-clipboard pattern already used for MCP tokens (SettingsView.swift).
    func copyToClipboard(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    /// Assigns `summaryDraftText` from code (applying a regeneration, resolving a
    /// conflict) without re-arming the debounced autosave -- see `suppressSummaryAutosave`'s
    /// doc comment for the bug this closes. The flag is cleared on the next main-queue
    /// turn rather than synchronously, since SwiftUI's `.onChange` fires during the view
    /// update pass triggered by this assignment, not necessarily before the next line of
    /// this function runs.
    func setSummaryDraftTextProgrammatically(_ text: String) {
        suppressSummaryAutosave = true
        summaryDraftText = text
        DispatchQueue.main.async { suppressSummaryAutosave = false }
    }

    var body: some View {
        noteRedesignPage
        .onAppear {
            snapshotsModel.store = appState.coreStore
            Task { await snapshotsModel.reload() }
            loadParts()
            loadAuthorStanding()
            loadSegments()
            loadLiveAlerts()
            loadStoredSummaryFallback()
            loadSummaryRefusal()
            loadRecapSent()
            let defaults = appState.routing.defaultSelection()
            selectedProvider = defaults.provider
            ollamaModel = defaults.ollamaModel
            if defaults.provider != .ollama {
                selectedHostedModel = defaults.hostedModel
            }
        }
        // Only `selectedProvider` gets an onChange here, not the model bindings — those
        // are also written programmatically by `ProviderModelPicker.clampSelectedModelIfNeeded()`
        // (on appear and after every hosted-model-list fetch), so clearing on their
        // change would sometimes wipe a still-relevant error the user hasn't acted on.
        .onChange(of: appState.routing.useLocalModel) { _, _ in loadSummaryRefusal() }
        .onChange(of: selectedProvider) { _, _ in
            regenerateError = nil
            appState.clearSummaryFailure(meetingId: meeting.id)
        }
        .onReceive(LiveAlertsSection.refresh) { _ in
            let alertsOn = LiveQuestionWatcher.shouldRun(settings: appState.liveQuestionSettings, names: appState.profile.liveQuestionNames)
            if LiveAlertsSection.shouldPoll(
                recording: meeting.id == appState.activeMeetingId, alertsOn: alertsOn, rows: liveAlerts,
                endedUnixMs: meeting.endUnixMs, nowUnixMs: Int64(Date().timeIntervalSince1970 * 1000)
            ) { loadLiveAlerts() }
        }
        .onReceive(appState.liveTranscript.$status) { liveStatus = $0 }
        // A notification or link for this meeting: scroll to that moment once the segments load.
        .onReceive(appState.$pendingMeetingSeek) { consumeSeek($0) }
        .onChange(of: segments.count) { _, _ in consumeSeek(appState.pendingMeetingSeek) }
        // Transcription finished while this page was open: the segments (and the Ask bar's
        // transcript gate) were loaded before they existed.
        .onChange(of: appState.processingMeetingId) { old, new in
            guard old == meeting.id, new != meeting.id else { return }
            loadSegments()
            loadParts(reloadTranscript: true)
            loadStoredSummaryFallback()
            loadSummaryRefusal()
        }
        // A split (or a summary after it) changed this meeting's parts, segments or snapshots.
        .onReceive(NotificationCenter.default.publisher(for: MeetingLifecycle.meetingsDidChange)) { note in
            guard (note.userInfo?["meetingIds"] as? [Int64])?.contains(meeting.id) == true else { return }
            loadSegments()
            loadParts(reloadTranscript: true)
            loadStoredSummaryFallback()
            loadSummaryRefusal()
            Task { await snapshotsModel.reload() }
        }
        .sheet(isPresented: $showRecapSheet) {
            RecapSheet(meetingId: meeting.id, title: meeting.title, startUnixMs: meeting.startUnixMs, summary: recapSummary) { count in
                recapSent = CoreRecapSent(sentUnixMs: Int64(Date().timeIntervalSince1970 * 1000), recipientCount: count)
            }
            .environmentObject(appState)
        }
        .sheet(item: $pendingConflict) { conflict in
            RegenerationConflictSheet(
                previousSummary: draftReflectingUnsavedEdits?.summaryEdited,
                newSummary: conflict.summary.tldr,
                onChoose: { choice in resolveRegenerationConflict(choice, conflict: conflict) }
            )
        }
    }

    func loadLiveAlerts() {
        LiveAlertsSection.load(store: appState.coreStore, meetingId: meeting.id) { if liveAlerts != $0 { liveAlerts = $0 } }
    }

    func highlightSegment(_ segmentId: Int64) {
        highlightedSegmentId = nil
        tab = .transcript
        DispatchQueue.main.async { highlightedSegmentId = segmentId }
    }

    func seekTranscript(to atCs: Int64) {
        if let id = LiveAlertsSection.nearest(segments.map { ($0.id, $0.startCs) }, to: atCs) { highlightSegment(id) }
    }

    /// Consumes `pendingMeetingSeek` for this meeting once there are segments to scroll to.
    func consumeSeek(_ request: (meetingId: Int64, atCs: Int64)?) {
        guard let request, request.meetingId == meeting.id, !segments.isEmpty else { return }
        seekTranscript(to: request.atCs)
        DispatchQueue.main.async { appState.pendingMeetingSeek = nil }
    }

    func loadSegments() {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        CoreMemoryStore.accessQueue.async {
            let loaded = store.getTranscriptSegmentsPage(meetingId: meetingId, offset: 0, limit: 20_000)?.segments ?? []
            let names = Self.speakerNames(store: store, meetingId: meetingId, segments: loaded)
            let people = store.meetingAttendeeDetails(meetingId: meetingId) ?? []
            DispatchQueue.main.async {
                segments = loaded
                speakerNames = names
                invitees = people
            }
        }
    }

    /// Each distinct raw label resolved once. Call on `accessQueue`.
    static func speakerNames(store: CoreMemoryStore, meetingId: Int64, segments: [CoreMeetingTranscriptSegment]) -> [String: CoreDisplayLabel] {
        let raw = Array(Set(segments.map(\.speakerLabel)))
        guard !raw.isEmpty, let shown = store.displayLabels(meetingId: meetingId, labels: raw), shown.count == raw.count else { return [:] }
        return Dictionary(uniqueKeysWithValues: zip(raw, shown))
    }

    /// Mike's pick from a speaker's menu (`write` stores it: store, meeting id, speaker id):
    /// confirm it, re-resolve the page's names, offer a new summary.
    func nameSpeaker(rawLabel: String, write: @escaping (CoreMemoryStore, Int64, Int) -> [CoreMeetingSpeaker]?) {
        guard let store = appState.coreStore, let speakerId = MeetingDetailLogic.speakerId(rawLabel: rawLabel) else { return }
        let meetingId = meeting.id
        let loaded = segments
        CoreMemoryStore.accessQueue.async {
            guard write(store, meetingId, speakerId) != nil else { return }
            let names = Self.speakerNames(store: store, meetingId: meetingId, segments: loaded)
            DispatchQueue.main.async {
                speakerNames = names
                regenerateError = nil
                appState.clearSummaryFailure(meetingId: meetingId)
                namesChanged = true
                speakerTipDone = true
            }
        }
    }

    /// "Confirm all": every guessed name becomes confirmed, so those voices are remembered.
    func confirmAllGuesses() {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        let loaded = segments
        CoreMemoryStore.accessQueue.async {
            guard store.confirmAllMeetingGuesses(meetingId: meetingId) != nil else { return }
            let names = Self.speakerNames(store: store, meetingId: meetingId, segments: loaded)
            DispatchQueue.main.async {
                speakerNames = names
                regenerateError = nil
                appState.clearSummaryFailure(meetingId: meetingId)
                namesChanged = true
                speakerTipDone = true
            }
        }
    }

    /// Loads the parts off main, then (for a continued meeting) rebuilds the file-text
    /// fallback from every part's transcript file, since `meeting.transcriptPath` is part 1's.
    func loadParts(reloadTranscript: Bool = false) {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        CoreMemoryStore.accessQueue.async {
            let loaded = store.meetingParts(meetingId: meetingId) ?? []
            DispatchQueue.main.async {
                parts = loaded
                partsLoaded = true
                if reloadTranscript { transcriptText = nil }
                loadTranscriptIfNeeded()
            }
        }
    }

    var metadataChips: some View {
        HStack(spacing: Spacing.sm) {
            Text(Self.formattedMeetingTime(startUnixMs: meeting.startUnixMs, endUnixMs: meeting.endUnixMs))
                .font(.whimbrelBody(.caption))
                .foregroundStyle(Color.whimbrelTextSecondary)
            DeviceChip(deviceId: meeting.deviceId)
            if !meeting.attendees.isEmpty {
                WhimbrelMetadataChip(systemImage: "person.2", text: meeting.attendees.count == 1 ? meeting.attendees[0] : "\(meeting.attendees.count) people")
            }
        }
    }

    @ViewBuilder
    var notesTab: some View {
        HStack {
            Spacer()
            Button(isEditing ? "Done" : "Edit") { isEditing.toggle() }
                .buttonStyle(.whimbrelSecondary)
                .controlSize(.small)
                .disabled(meeting.status != .completed)
        }
        if let fallback = shownSummaryFallback {
            SummaryFallbackNoticeView(
                fallback: fallback, isWorking: isRegenerating, errorMessage: resummarizeError,
                canResummarize: canRegenerateSummary, onResummarize: resummarizeWithWhimbrel
            )
        }
        if isEditing {
            summarySection
            regenerateSection
        } else {
            readingNotes
        }
        if let notes = meeting.notes, !notes.isEmpty {
            Divider().overlay(Color.whimbrelBorder)
            readingBlock("Your notes", [notes], bullet: false)
        }
    }

    func bulletRows(_ items: [String]) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                HStack(alignment: .firstTextBaseline, spacing: Spacing.sm) {
                    Text("\u{2022}").foregroundStyle(Color.whimbrelTextSecondary)
                    Text(item).fixedSize(horizontal: false, vertical: true)
                }
                .font(.system(size: appState.readingFontSize, design: .default))
                .foregroundStyle(Color.whimbrelTextPrimary)
                .textSelection(.enabled)
            }
        }
    }

    @ViewBuilder
    func readingBlock(_ title: LocalizedStringKey, _ items: [String], bullet: Bool = true) -> some View {
        let items = items.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Text(title).font(.whimbrelBody(.callout).bold()).foregroundStyle(Color.whimbrelTextPrimary)
                if bullet {
                    bulletRows(items)
                } else {
                    Text(items.joined(separator: "\n\n"))
                        .font(.system(size: appState.readingFontSize, design: .default))
                        .foregroundStyle(Color.whimbrelTextPrimary)
                        .textSelection(.enabled)
                }
            }
        }
    }

    /// What the reader sees: the edited text when the user has edited a section, otherwise
    /// the generated one; the same precedence the editors start from.
    @ViewBuilder
    var readingNotes: some View {
        if meeting.status != .completed {
            Text("Summary will be generated once the meeting ends.")
                .font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelTextSecondary)
        } else if summaryDraftText.isEmpty && decisionsDraftItems.isEmpty && actionItems.isEmpty && openQuestionsDraftItems.isEmpty {
            VStack(alignment: .leading, spacing: Spacing.sm) {
                Text(summaryPlaceholderText).font(.whimbrelBody(.callout)).foregroundStyle(Color.whimbrelTextSecondary)
                if MeetingDetailLogic.showsRegenerateWithoutSummary(
                    isCompleted: true, hasSummaryContent: false, hasTranscript: canRegenerateSummary,
                    isProcessing: appState.processingMeetingId == meeting.id, isRegenerating: isRegenerating, isEditing: isEditing
                ) {
                    // Same call as the edit-mode Regenerate, so routing and client exclusion apply unchanged.
                    Button("Regenerate") { regenerate() }
                        .buttonStyle(.whimbrelSecondary)
                        .controlSize(.small)
                        .accessibilityIdentifier("meeting-regenerate-no-summary")
                    let failure = appState.summaryFailures[meeting.id]
                    if let message = regenerateError ?? failure?.userFacingMessage {
                        Text(message)
                            .font(.whimbrelBody(.caption2))
                            .foregroundStyle(Color.whimbrelError)
                    }
                    if failure?.opensAIProvidersSettings == true { OpenAIProvidersSettingsButton() }
                } else if isRegenerating {
                    HStack(spacing: Spacing.xs) {
                        ProgressView().controlSize(.small)
                        Text("Regenerating…").font(.whimbrelBody(.caption)).foregroundStyle(Color.whimbrelTextSecondary)
                    }
                }
            }
        } else {
            VStack(alignment: .leading, spacing: Spacing.lg) {
                if !summaryDraftText.isEmpty {
                    HStack(alignment: .firstTextBaseline) {
                        Text("Summary").font(.whimbrelBody(.callout).bold()).foregroundStyle(Color.whimbrelTextPrimary)
                        Spacer()
                        summaryShareButtons
                    }
                    Text(summaryDraftText)
                        .font(.system(size: appState.readingFontSize + 1, design: .default))
                        .foregroundStyle(Color.whimbrelTextPrimary)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                }
                readingBlock("Decisions", decisionsDraftItems)
                readingBlock("Action items", actionItems.map(\.text))
                readingBlock("Open questions", openQuestionsDraftItems)
                provenanceChips
            }
        }
    }

    @ViewBuilder
    func transcriptTab(proxy: ScrollViewProxy) -> some View {
        if !fullTranscriptText.isEmpty {
            HStack {
                Spacer()
                if MeetingDetailLogic.confirmAllOffered(names: speakerNames) {
                    Button("Confirm all names", action: confirmAllGuesses)
                        .buttonStyle(.whimbrelSecondary).controlSize(.small)
                }
                Button("Copy") { copyToClipboard(fullTranscriptText) }.buttonStyle(.whimbrelSecondary).controlSize(.small)
            }
        }
        if segments.isEmpty {
            // No per-segment rows (older meetings, or synced without them): the existing view.
            transcriptSection
        } else {
            let dividerAt = MeetingDetailLogic.dividerLabels(
                segmentStartCs: segments.map(\.startCs), dividers: MeetingDetailLogic.dividers(parts: parts))
            LazyVStack(alignment: .leading, spacing: Spacing.md) {
                ForEach(Array(segments.enumerated()), id: \.element.id) { index, segment in
                    if let label = dividerAt[index] { rejoinedDivider(label) }
                    VStack(alignment: .leading, spacing: Spacing.xs) {
                        HStack(spacing: Spacing.xs) {
                            SpeakerMenu(
                                shown: speakerNames[segment.speakerLabel] ?? CoreDisplayLabel(label: segment.speakerLabel, guess: false),
                                invitees: invitees,
                                offered: partsLoaded && MeetingDetailLogic.speakerMenuOffered(rawLabel: segment.speakerLabel, partCount: parts.count),
                                onConfirm: { personKey in nameSpeaker(rawLabel: segment.speakerLabel) { $0.confirmMeetingSpeaker(meetingId: $1, speakerId: $2, personKey: personKey) } }
                            ) { name, email in nameSpeaker(rawLabel: segment.speakerLabel) { $0.setMeetingSpeaker(meetingId: $1, speakerId: $2, name: name, email: email) } }
                            Text(Self.clock(segment.startCs)).font(.whimbrelBody(.caption2)).foregroundStyle(Color.whimbrelTextSecondary)
                        }
                        Text(segment.text)
                            .font(.system(size: appState.readingFontSize, design: .default))
                            .foregroundStyle(Color.whimbrelTextPrimary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(Spacing.sm)
                    .background(highlightedSegmentId == segment.id ? Color.whimbrelHighlight : Color.clear)
                    .clipShape(RoundedRectangle(cornerRadius: Radius.control))
                    .id(segment.id)
                }
            }
            .textSelection(.enabled)
            .onChange(of: highlightedSegmentId) { _, id in
                guard let id else { return }
                withAnimation { proxy.scrollTo(id, anchor: .center) }
            }
            .onAppear {
                if let id = highlightedSegmentId { proxy.scrollTo(id, anchor: .center) }
            }
        }
    }

    func rejoinedDivider(_ label: String) -> some View {
        Text(verbatim: MeetingDetailLogic.renderedDivider(label))
            .font(.whimbrelBody(.caption))
            .foregroundStyle(Color.whimbrelTextSecondary)
            .frame(maxWidth: .infinity)
            .padding(.vertical, Spacing.xs)
    }

    var fullTranscriptText: String {
        MeetingDetailLogic.transcriptCopyText(fileText: transcriptText, segments: segments, names: speakerNames)
    }

    static func clock(_ startCs: Int64) -> String { MeetingDetailLogic.clock(startCs) }

    /// The empty-state placeholder shown INSIDE the summary editor when there's no
    /// TL;DR text yet -- distinct from the "no card at all" states below, which only
    /// apply before the meeting is even `.completed`. Kept as text overlaid on the
    /// `TextEditor` (SwiftUI's `TextEditor` has no native placeholder support) rather
    /// than hiding the editor, so an empty summary never takes decisions/action items/
    /// open questions down with it -- see Important #1 in the final review.
    var summaryPlaceholderText: String {
        switch MeetingDetailLogic.summaryPlaceholder(processing: appState.processingMeetingId == meeting.id, refusedForExclusion: summaryRefusedForExclusion) {
        case .transcribing: return String(localized: "Transcribing meeting audio — summary will follow.")
        case .refusedForExclusion: return String(localized: "Not summarised: this meeting involves a client excluded from hosted models, and no local model is set up. In Settings > AI & Routing, turn on Use local model or download a small local model, then choose Regenerate.")
        case .none: return String(localized: "No summary yet.")
        }
    }

    var completedWithoutTranscriptText: String {
        if appState.processingMeetingId == meeting.id {
            return String(localized: "Transcribing in the background — check back shortly.")
        }
        if appState.transcriptionFailed(meeting) {
            return String(localized: "Transcription failed. The recording is still here: choose Meeting options › Transcribe again.")
        }
        return appState.canTranscribeAgain(meeting)
            ? String(localized: "No transcript. The recording is still here: choose Meeting options › Transcribe again.")
            : String(localized: "No transcript for this meeting.")
    }

    /// The summary, decisions, action item and open question editors, in their card. Shared by the old page and the redesigned one.
    @ViewBuilder
    var summaryEditorsCard: some View {
        VStack(alignment: .leading, spacing: Spacing.lg) {
            ZStack(alignment: .topLeading) {
                if summaryDraftText.isEmpty {
                    Text(noteSummaryPlaceholderText)
                        .font(.system(size: appState.readingFontSize + 2, design: .default))
                        .foregroundStyle(Color.whimbrelTextSecondary)
                        .padding(.top, 8)
                        .padding(.leading, 5)
                        .allowsHitTesting(false)
                }
                TextEditor(text: $summaryDraftText)
                    .font(.system(size: appState.readingFontSize + 2, design: .default))
                    .foregroundStyle(Color.whimbrelTextPrimary)
                    .scrollContentBackground(.hidden)
                    .frame(minHeight: 80)
                    .accessibilityIdentifier("meeting-note-summary-editor")
                    .accessibilityLabel("Summary")
                    .onChange(of: summaryDraftText) { _, _ in
                        guard !suppressSummaryAutosave else { return }
                        scheduleSummarySave()
                    }
            }
            editableList(title: String(localized: "Decisions"), items: $decisionsDraftItems, onChange: scheduleDecisionsSave)
            actionItemsSection
            editableList(title: String(localized: "Open questions"), items: $openQuestionsDraftItems, onChange: scheduleOpenQuestionsSave)
            provenanceChips
        }
        .whimbrelCard()
    }

    @ViewBuilder
    var summarySection: some View {
        HStack {
            Text("Summary").font(.whimbrelBody(.callout).bold()).foregroundStyle(Color.whimbrelTextPrimary)
            if !summaryPlainText.isEmpty {
                Spacer()
                summaryShareButtons
            }
        }
        // Gated on the meeting having *reached* the After state, never on the summary
        // text being non-empty -- a completed meeting whose summarization failed/never
        // ran, or whose summary the user select-all-deleted (persisting `summary_edited
        // = ""`), must still offer this editable surface: decisions, open questions, and
        // action items live here too, and were previously unreachable once the summary
        // string was empty (Important #1).
        if meeting.status == .completed {
            summaryEditorsCard
        } else {
            Text("Summary will be generated once the meeting ends.")
                .font(.whimbrelBody(.callout))
                .foregroundStyle(Color.whimbrelTextSecondary)
        }
    }

    @ViewBuilder
    var provenanceChips: some View {
        HStack(spacing: Spacing.xs) {
            if let currentProvider, let currentModel {
                WhimbrelMetadataChip(text: String(localized: "Generated by \(currentModel) (\(currentProvider))"))
                    .accessibilityIdentifier("meeting-note-provenance-chip")
            }
            if noteModel.summaryIsUserEdited {
                WhimbrelMetadataChip(text: String(localized: "Edited by you"))
            }
        }
    }

    /// An editable, reorderable list of short text rows -- used for both Decisions and
    /// Open questions. Bounds-checked bindings (rather than a bare `items[index]`)
    /// because index-identity `ForEach` plus a same-frame delete can otherwise hand a
    /// stale index to a still-in-flight `TextField` binding.
    @ViewBuilder
    func editableList(title: String, items: Binding<[String]>, onChange: @escaping () -> Void) -> some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(title).font(.whimbrelBody(.caption).bold()).foregroundStyle(Color.whimbrelTextSecondary)
            ForEach(items.wrappedValue.indices, id: \.self) { index in
                let rowKey = "\(title)-\(index)"
                let isHovered = hoveredRowKey == rowKey
                HStack(spacing: Spacing.sm) {
                    TextField("", text: Binding(
                        get: { items.wrappedValue.indices.contains(index) ? items.wrappedValue[index] : "" },
                        set: { newValue in
                            guard items.wrappedValue.indices.contains(index) else { return }
                            items.wrappedValue[index] = newValue
                            onChange()
                        }
                    ), axis: .vertical)
                    .textFieldStyle(.plain)
                    .lineLimit(1...20)
                    .fixedSize(horizontal: false, vertical: true)
                    .font(.system(size: appState.readingFontSize, design: .default))
                    HStack(spacing: Spacing.sm) {
                        Button {
                            guard index > 0, items.wrappedValue.indices.contains(index) else { return }
                            items.wrappedValue.swapAt(index, index - 1)
                            onChange()
                        } label: {
                            Image(systemName: "chevron.up")
                        }
                        .buttonStyle(.plain)
                        .disabled(index == 0)
                        .help("Move up")
                        Button {
                            guard items.wrappedValue.indices.contains(index + 1) else { return }
                            items.wrappedValue.swapAt(index, index + 1)
                            onChange()
                        } label: {
                            Image(systemName: "chevron.down")
                        }
                        .buttonStyle(.plain)
                        .disabled(index == items.wrappedValue.count - 1)
                        .help("Move down")
                        Button {
                            guard items.wrappedValue.indices.contains(index) else { return }
                            items.wrappedValue.remove(at: index)
                            onChange()
                        } label: {
                            Image(systemName: "minus.circle")
                        }
                        .buttonStyle(.plain)
                        .help("Remove")
                    }
                    .opacity(isHovered ? 1 : 0)
                    .allowsHitTesting(isHovered)
                }
                .onHover { hovering in setHoveredRow(hovering, key: rowKey) }
            }
            Button("Add") { items.wrappedValue.append(""); onChange() }
                .buttonStyle(.whimbrelQuiet)
                .controlSize(.small)
        }
    }

    @ViewBuilder
    var actionItemsSection: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text("Action items").font(.whimbrelBody(.caption).bold()).foregroundStyle(Color.whimbrelTextSecondary)
            ForEach(actionItems) { item in
                let rowKey = "actionitem-\(item.id)"
                let isHovered = hoveredRowKey == rowKey
                HStack(spacing: Spacing.sm) {
                    Toggle("Completed", isOn: actionItemCompletedBinding(id: item.id))
                        .labelsHidden()
                    TextField("", text: actionItemTextBinding(id: item.id), axis: .vertical)
                        .lineLimit(1...20)
                        .fixedSize(horizontal: false, vertical: true)
                        .textFieldStyle(.plain)
                        .font(.system(size: appState.readingFontSize, design: .default))
                        .strikethrough(item.completed)
                    HStack(spacing: Spacing.sm) {
                        Button { moveActionItem(id: item.id, by: -1) } label: { Image(systemName: "chevron.up") }
                            .buttonStyle(.plain)
                            .help("Move up")
                        Button { moveActionItem(id: item.id, by: 1) } label: { Image(systemName: "chevron.down") }
                            .buttonStyle(.plain)
                            .help("Move down")
                        Button { deleteActionItem(id: item.id) } label: { Image(systemName: "minus.circle") }
                            .buttonStyle(.plain)
                            .help("Remove")
                    }
                    .opacity(isHovered ? 1 : 0)
                    .allowsHitTesting(isHovered)
                }
                .onHover { hovering in setHoveredRow(hovering, key: rowKey) }
                .accessibilityIdentifier("meeting-note-action-item-row-\(item.id)")
            }
            Button("Add action item") { addActionItem() }
                .buttonStyle(.whimbrelQuiet)
                .controlSize(.small)
                .accessibilityIdentifier("meeting-note-add-action-item-button")
        }
    }

    /// `CoreMeetingActionItem` is an immutable value type (Task 2's wire-format struct --
    /// every field a `let`), so a row's Toggle/TextField can't bind into it directly the
    /// way `ForEach($array) { $item in ... }` normally allows. These construct a fresh
    /// `Binding` that reads the current value out of `actionItems` by id and, on write,
    /// replaces that array element with a copy carrying the new value.
    func actionItemCompletedBinding(id: Int64) -> Binding<Bool> {
        Binding(
            get: { actionItems.first(where: { $0.id == id })?.completed ?? false },
            set: { newValue in
                guard let index = actionItems.firstIndex(where: { $0.id == id }) else { return }
                let item = actionItems[index]
                // `updatedUnixMs` bumped locally too, not just on the eventual DB write --
                // `actionItemsHaveUserInteraction` reads THIS array at regeneration time,
                // not the DB, so a stale local timestamp would make a completed-then-
                // unchecked item look untouched again. See the other two bindings/
                // `moveActionItem` below for the same reasoning.
                actionItems[index] = CoreMeetingActionItem(
                    id: item.id, meetingId: item.meetingId, text: item.text, completed: newValue,
                    orderIndex: item.orderIndex, source: item.source, createdUnixMs: item.createdUnixMs,
                    updatedUnixMs: Int64(Date().timeIntervalSince1970 * 1000)
                )
                persistActionItemCompleted(id: id, completed: newValue)
            }
        )
    }

    func actionItemTextBinding(id: Int64) -> Binding<String> {
        Binding(
            get: { actionItems.first(where: { $0.id == id })?.text ?? "" },
            set: { newValue in
                guard let index = actionItems.firstIndex(where: { $0.id == id }) else { return }
                let item = actionItems[index]
                // See `actionItemCompletedBinding`'s comment: `updatedUnixMs` must move
                // locally, in the same edit that mutates `text`, or a same-session
                // "edit a generated item's text, then Regenerate" sequence would evaluate
                // `actionItemsHaveUserInteraction` against a stale (pre-edit) timestamp and
                // silently let `replaceMeetingActionItemsFromGenerated` delete the row the
                // user just edited -- confirmed via final-review follow-up (2026-08-19):
                // the debounced `scheduleActionItemTextSave` write below lands ~1.5s later
                // and is far too slow to be the only place this timestamp updates.
                actionItems[index] = CoreMeetingActionItem(
                    id: item.id, meetingId: item.meetingId, text: newValue, completed: item.completed,
                    orderIndex: item.orderIndex, source: item.source, createdUnixMs: item.createdUnixMs,
                    updatedUnixMs: Int64(Date().timeIntervalSince1970 * 1000)
                )
                scheduleActionItemTextSave(id: id, text: newValue)
            }
        )
    }

    @ViewBuilder
    var regenerateSection: some View {
        if canRegenerateSummary {
            VStack(alignment: .leading, spacing: Spacing.xs) {
                ProviderModelPicker(
                    selectedProvider: $selectedProvider,
                    ollamaModel: $ollamaModel,
                    selectedHostedModel: $selectedHostedModel
                )
                HStack {
                    Button(isRegenerating ? "Regenerating…" : "Regenerate") {
                        regenerate()
                    }
                    .disabled(isRegenerating)
                    if isRegenerating {
                        ProgressView().controlSize(.small)
                    }
                }
                // The last failure, automatic or Regenerate, until a summary succeeds.
                let failure = isRegenerating ? nil : appState.summaryFailures[meeting.id]
                if let message = regenerateError ?? failure?.userFacingMessage {
                    Text(message)
                        .font(.whimbrelBody(.caption2))
                        .foregroundStyle(Color.whimbrelError)
                }
                if failure?.opensAIProvidersSettings == true { OpenAIProvidersSettingsButton() }
            }
        }
    }

    @ViewBuilder
    var transcriptSection: some View {
        if appState.noSpeechDetected(meeting) {
            Text("No speech detected in this recording. The recording is still here: choose Meeting options › Transcribe again.")
                .font(.whimbrelBody(.caption))
                .foregroundStyle(Color.whimbrelTextSecondary)
        } else if let transcriptText {
            let chunks = MeetingDetailLogic.splitAtDividers(transcriptText)
            let parsed = chunks.map { CoreMemoryStore.parseTranscriptTurns(from: $0.body) }
            if parsed.allSatisfy(\.isEmpty) {
                // Unparseable/unexpected format -- fall back to the old flat rendering
                // rather than showing nothing.
                Text(transcriptText)
                    .font(.system(size: appState.readingFontSize, design: .default))
                    .foregroundStyle(Color.whimbrelTextPrimary)
                    .textSelection(.enabled)
            } else {
                VStack(alignment: .leading, spacing: Spacing.md) {
                    ForEach(Array(chunks.enumerated()), id: \.offset) { index, chunk in
                        if let label = chunk.label { rejoinedDivider(label) }
                        ForEach(Array(parsed[index].enumerated()), id: \.offset) { _, turn in
                            VStack(alignment: .leading, spacing: Spacing.xs) {
                                HStack(spacing: Spacing.xs) {
                                    Text(verbatim: MeetingDetailLogic.displaySpeaker(turn.speaker)).font(.whimbrelBody(.caption).bold()).foregroundStyle(Color.whimbrelTextPrimary)
                                    Text(turn.timestamp).font(.whimbrelBody(.caption2)).foregroundStyle(Color.whimbrelTextSecondary)
                                }
                                Text(turn.text)
                                    .font(.system(size: appState.readingFontSize, design: .default))
                                    .foregroundStyle(Color.whimbrelTextPrimary)
                            }
                        }
                    }
                }
                .textSelection(.enabled)
            }
        } else if transcriptLoadFailed {
            Text("Transcript unavailable.").font(.whimbrelBody(.caption)).foregroundStyle(Color.whimbrelTextSecondary)
        } else if meeting.transcriptPath != nil, !transcriptLoadFailed {
            Text("Loading transcript…").font(.whimbrelBody(.caption)).foregroundStyle(Color.whimbrelTextSecondary)
        } else if meeting.status == .completed {
            Text(completedWithoutTranscriptText)
                .font(.whimbrelBody(.caption))
                .foregroundStyle(Color.whimbrelTextSecondary)
        } else {
            Text("No transcript yet — the meeting hasn't ended.")
                .font(.whimbrelBody(.caption))
                .foregroundStyle(Color.whimbrelTextSecondary)
        }
    }

    /// `transcriptPath` is a local file path, written on whichever device actually ran
    /// transcription — it never transfers between devices, so a meeting pulled in via
    /// sync has a real (non-nil) `transcriptPath` pointing at a file that simply doesn't
    /// exist on this Mac. `transcript_segment` rows sync independently and do carry the
    /// real content, so a missing local file falls back to reconstructing the transcript
    /// from those — this is what makes a meeting captured on one Mac actually readable
    /// on another (confirmed missing via live dogfooding 2026-08-05: meeting entry
    /// synced, transcript did not).
    func loadTranscriptIfNeeded() {
        guard transcriptText == nil, !transcriptLoadFailed, let path = meeting.transcriptPath else { return }
        let parts = parts
        DispatchQueue.global(qos: .userInitiated).async {
            if parts.count > 1,
               let text = MeetingDetailLogic.joinedTranscript(parts: parts, read: { try? String(contentsOfFile: $0, encoding: .utf8) }) {
                DispatchQueue.main.async { transcriptText = text }
                return
            }
            if let text = try? String(contentsOfFile: path, encoding: .utf8) {
                DispatchQueue.main.async { transcriptText = text }
                return
            }
            loadTranscriptFromSyncedSegments()
        }
    }

    /// The local-file read failed — either genuinely missing, or (the sync case this
    /// exists for) a meeting pulled in via sync whose `transcriptPath` is a file path
    /// from a different Mac that never transferred here. `transcript_segment` rows sync
    /// independently and do carry real content, so this reconstructs the transcript
    /// from those instead of giving up (confirmed missing via live dogfooding
    /// 2026-08-05: meeting entry synced, transcript did not). FFI calls must serialize
    /// through `CoreMemoryStore.accessQueue`, not the generic global queue the caller's
    /// file read ran on (see `CoreMemoryStore`'s own not-thread-safe contract).
    func loadTranscriptFromSyncedSegments() {
        guard let store = appState.coreStore else {
            DispatchQueue.main.async { transcriptLoadFailed = true }
            return
        }
        CoreMemoryStore.accessQueue.async {
            var allSegments: [CoreMeetingTranscriptSegment] = []
            var offset = 0
            let pageSize = 500
            var sawDbError = false
            while true {
                guard let page = store.getTranscriptSegmentsPage(meetingId: meeting.id, offset: offset, limit: pageSize) else {
                    sawDbError = true // a DB error mid-page can't be trusted as complete
                    break
                }
                allSegments.append(contentsOf: page.segments)
                offset += page.segments.count
                if page.segments.isEmpty || allSegments.count >= page.total {
                    break
                }
            }

            guard !sawDbError, !allSegments.isEmpty else {
                DispatchQueue.main.async { transcriptLoadFailed = true }
                return
            }

            // Reassembles the same "[HH:mm:ss] Speaker: text" shape TranscriptionService
            // writes to the local file, using the meeting's real start time as the
            // session anchor, so regenerate() (which sends this text straight to the
            // LLM) sees materially the same input either way.
            let formatter = DateFormatter()
            formatter.locale = Locale(identifier: "en_US_POSIX")
            formatter.timeZone = .current
            formatter.dateFormat = "HH:mm:ss"
            let sessionStart = Date(timeIntervalSince1970: Double(meeting.startUnixMs) / 1000)

            let reconstructed = allSegments
                .sorted { $0.startCs < $1.startCs }
                .map { segment -> String in
                    let lineDate = sessionStart.addingTimeInterval(Double(segment.startCs) / 100.0)
                    let label = formatter.string(from: lineDate)
                    return "[\(label)] \(segment.speakerLabel): \(segment.text)"
                }
                .joined(separator: "\n")

            DispatchQueue.main.async { transcriptText = reconstructed }
        }
    }

    func regenerate() {
        guard summarySyncs, let transcriptText, !isRegenerating else { return }
        isRegenerating = true
        regenerateError = nil
        let routingConfig = appState.routing.routingConfig(preferredProvider: selectedProvider, preferredModel: currentModelLabel)
        appState.regenerateMeetingSummary(
            meetingId: meeting.id,
            notes: meeting.notes ?? "",
            transcript: transcriptText,
            ollamaModel: ollamaModel,
            routing: routingConfig,
            customInstructions: appState.promptLibrary.instructions[.meetingSummary] ?? ""
        ) { outcome in
            isRegenerating = false
            finishRegeneration(outcome)
        }
    }

    /// What a finished Regenerate or Re-summarize does with its result (`isRegenerating` is already cleared).
    func finishRegeneration(_ outcome: Result<CoreMeetingSummary, CoreLLMError>?) {
            switch outcome {
            case .some(.success(let summary)):
                namesChanged = false
                resummarizeError = nil
                loadStoredSummaryFallback()
                // The FFI call above (`Store::update_meeting_summary`, unmodified) has
                // already persisted the new summary_* columns -- this only decides what
                // the editable-overlay layer does with the draft/action items sitting on
                // top of them. No timestamp for "when was this generation produced"
                // exists anywhere in the summary payload or the `meeting` row, so one is
                // minted here and used consistently as this generation's identity for
                // both the conflict check and every `markMeetingRegenerationSeen` call
                // below.
                let newGenerationUnixMs = Int64(Date().timeIntervalSince1970 * 1000)
                // Two independent things a silent regeneration could clobber: structured
                // draft overrides (summary/decisions/open-questions) and action items the
                // user has actually interacted with. Either one alone is enough to require
                // the explicit prompt -- see Important #3 in the final review: action items
                // used to be silently dropped whenever rows already existed (idempotent
                // seeding, correct for first load, wrong here) even though nothing had
                // touched them, or worse, even when the user HAD interacted with them.
                let needsConflictPrompt = regenerationNeedsConflictPrompt(existingDraft: draftReflectingUnsavedEdits, newGenerationUnixMs: newGenerationUnixMs)
                    || actionItemsHaveUserInteraction(existing: actionItems)
                if needsConflictPrompt {
                    pendingConflict = PendingRegenerationConflict(summary: summary, newGenerationUnixMs: newGenerationUnixMs)
                } else {
                    applyRegeneratedSummary(summary, newGenerationUnixMs: newGenerationUnixMs)
                }
            case .some(.failure(let error)):
                regenerateError = error.userFacingMessage
            case .none:
                // Genuinely invalid usage (null handle, malformed args) -- shouldn't
                // happen in practice; falls back to a generic message rather than
                // showing nothing, since this path (unlike Ask-chat) already has a
                // visible error slot in the UI.
                regenerateError = String(localized: "Couldn't generate a summary. Try again.")
            }
    }

    // MARK: - Note-overrides autosave

    static let autosaveDebounceNanoseconds: UInt64 = 1_500_000_000

    func scheduleSummarySave() {
        summarySaveTask?.cancel()
        let meetingId = meeting.id
        let text = summaryDraftText
        summarySaveTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: Self.autosaveDebounceNanoseconds)
            if Task.isCancelled { return }
            guard let store = appState.coreStore else { return }
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            CoreMemoryStore.accessQueue.async {
                _ = store.saveNoteOverrides(meetingId: meetingId, summaryEdited: text, decisionsEdited: nil, openQuestionsEdited: nil, nowUnixMs: nowMs)
                DispatchQueue.main.async {
                    draft = CoreMeetingNoteDraft(
                        meetingId: meetingId, summaryEdited: text, decisionsEdited: draft?.decisionsEdited,
                        openQuestionsEdited: draft?.openQuestionsEdited, personalNotes: draft?.personalNotes,
                        lastEditedUnixMs: nowMs, lastRegeneratedSeenUnixMs: draft?.lastRegeneratedSeenUnixMs
                    )
                }
            }
        }
    }

    func scheduleDecisionsSave() {
        decisionsSaveTask?.cancel()
        let meetingId = meeting.id
        let items = decisionsDraftItems
        decisionsSaveTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: Self.autosaveDebounceNanoseconds)
            if Task.isCancelled { return }
            guard let store = appState.coreStore else { return }
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            CoreMemoryStore.accessQueue.async {
                _ = store.saveNoteOverrides(meetingId: meetingId, summaryEdited: nil, decisionsEdited: items, openQuestionsEdited: nil, nowUnixMs: nowMs)
                DispatchQueue.main.async {
                    draft = CoreMeetingNoteDraft(
                        meetingId: meetingId, summaryEdited: draft?.summaryEdited, decisionsEdited: items,
                        openQuestionsEdited: draft?.openQuestionsEdited, personalNotes: draft?.personalNotes,
                        lastEditedUnixMs: nowMs, lastRegeneratedSeenUnixMs: draft?.lastRegeneratedSeenUnixMs
                    )
                }
            }
        }
    }

    func scheduleOpenQuestionsSave() {
        openQuestionsSaveTask?.cancel()
        let meetingId = meeting.id
        let items = openQuestionsDraftItems
        openQuestionsSaveTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: Self.autosaveDebounceNanoseconds)
            if Task.isCancelled { return }
            guard let store = appState.coreStore else { return }
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            CoreMemoryStore.accessQueue.async {
                _ = store.saveNoteOverrides(meetingId: meetingId, summaryEdited: nil, decisionsEdited: nil, openQuestionsEdited: items, nowUnixMs: nowMs)
                DispatchQueue.main.async {
                    draft = CoreMeetingNoteDraft(
                        meetingId: meetingId, summaryEdited: draft?.summaryEdited, decisionsEdited: draft?.decisionsEdited,
                        openQuestionsEdited: items, personalNotes: draft?.personalNotes,
                        lastEditedUnixMs: nowMs, lastRegeneratedSeenUnixMs: draft?.lastRegeneratedSeenUnixMs
                    )
                }
            }
        }
    }

    // MARK: - Action items

    func persistActionItemCompleted(id: Int64, completed: Bool) {
        guard let store = appState.coreStore else { return }
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        CoreMemoryStore.accessQueue.async {
            _ = store.setMeetingActionItemCompleted(id: id, completed: completed, nowUnixMs: nowMs)
        }
    }

    func scheduleActionItemTextSave(id: Int64, text: String) {
        actionItemTextSaveTasks[id]?.cancel()
        guard let store = appState.coreStore else { return }
        actionItemTextSaveTasks[id] = Task { @MainActor in
            try? await Task.sleep(nanoseconds: Self.autosaveDebounceNanoseconds)
            if Task.isCancelled { return }
            let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
            CoreMemoryStore.accessQueue.async {
                _ = store.updateMeetingActionItemText(id: id, text: text, nowUnixMs: nowMs)
            }
        }
    }

    func deleteActionItem(id: Int64) {
        guard let store = appState.coreStore else { return }
        actionItemTextSaveTasks[id]?.cancel()
        actionItemTextSaveTasks[id] = nil
        actionItems.removeAll { $0.id == id }
        CoreMemoryStore.accessQueue.async {
            _ = store.deleteMeetingActionItem(id: id)
        }
    }

    func addActionItem() {
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        let orderIndex = nextActionItemOrderIndex(existing: actionItems)
        CoreMemoryStore.accessQueue.async {
            guard let newId = store.insertMeetingActionItem(meetingId: meetingId, text: "", orderIndex: orderIndex, nowUnixMs: nowMs) else { return }
            DispatchQueue.main.async {
                actionItems.append(CoreMeetingActionItem(
                    id: newId, meetingId: meetingId, text: "", completed: false, orderIndex: orderIndex,
                    source: "user", createdUnixMs: nowMs, updatedUnixMs: nowMs
                ))
            }
        }
    }

    /// `by` is `-1` for "move up" / `+1` for "move down" -- explicit buttons, not
    /// drag-and-drop-only, per the spec's accessibility requirement.
    func moveActionItem(id: Int64, by offset: Int) {
        guard let index = actionItems.firstIndex(where: { $0.id == id }) else { return }
        let newIndex = index + offset
        guard actionItems.indices.contains(newIndex) else { return }
        actionItems.swapAt(index, newIndex)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        // Same reasoning as the two bindings above: both moved rows' `updatedUnixMs` must
        // bump locally, in this same reorder, or `actionItemsHaveUserInteraction` reads a
        // stale (pre-reorder) timestamp for the rest of this view's lifetime.
        for i in [index, newIndex] {
            let item = actionItems[i]
            actionItems[i] = CoreMeetingActionItem(
                id: item.id, meetingId: item.meetingId, text: item.text, completed: item.completed,
                orderIndex: item.orderIndex, source: item.source, createdUnixMs: item.createdUnixMs, updatedUnixMs: nowMs
            )
        }
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        let orderedIds = actionItems.map(\.id)
        CoreMemoryStore.accessQueue.async {
            _ = store.reorderMeetingActionItems(meetingId: meetingId, orderedIds: orderedIds, nowUnixMs: nowMs)
        }
    }

    // MARK: - Regeneration + conflict resolution

    /// The no-conflict path: `regenerate()` only reaches this when NEITHER the draft nor
    /// the action items have anything a silent overwrite could clobber (see
    /// `regenerationNeedsConflictPrompt` and `actionItemsHaveUserInteraction`). Applies
    /// the fresh summary and REPLACES action items from the new generation -- not
    /// `seedMeetingActionItems`, which no-ops whenever any rows already exist (correct
    /// for the very first load, wrong here: rows always exist after that first load, so
    /// every later regeneration on an untouched meeting used to silently drop the new
    /// generated items -- Important #3 in the final review). `replaceMeetingActionItemsFromGenerated`
    /// is safe unconditionally in this branch precisely because we've already confirmed
    /// there's no `source == "user"` row and nothing completed/edited to lose.
    func applyRegeneratedSummary(_ summary: CoreMeetingSummary, newGenerationUnixMs: Int64) {
        summarySaveTask?.cancel()
        decisionsSaveTask?.cancel()
        openQuestionsSaveTask?.cancel()
        regeneratedSummary = summary
        setSummaryDraftTextProgrammatically(summary.tldr)
        decisionsDraftItems = summary.decisions
        openQuestionsDraftItems = summary.openQuestions
        guard let store = appState.coreStore else { return }
        let meetingId = meeting.id
        let texts = summary.actionItems
        CoreMemoryStore.accessQueue.async {
            _ = store.replaceMeetingActionItemsFromGenerated(meetingId: meetingId, texts: texts, nowUnixMs: newGenerationUnixMs)
            let refreshed = store.listMeetingActionItems(meetingId: meetingId)
            DispatchQueue.main.async {
                actionItems = refreshed
            }
        }
    }

    func resolveRegenerationConflict(_ choice: RegenerationConflictChoice, conflict: PendingRegenerationConflict) {
        guard let store = appState.coreStore else {
            pendingConflict = nil
            return
        }
        let meetingId = meeting.id
        let summary = conflict.summary
        let newGenerationUnixMs = conflict.newGenerationUnixMs
        switch choice {
        case .replace:
            summarySaveTask?.cancel()
            decisionsSaveTask?.cancel()
            openQuestionsSaveTask?.cancel()
            CoreMemoryStore.accessQueue.async {
                _ = store.resetMeetingNoteDraft(meetingId: meetingId, nowUnixMs: newGenerationUnixMs)
                _ = store.replaceMeetingActionItemsFromGenerated(meetingId: meetingId, texts: summary.actionItems, nowUnixMs: newGenerationUnixMs)
                _ = store.markMeetingRegenerationSeen(meetingId: meetingId, regeneratedUnixMs: newGenerationUnixMs)
                let refreshedDraft = store.getMeetingNoteDraft(meetingId: meetingId)
                let refreshedItems = store.listMeetingActionItems(meetingId: meetingId)
                DispatchQueue.main.async {
                    draft = refreshedDraft
                    actionItems = refreshedItems
                    regeneratedSummary = summary
                    setSummaryDraftTextProgrammatically(summary.tldr)
                    decisionsDraftItems = summary.decisions
                    openQuestionsDraftItems = summary.openQuestions
                    pendingConflict = nil
                }
            }
        case .keepMine:
            CoreMemoryStore.accessQueue.async {
                _ = store.markMeetingRegenerationSeen(meetingId: meetingId, regeneratedUnixMs: newGenerationUnixMs)
                DispatchQueue.main.async {
                    // The generated columns are already updated (existing regenerate()
                    // call, unmodified) -- refresh the provider/model attribution and the
                    // "no override yet" fallback path, but leave the user's summary/
                    // decisions/open-questions overrides (and the local fields showing
                    // them) untouched.
                    regeneratedSummary = summary
                    pendingConflict = nil
                }
            }
        case .compare:
            break // RegenerationConflictSheet handles this entirely with its own @State.
        }
    }

    static func formattedMeetingTime(startUnixMs: Int64, endUnixMs: Int64?) -> String {
        let start = Date(timeIntervalSince1970: TimeInterval(startUnixMs) / 1000)
        let startText = start.formatted(date: .abbreviated, time: .shortened)
        guard let endUnixMs else { return startText }
        let end = Date(timeIntervalSince1970: TimeInterval(endUnixMs) / 1000)
        let minutes = Int((end.timeIntervalSince1970 - start.timeIntervalSince1970) / 60)
        return String(localized: "\(startText) · \(minutes) min")
    }
}

/// Pure helpers for the "— rejoined HH:MM —" dividers of a continued meeting's transcript.
/// The label matches core's `meeting_transcript_text` (local time, from the part's start).
enum MeetingDetailLogic {
    enum SummaryPlaceholder: Equatable { case transcribing, refusedForExclusion, none }

    /// What the empty summary box says: transcribing wins, then core's exclusion refusal, else "No summary yet.".
    static func summaryPlaceholder(processing: Bool, refusedForExclusion: Bool) -> SummaryPlaceholder {
        if processing { return .transcribing }
        return refusedForExclusion ? .refusedForExclusion : .none
    }

    /// Whether the reading view offers a Regenerate next to the "no summary" message: only once the
    /// meeting is over and transcribed, never while a summary is being made, and never in edit mode
    /// (which has its own Regenerate).
    static func showsRegenerateWithoutSummary(isCompleted: Bool, hasSummaryContent: Bool, hasTranscript: Bool, isProcessing: Bool, isRegenerating: Bool, isEditing: Bool) -> Bool {
        isCompleted && !hasSummaryContent && hasTranscript && !isProcessing && !isRegenerating && !isEditing
    }

    private static let dividerPrefix = "\u{2014} rejoined "
    private static let dividerSuffix = " \u{2014}"

    static func dividerLabel(startUnixMs: Int64) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "HH:mm"
        return dividerPrefix + f.string(from: Date(timeIntervalSince1970: Double(startUnixMs) / 1000)) + dividerSuffix
    }

    /// One divider per part after the first, at the part's offset (centiseconds) from part 1.
    static func dividers(parts: [CoreMeetingPart]) -> [(beforeStartCs: Int64, label: String)] {
        guard let first = parts.first else { return [] }
        return parts.dropFirst().map { ((($0.startUnixMs - first.startUnixMs) / 10), dividerLabel(startUnixMs: $0.startUnixMs)) }
    }

    /// Segment index -> the divider shown before it: the first segment at or past a divider's
    /// offset gets it; a divider no segment reaches is dropped, and when two reach the same
    /// segment the later one wins (as in core).
    static func dividerLabels(segmentStartCs: [Int64], dividers: [(beforeStartCs: Int64, label: String)]) -> [Int: String] {
        var out: [Int: String] = [:]
        for d in dividers {
            if let i = segmentStartCs.firstIndex(where: { $0 >= d.beforeStartCs }) { out[i] = d.label }
        }
        return out
    }

    /// The parts' transcript files in order, a divider before each later part that has one.
    static func joinedTranscript(parts: [CoreMeetingPart], read: (String) -> String?) -> String? {
        var pieces: [String] = []
        for (i, p) in parts.enumerated() {
            guard let path = p.transcriptPath, let text = read(path),
                  !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { continue }
            if i > 0 { pieces.append(dividerLabel(startUnixMs: p.startUnixMs)) }
            pieces.append(text.trimmingCharacters(in: .newlines))
        }
        return pieces.isEmpty ? nil : pieces.joined(separator: "\n")
    }

    /// The stored divider (English, `HH:mm`) as shown: the time in the user's format, "rejoined" translated.
    static func renderedDivider(_ label: String) -> String {
        guard label.hasPrefix(dividerPrefix), label.hasSuffix(dividerSuffix) else { return label }
        let hhmm = label.dropFirst(dividerPrefix.count).dropLast(dividerSuffix.count).split(separator: ":")
        guard hhmm.count == 2, let h = Int(hhmm[0]), let m = Int(hhmm[1]),
              let date = Calendar.current.date(bySettingHour: h, minute: m, second: 0, of: Date()) else { return label }
        let time = date.formatted(date: .omitted, time: .shortened)
        return "\u{2014} " + String(localized: "rejoined \(time)") + " \u{2014}"
    }

    /// Stored speaker labels ("Me", "Others", "Speaker N") translated for display; names pass through.
    static func displaySpeaker(_ stored: String) -> String {
        switch stored {
        case "Me": return String(localized: "Me")
        case "Others": return String(localized: "Others")
        default:
            if stored.hasPrefix("Speaker "), let n = Int(stored.dropFirst("Speaker ".count)) {
                return String(localized: "Speaker \(n)")
            }
            return stored
        }
    }

    /// A resolved label as shown: a guessed name reads "Sam?".
    static func displaySpeaker(_ label: String, guess: Bool) -> String {
        guess ? "\(label)?" : displaySpeaker(label)
    }

    /// "Speaker N" is speaker id N-1 (the id core names); nil for "Me", "Others" or a name.
    static func speakerId(rawLabel: String) -> Int? {
        guard rawLabel.hasPrefix("Speaker "), let n = Int(rawLabel.dropFirst("Speaker ".count)), n >= 1 else { return nil }
        return n - 1
    }

    /// UserDefaults key: the user has confirmed or fixed a speaker, so the first-time tip is retired.
    static let speakerTipDoneKey = "speakerNamingTipDone"

    /// The first-time tip above the transcript: shown while no speaker was ever confirmed or fixed on this
    /// device and at least one line carries a nameable "Speaker N" label.
    static func speakerTipShown(rawLabels: [String], partCount: Int, done: Bool) -> Bool {
        !done && rawLabels.contains { speakerMenuOffered(rawLabel: $0, partCount: partCount) }
    }

    /// Only a diarized speaker of a single-part meeting can be named (parts diarize apart).
    static func speakerMenuOffered(rawLabel: String, partCount: Int) -> Bool {
        speakerId(rawLabel: rawLabel) != nil && partCount <= 1
    }

    /// "Confirm all" is offered while any shown name is a guess.
    static func confirmAllOffered(names: [String: CoreDisplayLabel]) -> Bool {
        names.values.contains { $0.guess && $0.personKey != nil }
    }

    /// How many people the shown guesses name (two speakers guessed as one person count once).
    static func guessedNameCount(names: [String: CoreDisplayLabel]) -> Int {
        Set(names.values.filter(\.guess).compactMap(\.personKey)).count
    }

    /// The line above the transcript while names are guessed (#1284): how many, and what confirming does.
    static func guessedNamesLine(count: Int) -> String {
        count == 1
            ? String(localized: "Whimbrel guessed 1 name in this meeting, marked with ?. Check it, then confirm, to teach Whimbrel this voice.", comment: "Above a meeting transcript while one speaker's name is a guess (shown with ?). Confirming it teaches Whimbrel that voice.")
            : String(localized: "Whimbrel guessed \(count) names in this meeting, marked with ?. Check them, then confirm, to teach Whimbrel these voices.", comment: "Above a meeting transcript while several speakers' names are guesses (shown with ?). The number is always 2 or more.")
    }

    /// The button next to that line: confirms every guess at once.
    static func confirmGuessesTitle(count: Int) -> String {
        count == 1
            ? String(localized: "Confirm name", comment: "Meeting transcript: confirms the one guessed speaker name so the voice is remembered.")
            : String(localized: "Confirm all names", comment: "Meeting transcript: confirms every guessed speaker name at once so their voices are remembered.")
    }

    enum SpeakerMenuItem: Equatable {
        case confirm(name: String, personKey: String)
        case invitee(CoreAttendee)
        case someoneElse
    }

    /// "Yes, that's X" for a guess (confirming the person X is, by key: two invitees can share
    /// a name), then each invitee, then "Someone else…".
    static func speakerMenuItems(shown: CoreDisplayLabel, invitees: [CoreAttendee]) -> [SpeakerMenuItem] {
        var items: [SpeakerMenuItem] = []
        if shown.guess, let personKey = shown.personKey {
            items.append(.confirm(name: shown.label, personKey: personKey))
        }
        return items + invitees.map(SpeakerMenuItem.invitee) + [.someoneElse]
    }

    static func clock(_ startCs: Int64) -> String {
        let seconds = Int(startCs / 100)
        return String(format: "%d:%02d", seconds / 60, seconds % 60)
    }

    /// What Copy puts on the clipboard. Once a speaker has a name, the rows as shown (guesses as
    /// "Sam?"); otherwise the transcript file, falling back to the rows.
    static func transcriptCopyText(fileText: String?, segments: [CoreMeetingTranscriptSegment], names: [String: CoreDisplayLabel]) -> String {
        let named = names.contains { $0.key != $0.value.label }
        if !named, let fileText, !fileText.isEmpty { return fileText }
        return segments.map { segment in
            let shown = names[segment.speakerLabel]
            let speaker = shown.map { $0.guess ? "\($0.label)?" : $0.label } ?? segment.speakerLabel
            return "\(speaker) (\(clock(segment.startCs))): \(segment.text)"
        }.joined(separator: "\n")
    }

    /// A meeting's title is shown as stored: the "Meeting" placeholder is a sentinel, never translated.
    static func displayTitle(_ title: String) -> String { title }

    /// Splits transcript text at its divider lines: each chunk's label is the divider above it.
    static func splitAtDividers(_ text: String) -> [(label: String?, body: String)] {
        var out: [(label: String?, body: String)] = [(nil, "")]
        for line in text.components(separatedBy: "\n") {
            if line.hasPrefix(dividerPrefix), line.hasSuffix(dividerSuffix) {
                out.append((line, ""))
            } else {
                out[out.count - 1].body += out[out.count - 1].body.isEmpty ? line : "\n" + line
            }
        }
        return out.filter { $0.label != nil || !$0.body.isEmpty }
    }
}

/// The line under a summary that Whimbrel AI was meant to write but another model did, with the
/// way back: "Re-summarize with Whimbrel", or "Sign in to Whimbrel" when signing in is the fix.
struct SummaryFallbackNoticeView: View {
    @EnvironmentObject private var appState: AppState
    @Environment(\.openSettings) private var openSettings
    let fallback: CoreSummaryFallback
    let isWorking: Bool
    let errorMessage: String?
    let canResummarize: Bool
    let onResummarize: () -> Void
    /// Whether this Mac has Whimbrel credentials now; re-read when the app returns from Settings.
    @State private var signedIn = false

    private func refreshSignedIn() { signedIn = appState.routing.whimbrelCredentialsProvider() != nil }

    var body: some View {
        VStack(alignment: .leading, spacing: Spacing.xs) {
            Text(SummaryFallbackNotice.line(for: fallback))
                .font(.whimbrelBody(.caption))
                .foregroundStyle(Color.whimbrelTextSecondary)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityIdentifier("summary-fallback-notice")
            HStack(spacing: Spacing.sm) {
                switch SummaryFallbackNotice.action(signedIn: signedIn) {
                case .signIn:
                    Button("Sign in to Whimbrel") {
                        appState.pendingSettingsSection = .devices
                        openSettings()
                    }
                    .buttonStyle(.whimbrelSecondary)
                    .controlSize(.small)
                case .resummarize:
                    Button(isWorking ? "Re-summarizing…" : "Re-summarize with Whimbrel", action: onResummarize)
                        .buttonStyle(.whimbrelSecondary)
                        .controlSize(.small)
                        .disabled(isWorking || !canResummarize)
                }
                if isWorking { ProgressView().controlSize(.small) }
            }
            if let errorMessage {
                Text(errorMessage)
                    .font(.whimbrelBody(.caption2))
                    .foregroundStyle(Color.whimbrelError)
            }
        }
        .onAppear { refreshSignedIn() }
        .onReceive(NotificationCenter.default.publisher(for: NSApplication.didBecomeActiveNotification)) { _ in refreshSignedIn() }
    }
}
