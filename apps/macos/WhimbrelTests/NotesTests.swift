import XCTest
@testable import Whimbrel

/// Notes without a recording (issue 1402): the editor's saving rules, the list's groups and where Notes sits. Made-up notes only.
final class NotesTests: XCTestCase {
    private func decode<T: Decodable>(_ json: String) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(T.self, from: Data(json.utf8))
    }

    private func note(_ id: String, _ body: String) -> StoredNote {
        StoredNote(id: id, body: body, createdMs: 1, editedMs: 2, authorDeviceId: "mac", conflictOf: nil)
    }

    private func summary(_ id: String, topics: [String] = []) -> StoredNoteSummary {
        StoredNoteSummary(id: id, title: id, preview: "", createdMs: 1, editedMs: 2, conflictOf: nil, topicKeys: topics)
    }

    private func result(_ status: String, note: StoredNote? = nil) -> StoredNoteResult {
        StoredNoteResult(status: status, note: note)
    }

    // MARK: What the core returns

    func testASaveResultDecodes() throws {
        let saved: StoredNoteResult = try decode("""
        {"status": "conflict",
         "note": {"id": "n1", "body": "mine", "created_ms": 1, "edited_ms": 5, "author_device_id": "mac", "conflict_of": null},
         "copy": {"id": "n2", "body": "theirs", "created_ms": 1, "edited_ms": 4, "author_device_id": "pc", "conflict_of": "n1"}}
        """)
        XCTAssertEqual(saved.status, "conflict")
        XCTAssertEqual(saved.note?.body, "mine")
        XCTAssertEqual(saved.copy?.conflictOf, "n1")
        let full: StoredNoteResult = try decode(#"{"status": "full", "limit": 100000}"#)
        XCTAssertEqual(full.limit, NotesLogic.limit)
        XCTAssertNil(full.note)
    }

    func testAListAndATopicsNotesDecode() throws {
        let list: [StoredNoteSummary] = try decode("""
        [{"id": "n1", "title": "Call Dana", "preview": "About the renewal", "created_ms": 1, "edited_ms": 2, "conflict_of": null,
          "topic_keys": ["acme co"]}]
        """)
        XCTAssertEqual(list.first?.topicKeys, ["acme co"])
        let filed: StoredNoteResult = try decode("""
        {"status": "filed", "existed": true, "topic": {"topic_id": 7, "key": "acme co", "name": "Acme Co"},
         "note": {"id": "n1", "body": "x", "created_ms": 1, "edited_ms": 2, "author_device_id": "mac", "conflict_of": null}}
        """)
        XCTAssertEqual(filed.topic?.name, "Acme Co")
        XCTAssertEqual(filed.existed, true)
        let topic: StoredTopicNotes = try decode(#"{"notes": [], "total": 3}"#)
        XCTAssertEqual(topic.total, 3)
    }

    // MARK: The limit

    func testLengthCountsUnicodeScalarsAfterLineEndsAreMadeTheSame() {
        XCTAssertEqual(NotesLogic.length("abc"), 3)
        // One family emoji is 7 scalars and 1 Character.
        XCTAssertEqual(NotesLogic.length("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}"), 7)
        // e with a combining accent is 2 scalars.
        XCTAssertEqual(NotesLogic.length("e\u{301}"), 2)
        XCTAssertEqual(NotesLogic.length("a\r\nb"), 3)
        XCTAssertFalse(NotesLogic.isFull(String(repeating: "a", count: NotesLogic.limit)))
        XCTAssertTrue(NotesLogic.isFull(String(repeating: "a", count: NotesLogic.limit + 1)))
    }

    func testWhiteSpaceAloneIsEmpty() {
        XCTAssertTrue(NotesLogic.isEmpty(""))
        XCTAssertTrue(NotesLogic.isEmpty(" \n\t "))
        XCTAssertFalse(NotesLogic.isEmpty(" a "))
        XCTAssertEqual(NotesLogic.firstLine("\n  \n  Call Dana  \nmore"), "Call Dana")
        XCTAssertNil(NotesLogic.firstLine(" \n "))
    }

    // MARK: The list

    func testGroupsPutUnfiledFirstThenTopicsByName() {
        let topics = [TopicRef(topicId: 2, key: "zeta", name: "Zeta"), TopicRef(topicId: 1, key: "acme co", name: "acme Co"),
                      TopicRef(topicId: 3, key: "empty", name: "Empty")]
        let notes = [summary("a", topics: ["zeta"]), summary("b"), summary("c", topics: ["acme co", "zeta"])]
        let groups = NotesLogic.groups(notes, topics: topics, unfiledTitle: "Unfiled")
        XCTAssertEqual(groups.map(\.title), ["Unfiled", "acme Co", "Zeta"])
        XCTAssertEqual(groups.map { $0.notes.map(\.id) }, [["b"], ["c"], ["a", "c"]])
        XCTAssertNil(groups[0].topicKey)
    }

    func testNoUnfiledGroupWhenEveryNoteIsFiled() {
        let groups = NotesLogic.groups([summary("a", topics: ["zeta"])], topics: [TopicRef(topicId: 2, key: "zeta", name: "Zeta")], unfiledTitle: "Unfiled")
        XCTAssertEqual(groups.map(\.title), ["Zeta"])
    }

    func testATakenTopicNameIgnoresCapitalsAndSpaces() {
        let topics = [TopicRef(topicId: 1, key: "acme co", name: "Acme Co")]
        XCTAssertEqual(NotesLogic.topicNamed(" acme  CO ", in: topics)?.topicId, 1)
        XCTAssertNil(NotesLogic.topicNamed("Acme", in: topics))
        XCTAssertNil(NotesLogic.topicNamed("  ", in: topics))
    }

    // MARK: Saving

    func testAFirstSaveTakesTheNewNotesId() {
        var draft = NoteDraft(id: nil, loaded: "", text: "hello")
        XCTAssertTrue(draft.needsSave)
        XCTAssertEqual(draft.finished(sent: "hello", result: result("ok", note: note("n1", "hello"))), .reloadList)
        XCTAssertEqual(draft.id, "n1")
        XCTAssertEqual(draft.loaded, "hello")
        XCTAssertFalse(draft.needsSave)
    }

    func testTypingDuringASaveIsKeptAndStillNeedsSaving() {
        var draft = NoteDraft(id: "n1", loaded: "a", text: "abc")
        XCTAssertEqual(draft.finished(sent: "ab", result: result("ok", note: note("n1", "ab"))), .reloadList)
        XCTAssertEqual(draft.text, "abc")
        XCTAssertEqual(draft.loaded, "ab")
        XCTAssertTrue(draft.needsSave)
    }

    func testNewerShowsTheOtherTextOnlyWhenNothingWasTypedSince() {
        var idle = NoteDraft(id: "n1", loaded: "a", text: "ab")
        XCTAssertEqual(idle.finished(sent: "ab", result: result("newer", note: note("n1", "theirs"))), .reloadList)
        XCTAssertEqual(idle.text, "theirs")
        XCTAssertEqual(idle.loaded, "theirs")

        var typing = NoteDraft(id: "n1", loaded: "a", text: "abc")
        XCTAssertEqual(typing.finished(sent: "ab", result: result("newer", note: note("n1", "theirs"))), .saveAgain)
        XCTAssertEqual(typing.text, "abc")
        XCTAssertEqual(typing.loaded, "a")
    }

    func testAConflictKeepsWhatWasTyped() {
        var draft = NoteDraft(id: "n1", loaded: "a", text: "mine")
        XCTAssertEqual(draft.finished(sent: "mine", result: result("conflict", note: note("n1", "mine"))), .reloadList)
        XCTAssertEqual(draft.text, "mine")
        XCTAssertEqual(draft.loaded, "mine")
    }

    func testTheTextStaysOnEveryOtherAnswer() {
        for (status, effect) in [("missing", NoteDraft.Effect.saveAsNew), ("purged", .close), ("full", .full), ("empty", .none), ("surprise", .failed)] {
            var draft = NoteDraft(id: "n1", loaded: "a", text: "typed")
            XCTAssertEqual(draft.finished(sent: "typed", result: result(status)), effect, status)
            XCTAssertEqual(draft.text, "typed", status)
            XCTAssertEqual(draft.loaded, "a", status)
        }
        var failed = NoteDraft(id: "n1", loaded: "a", text: "typed")
        XCTAssertEqual(failed.finished(sent: "typed", result: nil), .failed)
        XCTAssertEqual(failed.text, "typed")
        XCTAssertTrue(failed.needsSave)
    }

    func testWhiteSpaceAloneIsNeverSent() {
        XCTAssertFalse(NoteDraft(id: "n1", loaded: "a", text: "  \n").needsSave)
        XCTAssertFalse(NoteDraft(id: nil, loaded: "", text: "").needsSave)
    }

    func testAChangeElsewhereReplacesTheTextOnlyWithNothingUnsaved() {
        var idle = NoteDraft(id: "n1", loaded: "a", text: "a")
        XCTAssertTrue(idle.changedElsewhere(note("n1", "theirs")))
        XCTAssertEqual(idle.text, "theirs")
        var typing = NoteDraft(id: "n1", loaded: "a", text: "ab")
        XCTAssertFalse(typing.changedElsewhere(note("n1", "theirs")))
        XCTAssertEqual(typing.text, "ab")
        XCTAssertEqual(typing.loaded, "a")
    }

    // MARK: The sidebar

    func testNotesSitsAfterMeetingsOnNineAndOnlyWhenSwitchedOn() {
        let off = WhimbrelTab.tabs(notes: false)
        XCTAssertFalse(off.contains(.notes))
        XCTAssertEqual(off.map(\.goKey), ["1", "2", "3", "4", "5", "6", "7", "8"])
        let on = WhimbrelTab.tabs(notes: true)
        XCTAssertEqual(on, [.today, .meetings, .notes, .library, .topics, .conversations, .automations, .integrations, .settings])
        XCTAssertEqual(WhimbrelTab.notes.goKey, "9")
        // The eight numbers people know stay as they are.
        XCTAssertEqual(on.filter { $0 != .notes }.map(\.goKey), off.map(\.goKey))
        XCTAssertEqual(WhimbrelTab.notes.pinnedAsk(topicId: nil, conversationOpen: false, recordingOverToday: false), .everything)
    }

    func testUndoStaysTenSeconds() {
        XCTAssertEqual(NotesModel.undoSeconds, 10)
    }
}

/// A notes store in memory, with made-up notes. It answers as the core does for the calls the tests make.
private final class FakeNoteStore: NoteStore {
    var bodies: [String: String] = [:]
    var failsSaves = false
    /// How long a save or a create takes, to hold one in flight.
    var saveSeconds: Double = 0
    private(set) var filed: [String: [String]] = [:]
    private(set) var deleteAnswers: [String] = []
    private var made = 0

    private func note(_ id: String) -> StoredNote? {
        bodies[id].map { StoredNote(id: id, body: $0, createdMs: 1, editedMs: 2, authorDeviceId: "mac", conflictOf: nil) }
    }

    private func write(_ id: String, _ body: String) -> StoredNoteResult? {
        if saveSeconds > 0 { Thread.sleep(forTimeInterval: saveSeconds) }
        if failsSaves { return nil }
        if NotesLogic.isFull(body) { return StoredNoteResult(status: "full", limit: NotesLogic.limit) }
        bodies[id] = body
        return StoredNoteResult(status: "ok", note: note(id))
    }

    func noteCreate(body: String, deviceId: String) -> StoredNoteResult? {
        made += 1
        return write("new\(made)", body)
    }

    func noteSave(id: String, loaded: String, body: String, deviceId: String) -> StoredNoteResult? {
        guard bodies[id] != nil else { return StoredNoteResult(status: "missing") }
        return write(id, body)
    }

    func noteGet(id: String) -> StoredNoteResult? {
        note(id).map { StoredNoteResult(status: "ok", note: $0) } ?? StoredNoteResult(status: "missing")
    }

    func noteList(query: String?) -> [StoredNoteSummary]? {
        bodies.keys.sorted().map {
            StoredNoteSummary(id: $0, title: $0, preview: "", createdMs: 1, editedMs: 2, conflictOf: nil, topicKeys: filed[$0] ?? [])
        }
    }

    func noteDelete(id: String, seen: String, deviceId: String) -> StoredNoteResult? {
        guard let body = bodies[id] else { return StoredNoteResult(status: "missing") }
        let answer = body == seen ? "deleted" : "changed"
        if answer == "deleted" { bodies[id] = nil }
        deleteAnswers.append(answer)
        return StoredNoteResult(status: answer)
    }

    func noteEditorClosed(id: String) {}
    func notesWaitingDeviceIds() -> [String] { [] }
    func notesTakeChanged() -> [String] { [] }
    func noteTopics(id: String) -> [TopicRef] { (filed[id] ?? []).map { TopicRef(topicId: 1, key: $0, name: $0) } }

    func noteFile(id: String, topicKey: String) -> StoredNoteResult? {
        guard bodies[id] != nil else { return StoredNoteResult(status: "missing") }
        filed[id, default: []].append(topicKey)
        return StoredNoteResult(status: "ok", note: note(id))
    }

    func noteUnfile(id: String, topicKey: String) -> StoredNoteResult? { nil }
    func noteSuggestedTopic(id: String) -> TopicRef? { nil }
    func noteLeaveUnfiled(id: String) -> StoredNoteResult? { nil }

    func noteCreateTopicAndFile(id: String, name: String) -> StoredNoteResult? {
        guard bodies[id] != nil else { return StoredNoteResult(status: "missing") }
        filed[id, default: []].append(name.lowercased())
        return StoredNoteResult(status: "filed", note: note(id), topic: TopicRef(topicId: 9, key: name.lowercased(), name: name), existed: false)
    }

    func noteTopicChoices() -> [TopicRef]? { [] }
}

/// The Notes page's model against a store in memory: text that cannot be stored is never dropped, a delete names the
/// stored text, and a topic chosen during the first save is kept.
@MainActor
final class NotesModelTests: XCTestCase {
    private let queue = DispatchQueue(label: "notes-tests")
    private let acme = TopicRef(topicId: 1, key: "acme co", name: "Acme Co")
    private var tooLong: String { String(repeating: "a", count: NotesLogic.limit + 5) }

    private func model(_ store: FakeNoteStore, unsaved: UnsavedNoteHolder? = nil) -> NotesModel {
        NotesModel(store: store, queue: queue, unsaved: unsaved, deviceId: "mac")
    }

    // MARK: Text that could not be stored stays

    func testAFailedSaveKeepsTheNoteOpenInsteadOfSwitching() async {
        let store = FakeNoteStore()
        store.bodies = ["n2": "other"]
        let notes = model(store)
        await notes.newNote()
        notes.text = "typed"
        store.failsSaves = true

        await notes.open("n2")
        XCTAssertNil(notes.draft?.id)
        XCTAssertEqual(notes.draft?.text, "typed")
        XCTAssertEqual(notes.message, .saveFailed)

        await notes.newNote()
        XCTAssertEqual(notes.draft?.text, "typed")
        XCTAssertEqual(notes.message, .saveFailed)

        // Once the text can be stored, the switch is made and the text is in the store.
        store.failsSaves = false
        await notes.open("n2")
        XCTAssertEqual(notes.draft?.id, "n2")
        XCTAssertNil(notes.message)
        XCTAssertTrue(store.bodies.values.contains("typed"))
    }

    func testAFullNoteKeepsItsTextAndMessageInsteadOfSwitching() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "short", "n2": "other"]
        let notes = model(store)
        await notes.open("n1")
        notes.text = tooLong

        await notes.open("n2")
        XCTAssertEqual(notes.draft?.id, "n1")
        XCTAssertEqual(notes.draft?.text, tooLong)
        XCTAssertEqual(notes.message, .full)
        XCTAssertEqual(store.bodies["n1"], "short")

        // Cut to fit, it is stored and the other note opens.
        notes.text = "short and more"
        await notes.open("n2")
        XCTAssertEqual(notes.draft?.id, "n2")
        XCTAssertEqual(store.bodies["n1"], "short and more")
    }

    func testNewNoteOnAFullNoteCarriesTheRestIntoTheNewNote() async throws {
        let store = FakeNoteStore()
        store.bodies = ["n1": "short"]
        _ = store.noteFile(id: "n1", topicKey: "acme co")
        let notes = model(store)
        await notes.open("n1")
        let fits = String(repeating: "a", count: NotesLogic.limit)
        notes.text = fits + "the rest"
        await notes.save()
        XCTAssertEqual(notes.message, .full)

        await notes.newNote()
        XCTAssertNil(notes.message)
        XCTAssertEqual(store.bodies["n1"], fits)
        XCTAssertEqual(notes.draft?.text, "the rest")
        let id = try XCTUnwrap(notes.draft?.id)
        XCTAssertNotEqual(id, "n1")
        XCTAssertEqual(store.bodies[id], "the rest")
        XCTAssertEqual(store.filed[id], ["acme co"])
    }

    func testNewNoteOnAFullNoteThatCannotBeStoredKeepsEverythingInIt() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "short"]
        let notes = model(store)
        await notes.open("n1")
        notes.text = tooLong
        store.failsSaves = true
        await notes.newNote()
        XCTAssertEqual(notes.draft?.id, "n1")
        XCTAssertEqual(notes.draft?.text, tooLong)
        XCTAssertEqual(notes.message, .full)
        XCTAssertEqual(store.bodies["n1"], "short")
    }

    func testTextThatCouldNotBeStoredOutlivesThePageAndComesBack() async {
        let store = FakeNoteStore()
        let holder = UnsavedNoteHolder()
        let first = model(store, unsaved: holder)
        await first.newNote(topicKey: "acme co")
        first.text = "typed"
        store.failsSaves = true
        await first.leavePage()
        XCTAssertEqual(holder.kept?.draft.text, "typed")
        XCTAssertEqual(holder.kept?.message, .saveFailed)

        // The page comes back with a new model. The save still fails: the text and its message are shown again.
        let second = model(store, unsaved: holder)
        await second.restore()
        XCTAssertNil(holder.kept)
        XCTAssertEqual(second.draft?.text, "typed")
        XCTAssertEqual(second.message, .saveFailed)

        // Leaving and returning once the store works: the text is stored, under the topic it was started from.
        await second.leavePage()
        store.failsSaves = false
        let third = model(store, unsaved: holder)
        await third.restore()
        XCTAssertEqual(third.draft?.text, "typed")
        XCTAssertNil(third.message)
        let id = try? XCTUnwrap(third.draft?.id)
        XCTAssertEqual(store.bodies[id ?? ""], "typed")
        XCTAssertEqual(store.filed[id ?? ""], ["acme co"])
    }

    func testKeptTextIsShownBeforeANewNoteOrAnotherNote() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "stored"]
        let holder = UnsavedNoteHolder()
        store.failsSaves = true
        let first = model(store, unsaved: holder)
        await first.newNote()
        first.text = "one"
        await first.leavePage()
        XCTAssertEqual(holder.count, 1)

        // The page comes back straight into New note, then into another note. The kept text still cannot be stored,
        // so it is what the editor shows, with its message, and neither request replaces it.
        let second = model(store, unsaved: holder)
        await second.newNote()
        XCTAssertEqual(second.draft?.text, "one")
        XCTAssertEqual(second.message, .saveFailed)
        await second.open("n1")
        XCTAssertEqual(second.draft?.text, "one")
        XCTAssertEqual(holder.count, 0)
        await second.leavePage()
        XCTAssertEqual(holder.count, 1)

        // Once the store works, the kept text is stored first and then the new note starts.
        store.failsSaves = false
        let third = model(store, unsaved: holder)
        await third.newNote()
        XCTAssertEqual(third.draft?.text, "")
        XCTAssertNil(third.draft?.id)
        XCTAssertEqual(holder.count, 0)
        XCTAssertEqual(store.bodies.values.sorted(), ["one", "stored"])
    }

    func testASecondTextThatCouldNotBeStoredDoesNotReplaceTheFirst() async {
        let store = FakeNoteStore()
        let holder = UnsavedNoteHolder()
        store.failsSaves = true
        // Two pages went away with text before either came back (the old page's leaving can end after the new one began).
        for text in ["one", "two"] {
            let notes = NotesModel(store: store, queue: queue, unsaved: nil, deviceId: "mac")
            await notes.newNote()
            notes.text = text
            let draft = notes.draft
            holder.keep(UnsavedNote(draft: draft ?? NoteDraft(id: nil, loaded: "", text: text), fileUnder: nil, message: .saveFailed)) { _ in }
        }
        XCTAssertEqual(holder.count, 2)
        XCTAssertEqual(holder.kept?.draft.text, "one")

        // Once the store works, each return shows and stores one of them, the oldest first.
        store.failsSaves = false
        let third = model(store, unsaved: holder)
        await third.restore()
        XCTAssertEqual(third.draft?.text, "one")
        await third.leavePage()
        let fourth = model(store, unsaved: holder)
        await fourth.restore()
        XCTAssertEqual(fourth.draft?.text, "two")
        await fourth.leavePage()
        XCTAssertEqual(holder.count, 0)
        XCTAssertEqual(store.bodies.values.sorted(), ["one", "two"])
    }

    func testClosingTheAppStoresEveryKeptText() async {
        let store = FakeNoteStore()
        let holder = UnsavedNoteHolder()
        store.failsSaves = true
        let queue = queue
        for text in ["one", "two"] {
            holder.keep(UnsavedNote(draft: NoteDraft(id: nil, loaded: "", text: text), fileUnder: nil, message: .saveFailed)) { note in
                queue.sync { NotesModel.storeAtQuit(store, delete: nil, draft: note.draft, fileUnder: note.fileUnder, deviceId: "mac") }
            }
        }
        XCTAssertEqual(holder.count, 2)
        store.failsSaves = false
        holder.appWillClose()
        XCTAssertEqual(holder.count, 0)
        XCTAssertEqual(store.bodies.values.sorted(), ["one", "two"])
    }

    func testNothingIsKeptOutsideThePageWhenTheTextWasStored() async {
        let store = FakeNoteStore()
        let holder = UnsavedNoteHolder()
        let notes = model(store, unsaved: holder)
        await notes.newNote()
        notes.text = "typed"
        await notes.leavePage()
        XCTAssertNil(holder.kept)
        XCTAssertNil(notes.draft)
        XCTAssertEqual(Array(store.bodies.values), ["typed"])
    }

    func testClosingTheAppOnAFullNoteKeepsAllOfItsText() {
        let store = FakeNoteStore()
        store.bodies = ["n1": "short"]
        _ = store.noteFile(id: "n1", topicKey: "acme co")
        let text = String(repeating: "a", count: NotesLogic.limit) + "the rest"
        NotesModel.storeAtQuit(store, delete: nil, draft: NoteDraft(id: "n1", loaded: "short", text: text), fileUnder: nil, deviceId: "mac")
        XCTAssertEqual(store.bodies["n1"], String(repeating: "a", count: NotesLogic.limit))
        XCTAssertEqual(store.bodies["new1"], "the rest")
        XCTAssertEqual(store.filed["new1"], ["acme co"])
        XCTAssertEqual(store.bodies.count, 2)
    }

    func testClosingTheAppMakesTheWaitingDeleteAndTheLastSave() {
        let store = FakeNoteStore()
        store.bodies = ["n1": "gone", "n2": "a"]
        NotesModel.storeAtQuit(store, delete: PendingNoteDelete(id: "n1", seen: "gone"), draft: NoteDraft(id: "n2", loaded: "a", text: "ab"), fileUnder: nil, deviceId: "mac")
        XCTAssertEqual(store.bodies, ["n2": "ab"])
        // A new note started from a topic page is created and filed there.
        NotesModel.storeAtQuit(store, delete: nil, draft: NoteDraft(id: nil, loaded: "", text: "new"), fileUnder: "acme co", deviceId: "mac")
        XCTAssertEqual(store.bodies["new1"], "new")
        XCTAssertEqual(store.filed["new1"], ["acme co"])
    }

    func testPiecesCutAtTheLimitAndLoseNothing() {
        XCTAssertEqual(NotesLogic.pieces("short"), ["short"])
        let text = String(repeating: "e\u{301}", count: NotesLogic.limit)
        let pieces = NotesLogic.pieces(text)
        XCTAssertEqual(pieces.count, 2)
        XCTAssertTrue(pieces.allSatisfy { !NotesLogic.isFull($0) })
        XCTAssertEqual(pieces.joined().unicodeScalars.count, text.unicodeScalars.count)
    }

    // MARK: A delete names the stored text

    func testDeletingAfterAFailedSaveNamesTheStoredText() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "stored"]
        let notes = model(store)
        await notes.open("n1")
        notes.text = "stored and typed"
        store.failsSaves = true
        await notes.deleteOpenNote()
        XCTAssertEqual(notes.pendingDelete, PendingNoteDelete(id: "n1", seen: "stored"))
        await notes.commitDelete()
        XCTAssertEqual(store.deleteAnswers, ["deleted"])
        XCTAssertNil(store.bodies["n1"])
    }

    func testDeletingAFullNoteNamesTheStoredText() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "stored"]
        let notes = model(store)
        await notes.open("n1")
        notes.text = tooLong
        await notes.deleteOpenNote()
        XCTAssertEqual(notes.pendingDelete?.seen, "stored")
        await notes.commitDelete()
        XCTAssertEqual(store.deleteAnswers, ["deleted"])
    }

    func testDeletingStoresTheTextOnScreenFirstWhenItCan() async {
        let store = FakeNoteStore()
        store.bodies = ["n1": "stored"]
        let notes = model(store)
        await notes.open("n1")
        notes.text = "stored and typed"
        await notes.deleteOpenNote()
        XCTAssertEqual(notes.pendingDelete?.seen, "stored and typed")
        // Undo brings back the text that was on screen.
        await notes.undoDelete()
        XCTAssertEqual(notes.draft?.text, "stored and typed")
        XCTAssertEqual(store.deleteAnswers, [])
    }

    func testStoredTextAfterEachAnswer() {
        let theirs = StoredNote(id: "n1", body: "theirs", createdMs: 1, editedMs: 2, authorDeviceId: "pc", conflictOf: nil)
        XCTAssertEqual(NoteDraft.storedText(after: nil, sent: "typed", loaded: "a"), "a")
        XCTAssertEqual(NoteDraft.storedText(after: StoredNoteResult(status: "full"), sent: "typed", loaded: "a"), "a")
        XCTAssertEqual(NoteDraft.storedText(after: StoredNoteResult(status: "unchanged"), sent: "typed", loaded: "a"), "typed")
        XCTAssertEqual(NoteDraft.storedText(after: StoredNoteResult(status: "newer", note: theirs), sent: "typed", loaded: "a"), "theirs")
    }

    // MARK: A topic chosen while the first save runs

    func testATopicChosenDuringTheFirstSaveIsKept() async throws {
        let store = FakeNoteStore()
        store.saveSeconds = 0.3
        let notes = model(store)
        await notes.newNote()
        notes.text = "typed"
        let running = Task { await notes.save() }
        try await Task.sleep(for: .milliseconds(50))
        // The first save is still running: the note has no id yet.
        XCTAssertNil(notes.draft?.id)
        await notes.file(under: acme)
        await running.value
        let id = try XCTUnwrap(notes.draft?.id)
        XCTAssertEqual(store.filed[id], ["acme co"])
        XCTAssertEqual(notes.noteTopics.map(\.key), ["acme co"])
    }

    func testANewTopicNamedDuringTheFirstSaveIsKept() async throws {
        let store = FakeNoteStore()
        store.saveSeconds = 0.3
        let notes = model(store)
        await notes.newNote()
        notes.text = "typed"
        let running = Task { await notes.save() }
        try await Task.sleep(for: .milliseconds(50))
        await notes.createTopic(named: "Zeta")
        await running.value
        let id = try XCTUnwrap(notes.draft?.id)
        XCTAssertEqual(store.filed[id], ["zeta"])
    }
}
