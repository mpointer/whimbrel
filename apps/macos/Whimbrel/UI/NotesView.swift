import SwiftUI

// The Notes page (issue 1402): the list grouped by topic on the left, the note on the right. Hidden unless
// `NotesSwitch.enabled`. Store calls run on `CoreMemoryStore.accessQueue`, never the main thread; looking for a topic
// to offer runs on the slow lane.

/// A message the editor shows under the note.
enum NoteMessage: Equatable {
    case full, saveFailed, savedAsNew
    /// A topic of that name is already there.
    case topicExists(TopicRef)

    var text: String {
        switch self {
        case .full: String(localized: "This note is full. Start a new note to keep writing.")
        case .saveFailed: String(localized: "This note could not be saved. Your text is still here.")
        case .savedAsNew: String(localized: "This note was deleted. Your text was saved as a new note.")
        case .topicExists(let topic): String(localized: "A topic named \(topic.name) already exists.")
        }
    }
}

/// A note that left the list and is deleted when Undo ends or the app closes. Until then nothing is deleted, so there
/// is always a body to bring back.
struct PendingNoteDelete: Equatable {
    let id: String
    /// The text the core holds for the note when the person chose Delete: it deletes only while the note still reads so.
    let seen: String
}

/// What the editor held when the page went away with text that could not be stored.
struct UnsavedNote: Equatable {
    var draft: NoteDraft
    var fileUnder: String?
    var message: NoteMessage?
}

/// Keeps every `UnsavedNote` while the Notes page is away (`AppState.unsavedNote`). The page's model goes away with the
/// page; this does not. It can hold more than one: the page may come back straight into another note (New note, a note
/// opened from elsewhere), which leaves the kept one here, and that note's text may not be storable either. If the app
/// closes meanwhile, storing each text is tried once more.
@MainActor
final class UnsavedNoteHolder {
    private var held: [(note: UnsavedNote, lastTry: (UnsavedNote) -> Void)] = []
    private var quitObserver: NSObjectProtocol?

    /// The note the page shows next: the one kept longest.
    var kept: UnsavedNote? { held.first?.note }
    /// How many notes are kept.
    var count: Int { held.count }

    init() {
        quitObserver = NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.appWillClose() }
        }
    }

    deinit {
        if let quitObserver { NotificationCenter.default.removeObserver(quitObserver) }
    }

    /// Keeps the note after the ones already kept: none is replaced. `lastTry` stores its text when the app closes
    /// before the page shows it again.
    func keep(_ note: UnsavedNote, lastTry: @escaping (UnsavedNote) -> Void) {
        held.append((note, lastTry))
    }

    /// Hands the note kept longest back to the page. The others stay for the next time the editor is empty.
    func take() -> UnsavedNote? {
        held.isEmpty ? nil : held.removeFirst().note
    }

    /// The app is closing: every kept text gets its last try, oldest first.
    func appWillClose() {
        let all = held
        held = []
        for entry in all { entry.lastTry(entry.note) }
    }
}

@MainActor
final class NotesModel: ObservableObject {
    /// How long Undo stays after a delete.
    nonisolated static let undoSeconds: Double = 10
    /// How long after the last key the note is saved.
    nonisolated static let saveDelaySeconds: Double = 1
    /// How long after the last key typing counts as settled, and a topic is looked for.
    nonisolated static let suggestDelaySeconds: Double = 3

    @Published private(set) var notes: [StoredNoteSummary] = []
    @Published private(set) var topics: [TopicRef] = []
    @Published private(set) var loaded = false
    @Published var query = ""
    /// The open note; nil when none is.
    @Published private(set) var draft: NoteDraft?
    /// The open note's topics and the topic offered for it.
    @Published private(set) var noteTopics: [TopicRef] = []
    @Published private(set) var suggestion: TopicRef?
    @Published var message: NoteMessage?
    @Published private(set) var pendingDelete: PendingNoteDelete?
    /// The devices holding notes sync back until they update, by sync id. Empty: notes sync.
    @Published private(set) var waiting: [String] = []
    /// The device "Remove this device" asks about.
    @Published var removing: String?

    private let store: (any NoteStore)?
    private let queue: DispatchQueue
    /// The slow lane: the one place a topic is looked for, since that may load the local model. Nil: none is offered.
    private let slowStore: (any NoteStore)?
    private let slowQueue: DispatchQueue
    private let unsaved: UnsavedNoteHolder?
    private let deviceId: String
    /// "Remove this device", the one client deletes use: stops counting a device that will never update.
    private let retireDevice: ((String) async -> Bool)?
    /// A topic a new note is filed under once it is first saved (New note from a topic page).
    private var fileUnder: String?
    private var saving = false
    private var saveTask: Task<Void, Never>?
    private var suggestTask: Task<Void, Never>?
    private var undoTask: Task<Void, Never>?
    private var quitObserver: NSObjectProtocol?

    init(
        store: (any NoteStore)?, queue: DispatchQueue = CoreMemoryStore.accessQueue,
        slowStore: (any NoteStore)? = nil, slowQueue: DispatchQueue = CoreMemoryStore.slowLaneQueue,
        unsaved: UnsavedNoteHolder? = nil, deviceId: String, retireDevice: ((String) async -> Bool)? = nil
    ) {
        self.store = store
        self.queue = queue
        self.slowStore = slowStore
        self.slowQueue = slowQueue
        self.unsaved = unsaved
        self.deviceId = deviceId
        self.retireDevice = retireDevice
        // The app closing ends Undo: the delete is made, and the open note is saved.
        quitObserver = NotificationCenter.default.addObserver(forName: NSApplication.willTerminateNotification, object: nil, queue: .main) { [weak self] _ in
            MainActor.assumeIsolated { self?.appWillClose() }
        }
    }

    deinit {
        if let quitObserver { NotificationCenter.default.removeObserver(quitObserver) }
    }

    /// The list as shown: without the note waiting to be deleted.
    var shownNotes: [StoredNoteSummary] { notes.filter { $0.id != pendingDelete?.id } }

    var groups: [NoteGroup] { NotesLogic.groups(shownNotes, topics: topics, unfiledTitle: String(localized: "Unfiled")) }

    var text: String {
        get { draft?.text ?? "" }
        set {
            guard draft != nil, draft?.text != newValue else { return }
            draft?.text = newValue
            if message == .full, !NotesLogic.isFull(newValue) { message = nil }
            scheduleSave()
            scheduleSuggestion()
        }
    }

    // MARK: Reading

    private func read<T: Sendable>(_ body: @escaping @Sendable (any NoteStore) -> T) async -> T? {
        guard let store else { return nil }
        return await Self.run(on: queue, store, body)
    }

    private static func run<T: Sendable>(on queue: DispatchQueue, _ store: any NoteStore, _ body: @escaping @Sendable (any NoteStore) -> T) async -> T {
        nonisolated(unsafe) let unsafeStore = store
        return await withCheckedContinuation { continuation in
            queue.async { continuation.resume(returning: body(unsafeStore)) }
        }
    }

    /// A note was saved, filed, unfiled or deleted here: the list reads again, and Home is told (its note marks and
    /// Recent notes).
    private func storeChanged() async {
        NotificationCenter.default.post(name: NotesSwitch.notesDidChange, object: nil)
        await reload()
    }

    func reload() async {
        let query = query.trimmingCharacters(in: .whitespacesAndNewlines)
        let result = await read { store in (store.noteList(query: query), store.noteTopicChoices(), store.notesWaitingDeviceIds()) }
        if let list = result?.0 { notes = list }
        if let named = result?.1 { topics = named }
        waiting = result?.2 ?? []
        loaded = true
    }

    /// The page is back: shows the text it could not store when it went away, and tries to store it again.
    func restore() async {
        guard draft == nil, let kept = unsaved?.take() else { return }
        draft = kept.draft
        fileUnder = kept.fileUnder
        message = kept.message
        await save()
        await reloadTopicLine()
    }

    /// A sync round ended: takes the notes other computers changed. With nothing unsaved here the open note shows
    /// the new text; with unsaved typing it is left alone, and the next save keeps both texts.
    func syncRoundEnded() async {
        let changed = await read { $0.notesTakeChanged() } ?? []
        if let id = draft?.id, changed.contains(id) {
            let result = await read { $0.noteGet(id: id) }
            if draft?.id == id, var now = draft {
                if let note = result??.note {
                    if now.changedElsewhere(note) { draft = now }
                } else if result??.status == "missing", now.text == now.loaded {
                    // Deleted on another computer, with nothing typed here.
                    draft = nil
                }
            }
        }
        await reload()
        await reloadTopicLine()
    }

    /// The user confirmed "Remove this device" for the device asked about.
    func removeWaitingDevice() async {
        guard let id = removing else { return }
        removing = nil
        guard let retireDevice, await retireDevice(id) else { return }
        waiting.removeAll { $0 == id }
    }

    /// The open note's topics. The topic Whimbrel offers is not read here: see `suggest()`.
    private func reloadTopicLine() async {
        guard let id = draft?.id else {
            noteTopics = []
            suggestion = nil
            return
        }
        let found = await read { $0.noteTopics(id: id) }
        guard draft?.id == id else { return }
        noteTopics = found ?? []
        if !noteTopics.isEmpty { suggestion = nil }
    }

    private func scheduleSuggestion(after seconds: Double = NotesModel.suggestDelaySeconds) {
        suggestTask?.cancel()
        suggestTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(seconds))
            guard !Task.isCancelled else { return }
            await self?.suggest()
        }
    }

    /// Looks for a topic to offer, on the slow lane: it may load the local model, which must never hold the store
    /// the screens read. Only for a stored, unfiled note, when it opens or its typing has settled.
    private func suggest() async {
        guard let slowStore, let current = draft, let id = current.id, !current.needsSave, noteTopics.isEmpty else { return }
        let found = await Self.run(on: slowQueue, slowStore) { $0.noteSuggestedTopic(id: id) }
        guard !Task.isCancelled, draft?.id == id, noteTopics.isEmpty else { return }
        suggestion = found
    }

    // MARK: Opening and closing

    /// Opens a note. What the editor held is stored first; if it cannot be, it stays open with its message. Text kept
    /// from before the page went away counts as what the editor held: it is shown and stored first.
    func open(_ id: String) async {
        await restore()
        guard draft?.id != id, await close() else { return }
        let result = await read { $0.noteGet(id: id) }
        guard let note = result??.note else {
            await reload()
            return
        }
        message = nil
        draft = NoteDraft(id: note.id, loaded: note.body, text: note.body)
        await reloadTopicLine()
        scheduleSuggestion(after: 0)
    }

    /// A new, empty note. It is created in the store with its first text. `topicKey`: file it there once it is.
    /// What the editor held is stored first; if it cannot be, it stays open with its message.
    ///
    /// On a full note this is how the person keeps writing ("Start a new note to keep writing"): the note keeps what
    /// fits, and the new note starts with the rest, under the same topic.
    func newNote(topicKey: String? = nil) async {
        // Text kept from before the page went away comes first: the new note waits until that text is stored.
        await restore()
        var carried = ""
        var topicKey = topicKey
        if let current = draft, NotesLogic.isFull(current.text) {
            let pieces = NotesLogic.pieces(current.text)
            carried = pieces.dropFirst().joined()
            topicKey = topicKey ?? noteTopics.first?.key ?? fileUnder
            draft?.text = pieces[0]
            if message == .full { message = nil }
        }
        guard await close() else {
            // The part that fits could not be stored either: everything stays in the open note.
            if !carried.isEmpty, let kept = draft?.text {
                draft?.text = kept + carried
                message = .full
            }
            return
        }
        message = nil
        fileUnder = topicKey
        draft = NoteDraft(id: nil, loaded: "", text: carried)
        noteTopics = []
        suggestion = nil
        if !carried.isEmpty { await save() }
    }

    /// Stores what the editor holds and lets the note go (another note opens, the page goes away). False: the text
    /// could not be stored (the save failed, or the note is full), so the note stays open with its message.
    @discardableResult
    func close() async -> Bool {
        saveTask?.cancel()
        suggestTask?.cancel()
        await saveInFlightEnded()
        // More than once only when the person typed while a save ran.
        for _ in 0..<3 where draft?.needsSave == true {
            await save()
            if message == .full || message == .saveFailed { break }
        }
        guard let current = draft else { return true }
        if current.needsSave {
            if message != .full, message != .saveFailed {
                message = NotesLogic.isFull(current.text) ? .full : .saveFailed
            }
            return false
        }
        if let id = current.id {
            _ = await read { $0.noteEditorClosed(id: id) }
        }
        draft = nil
        fileUnder = nil
        return true
    }

    /// The page is going away: the open note is stored and a waiting delete is made. Text that cannot be stored is
    /// kept outside this model, which goes away with the page, and shown again on return.
    func leavePage() async {
        if await !close(), let current = draft {
            let (store, queue, device) = (store, queue, deviceId)
            unsaved?.keep(UnsavedNote(draft: current, fileUnder: fileUnder, message: message)) { note in
                guard let store else { return }
                nonisolated(unsafe) let unsafeStore = store
                queue.sync { Self.storeAtQuit(unsafeStore, delete: nil, draft: note.draft, fileUnder: note.fileUnder, deviceId: device) }
            }
        }
        await commitDelete()
    }

    /// Waits for a save that is running, so its answer is applied before anything else is done with the note.
    private func saveInFlightEnded() async {
        while saving { try? await Task.sleep(for: .milliseconds(20)) }
    }

    // MARK: Saving

    private func scheduleSave() {
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.saveDelaySeconds))
            guard !Task.isCancelled else { return }
            await self?.save()
        }
    }

    /// Saves the text on screen. One save at a time: a later one waits for the running one's answer, so when this
    /// returns the text was stored or a message says why not.
    func save() async {
        await saveInFlightEnded()
        guard let current = draft, current.needsSave else { return }
        if NotesLogic.isFull(current.text) {
            message = .full
            return
        }
        saving = true
        let sent = current.text
        let (id, loadedText, device) = (current.id, current.loaded, deviceId)
        let result = await read { store in
            id.map { store.noteSave(id: $0, loaded: loadedText, body: sent, deviceId: device) } ?? store.noteCreate(body: sent, deviceId: device)
        }
        saving = false
        // The note on screen may have changed while the save ran.
        guard var now = draft, now.id == id else { return }
        let effect = now.finished(sent: sent, result: result ?? nil)
        draft = now
        if effect != .failed, effect != .full, message == .saveFailed { message = nil }
        switch effect {
        case .none, .saveAgain: break
        case .reloadList:
            if id == nil { await fileNewNote() }
            await storeChanged()
            await reloadTopicLine()
        case .saveAsNew:
            // Deleted while open: the text on screen becomes a new note. It is never dropped.
            draft = NoteDraft(id: nil, loaded: "", text: now.text)
            await save()
            if draft?.id != nil { message = .savedAsNew }
            return
        case .close:
            draft = nil
            await storeChanged()
            return
        case .full: message = .full
        case .failed: message = .saveFailed
        }
        if effect != .failed, effect != .full, draft?.needsSave == true { await save() }
    }

    /// A note made from a topic page is filed there with its first save.
    private func fileNewNote() async {
        guard let key = fileUnder, let id = draft?.id else { return }
        fileUnder = nil
        _ = await read { $0.noteFile(id: id, topicKey: key) }
    }

    // MARK: Topics

    /// The open note's id once its text is stored. A new note gets its id from its first save, so a save that is
    /// running is waited for: the choice of a topic is never made against a note that has no id yet.
    private func storedNoteId() async -> String? {
        saveTask?.cancel()
        await save()
        return draft?.id
    }

    func file(under topic: TopicRef) async {
        guard let id = await storedNoteId() else { return }
        if case .topicExists = message { message = nil }
        _ = await read { $0.noteFile(id: id, topicKey: topic.key) }
        await storeChanged()
        await reloadTopicLine()
    }

    func unfile(from topic: TopicRef) async {
        guard let id = draft?.id else { return }
        _ = await read { $0.noteUnfile(id: id, topicKey: topic.key) }
        await storeChanged()
        await reloadTopicLine()
    }

    func leaveUnfiled() async {
        guard let id = draft?.id else { return }
        suggestTask?.cancel()
        suggestion = nil
        _ = await read { $0.noteLeaveUnfiled(id: id) }
    }

    /// Creates a topic and files the note under it. A name that is taken asks first ("Use that topic").
    func createTopic(named name: String) async {
        let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        if let existing = NotesLogic.topicNamed(name, in: topics) {
            message = .topicExists(existing)
            return
        }
        guard let id = await storedNoteId() else { return }
        let result = await read { $0.noteCreateTopicAndFile(id: id, name: name) }
        if let topic = result??.topic, result??.existed == true { message = .topicExists(topic) }
        await storeChanged()
        await reloadTopicLine()
    }

    // MARK: Deleting

    /// The first line of the open note, for the delete question; "Note" when it has none.
    var deleteTitle: String { NotesLogic.firstLine(text) ?? String(localized: "Note") }

    /// The note leaves the list at once. The delete is made when Undo ends or the app closes.
    func deleteOpenNote() async {
        saveTask?.cancel()
        suggestTask?.cancel()
        await saveInFlightEnded()
        guard let current = draft else { return }
        await commitDelete()
        draft = nil
        message = nil
        fileUnder = nil
        guard let id = current.id else { return }
        // The delete names the text the core really holds. That is the text on screen only when it could be stored
        // (so Undo brings it back); a full note or a failed save leaves the text loaded before.
        var seen = current.loaded
        if current.needsSave, !NotesLogic.isFull(current.text) {
            let (sent, loadedText, device) = (current.text, current.loaded, deviceId)
            let result = await read { $0.noteSave(id: id, loaded: loadedText, body: sent, deviceId: device) }
            seen = NoteDraft.storedText(after: result ?? nil, sent: sent, loaded: loadedText)
        }
        pendingDelete = PendingNoteDelete(id: id, seen: seen)
        undoTask?.cancel()
        undoTask = Task { [weak self] in
            try? await Task.sleep(for: .seconds(Self.undoSeconds))
            guard !Task.isCancelled else { return }
            await self?.commitDelete()
        }
    }

    /// Brings the note back: nothing was deleted yet.
    func undoDelete() async {
        undoTask?.cancel()
        guard let pending = pendingDelete else { return }
        pendingDelete = nil
        await open(pending.id)
    }

    /// Makes the delete. A note another computer changed meanwhile is kept, and shows its new text.
    func commitDelete() async {
        undoTask?.cancel()
        guard let pending = pendingDelete else { return }
        let device = deviceId
        _ = await read { $0.noteDelete(id: pending.id, seen: pending.seen, deviceId: device) }
        pendingDelete = nil
        await storeChanged()
    }

    /// The app is closing: there is no time to wait, so the delete and the last save are made here, on the store's queue.
    private func appWillClose() {
        guard let store else { return }
        let (pending, current, key, device) = (pendingDelete, draft, fileUnder, deviceId)
        pendingDelete = nil
        nonisolated(unsafe) let unsafeStore = store
        queue.sync { Self.storeAtQuit(unsafeStore, delete: pending, draft: current, fileUnder: key, deviceId: device) }
    }

    /// The last calls before the app closes; runs on the store's queue. Nothing can be shown or asked now, so a full
    /// note is not dropped: its first 100,000 characters stay in the note and the rest is kept as notes of its own,
    /// under the same topics.
    nonisolated static func storeAtQuit(_ store: any NoteStore, delete: PendingNoteDelete?, draft: NoteDraft?, fileUnder: String?, deviceId: String) {
        if let delete { _ = store.noteDelete(id: delete.id, seen: delete.seen, deviceId: deviceId) }
        guard let draft, draft.needsSave else { return }
        var pieces = NotesLogic.pieces(draft.text).filter { !NotesLogic.isEmpty($0) }
        guard !pieces.isEmpty else { return }
        let first = pieces.removeFirst()
        var topicKeys = fileUnder.map { [$0] } ?? []
        var firstId = draft.id
        if let id = draft.id {
            let result = store.noteSave(id: id, loaded: draft.loaded, body: first, deviceId: deviceId)
            topicKeys += store.noteTopics(id: id).map(\.key)
            store.noteEditorClosed(id: id)
            switch result?.status {
            // Deleted for good with its client: nothing of it is kept.
            case "purged": return
            // Deleted while open: the text is kept as a new note.
            case "missing": firstId = store.noteCreate(body: first, deviceId: deviceId)?.note?.id
            default: break
            }
        } else {
            firstId = store.noteCreate(body: first, deviceId: deviceId)?.note?.id
        }
        if let firstId, let key = fileUnder { _ = store.noteFile(id: firstId, topicKey: key) }
        for piece in pieces {
            guard let id = store.noteCreate(body: piece, deviceId: deviceId)?.note?.id else { continue }
            for key in topicKeys { _ = store.noteFile(id: id, topicKey: key) }
        }
    }
}

struct NotesView: View {
    @EnvironmentObject var appState: AppState
    @StateObject private var model: NotesModel
    @State private var confirmsDelete = false
    @State private var namesTopic = false
    @State private var topicName = ""
    @FocusState private var editorFocused: Bool

    init(store: CoreMemoryStore?, slowStore: CoreMemoryStore?, unsaved: UnsavedNoteHolder, deviceId: String, retireDevice: ((String) async -> Bool)? = nil) {
        _model = StateObject(wrappedValue: NotesModel(store: store, slowStore: slowStore, unsaved: unsaved, deviceId: deviceId, retireDevice: retireDevice))
    }

    var body: some View {
        HStack(spacing: 0) {
            list.frame(width: 280)
            Divider().overlay(Color.whimbrelBorder)
            editor.frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(Color.whimbrelBackgroundPage)
        .task {
            await model.restore()
            await model.reload()
        }
        .task(id: model.query) {
            try? await Task.sleep(for: .milliseconds(250))
            guard !Task.isCancelled else { return }
            await model.reload()
        }
        // "New note" from the menu, the shortcut or a topic page.
        .task(id: appState.newNoteRequest) {
            guard let request = appState.newNoteRequest else { return }
            // Taken once: coming back to the page later must not start another note.
            appState.newNoteRequest = nil
            await model.newNote(topicKey: request.topicKey)
            editorFocused = true
        }
        // A note opened from elsewhere (a topic page, a citation).
        .task(id: appState.noteToOpen) {
            guard let id = appState.noteToOpen else { return }
            appState.noteToOpen = nil
            await model.open(id)
        }
        // Each sync round: notes other computers changed, and the devices still holding sync back.
        .onReceive(appState.contentSyncCoordinator.$lastSyncedAt.dropFirst()) { _ in Task { await model.syncRoundEnded() } }
        .alert(
            ClientCopy.removeDeviceTitle,
            isPresented: Binding(get: { model.removing != nil }, set: { if !$0 { model.removing = nil } })
        ) {
            Button("Remove", role: .destructive) { Task { await model.removeWaitingDevice() } }
            Button("Cancel", role: .cancel) { model.removing = nil }
        } message: {
            Text(verbatim: ClientCopy.removeDeviceMessage)
        }
        // Leaving the page saves the note and ends Undo: the model goes away with the page. Text that could not be
        // stored is kept in `appState.unsavedNote` and shown again on return.
        .onDisappear { Task { await model.leavePage() } }
        .confirmationDialog(
            String(localized: "Delete \"\(model.deleteTitle)\"? It will be removed from all your computers."),
            isPresented: $confirmsDelete, titleVisibility: .visible
        ) {
            Button("Delete note", role: .destructive) { Task { await model.deleteOpenNote() } }
            Button("Cancel", role: .cancel) {}
        }
        .sheet(isPresented: $namesTopic) { newTopicSheet }
    }

    // MARK: The list

    private var list: some View {
        VStack(alignment: .leading, spacing: Spacing.sm) {
            HStack(spacing: Spacing.sm) {
                RestyledTextField(placeholder: "Search notes", text: $model.query)
                Button("New note") { appState.newNote() }.restyledButton(.primary)
            }
            .padding([.horizontal, .top], Spacing.md)
            if !model.waiting.isEmpty { waitingLine }
            if model.loaded && model.shownNotes.isEmpty {
                Text(verbatim: model.query.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                     ? String(localized: "No notes yet") : String(localized: "No notes match your search"))
                    .restyledFont(.callout)
                    .foregroundStyle(Color.whimbrelTextSecondary)
                    .padding(Spacing.md)
                Spacer(minLength: 0)
            } else {
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: Spacing.md) {
                        ForEach(model.groups) { group in
                            VStack(alignment: .leading, spacing: Spacing.xs) {
                                Text(group.title)
                                    .restyledFont(.captionMedium)
                                    .foregroundStyle(Color.whimbrelTextSecondary)
                                    .accessibilityAddTraits(.isHeader)
                                ForEach(group.notes) { note in row(note) }
                            }
                        }
                    }
                    .padding(Spacing.md)
                }
            }
            if model.pendingDelete != nil { undoBar }
        }
    }

    private func row(_ note: StoredNoteSummary) -> some View {
        let selected = model.draft?.id == note.id
        return Button { Task { await model.open(note.id) } } label: {
            VStack(alignment: .leading, spacing: 2) {
                Text(note.title.isEmpty ? String(localized: "Note") : note.title)
                    .restyledFont(.calloutStrong)
                    .foregroundStyle(Color.whimbrelTextPrimary)
                    .lineLimit(1)
                if note.conflictOf != nil {
                    Text("Conflict copy").restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary)
                }
                if !note.preview.isEmpty {
                    Text(note.preview).restyledFont(.caption).foregroundStyle(Color.whimbrelTextSecondary).lineLimit(2)
                }
                Text(TopicDates.monthDay(TopicDates.date(ms: note.editedMs)))
                    .restyledFont(.caption)
                    .foregroundStyle(Color.whimbrelTextSecondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(Spacing.sm)
            .background(selected ? Color.whimbrelSelection : Color.clear, in: RoundedRectangle(cornerRadius: 6))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }

    /// Shown only while sync is held back: the devices still to update, each with a way to stop waiting for it.
    private var waitingLine: some View {
        let names = model.waiting.map { appState.deviceLabel(for: $0) }
        return VStack(alignment: .leading, spacing: Spacing.xs) {
            Text("Notes are not syncing yet. Update Whimbrel on \(ListFormatter.localizedString(byJoining: names)).")
                .restyledFont(.caption)
                .foregroundStyle(Color.whimbrelTextSecondary)
                .fixedSize(horizontal: false, vertical: true)
            ForEach(model.waiting, id: \.self) { id in
                HStack(spacing: Spacing.sm) {
                    Text(verbatim: appState.deviceLabel(for: id)).restyledFont(.caption).foregroundStyle(Color.whimbrelTextPrimary)
                    Button("Remove this device") { model.removing = id }
                        .restyledButton(.quiet)
                        .accessibilityLabel(Text(verbatim: String(localized: "Remove this device") + " " + appState.deviceLabel(for: id)))
                }
            }
        }
        .padding(.horizontal, Spacing.md)
    }

    private var undoBar: some View {
        HStack(spacing: Spacing.sm) {
            Text("Note deleted").restyledFont(.callout).foregroundStyle(Color.whimbrelTextPrimary)
            Spacer(minLength: 0)
            Button("Undo") { Task { await model.undoDelete() } }.restyledButton(.secondary)
        }
        .padding(Spacing.md)
        .background(Color.whimbrelBackgroundCard)
    }

    // MARK: The note

    @ViewBuilder
    private var editor: some View {
        if model.draft != nil {
            VStack(alignment: .leading, spacing: Spacing.md) {
                ZStack(alignment: .topLeading) {
                    TextEditor(text: Binding(get: { model.text }, set: { model.text = $0 }))
                        .restyledFont(.callout)
                        .scrollContentBackground(.hidden)
                        .focused($editorFocused)
                        .accessibilityLabel(Text("Write a note"))
                    if model.text.isEmpty {
                        Text("Write a note")
                            .restyledFont(.callout)
                            .foregroundStyle(Color.whimbrelTextSecondary)
                            .padding(.leading, 5)
                            .allowsHitTesting(false)
                            .accessibilityHidden(true)
                    }
                }
                .frame(maxHeight: .infinity)
                if let message = model.message { messageLine(message) }
                if model.draft?.id != nil { topicLine }
                HStack {
                    Spacer(minLength: 0)
                    Button("Delete note") { confirmsDelete = true }.restyledButton(.quiet)
                }
            }
            .padding(Spacing.xl)
        } else {
            Color.clear
        }
    }

    private func messageLine(_ message: NoteMessage) -> some View {
        HStack(spacing: Spacing.sm) {
            Image(systemName: "exclamationmark.circle").accessibilityHidden(true)
            Text(message.text)
            if case .topicExists(let topic) = message {
                Button("Use that topic") { Task { await model.file(under: topic) } }.restyledButton(.secondary)
            }
        }
        .restyledFont(.callout)
        .foregroundStyle(Color.whimbrelTextPrimary)
    }

    /// "Topic", the topics the note is filed under, the topic Whimbrel offers, and the ways to choose one.
    private var topicLine: some View {
        HStack(spacing: Spacing.sm) {
            Text("Topic").restyledFont(.captionMedium).foregroundStyle(Color.whimbrelTextSecondary)
            ForEach(model.noteTopics, id: \.key) { topic in
                Menu(topic.name) {
                    Button("Remove from topic") { Task { await model.unfile(from: topic) } }
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
            }
            if let suggestion = model.suggestion {
                Text("Suggested: \(suggestion.name)").restyledFont(.callout).foregroundStyle(Color.whimbrelTextPrimary)
                Button("File it") { Task { await model.file(under: suggestion) } }.restyledButton(.secondary)
            }
            Menu("Choose...") {
                ForEach(model.topics.filter { topic in !model.noteTopics.contains { $0.key == topic.key } }, id: \.key) { topic in
                    Button(topic.name) { Task { await model.file(under: topic) } }
                }
                Divider()
                Button("New topic...") {
                    topicName = ""
                    namesTopic = true
                }
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            if model.suggestion != nil {
                Button("Leave unfiled") { Task { await model.leaveUnfiled() } }.restyledButton(.quiet)
            }
            Spacer(minLength: 0)
        }
        .restyledFont(.callout)
    }

    private var newTopicSheet: some View {
        VStack(alignment: .leading, spacing: Spacing.md) {
            RestyledTextField(placeholder: "Topic name", text: $topicName, onSubmit: createTopic)
            HStack {
                Spacer()
                Button("Cancel") { namesTopic = false }.restyledButton(.secondary)
                Button("Create topic", action: createTopic)
                    .restyledButton(.primary)
                    .disabled(topicName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(Spacing.lg)
        .frame(width: 360)
    }

    private func createTopic() {
        let name = topicName
        namesTopic = false
        Task { await model.createTopic(named: name) }
    }
}
