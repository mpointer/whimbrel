import Foundation

// Notes without a recording (issue 1402): what the core returns and the rules the editor follows. The page is
// NotesView.swift. The rules are those of docs/superpowers/plans/2026-12-27-notes-interface-contract.md.

/// Whether the Mac shows notes at all: the core's one switch, false in every release until notes are finished everywhere.
enum NotesSwitch {
    static var enabled: Bool { whimbrel_notes_enabled() }

    /// Posted on the main thread after the Notes page stored a change to a note (saved, filed, unfiled, deleted).
    static let notesDidChange = Notification.Name("WhimbrelNotesDidChange")
}

/// The store calls the Notes page makes. `CoreMemoryStore` is the real one; the tests use one in memory.
protocol NoteStore: AnyObject {
    func noteCreate(body: String, deviceId: String) -> StoredNoteResult?
    func noteSave(id: String, loaded: String, body: String, deviceId: String) -> StoredNoteResult?
    func noteGet(id: String) -> StoredNoteResult?
    func noteList(query: String?) -> [StoredNoteSummary]?
    func noteDelete(id: String, seen: String, deviceId: String) -> StoredNoteResult?
    func noteEditorClosed(id: String)
    func notesWaitingDeviceIds() -> [String]
    func notesTakeChanged() -> [String]
    func noteTopics(id: String) -> [TopicRef]
    func noteFile(id: String, topicKey: String) -> StoredNoteResult?
    func noteUnfile(id: String, topicKey: String) -> StoredNoteResult?
    /// May load the local model: call it on the slow lane only.
    func noteSuggestedTopic(id: String) -> TopicRef?
    func noteLeaveUnfiled(id: String) -> StoredNoteResult?
    func noteCreateTopicAndFile(id: String, name: String) -> StoredNoteResult?
    /// Every live topic a note can be filed under.
    func noteTopicChoices() -> [TopicRef]?
}

extension CoreMemoryStore: NoteStore {
    func noteTopicChoices() -> [TopicRef]? { topicPageList()?.map(\.topic) }
}

/// A note as the core stores it.
struct StoredNote: Decodable, Equatable, Identifiable {
    let id: String
    let body: String
    let createdMs: Int64
    let editedMs: Int64
    let authorDeviceId: String
    /// The note this one is the other copy of, after two computers edited it at once.
    let conflictOf: String?
}

/// A note as a list shows it.
struct StoredNoteSummary: Decodable, Equatable, Identifiable {
    let id: String
    let title: String
    let preview: String
    let createdMs: Int64
    let editedMs: Int64
    let conflictOf: String?
    /// The keys of its live topics. None: the note is unfiled.
    let topicKeys: [String]
}

/// What a notes call answers. `status` is ok, unchanged, newer, conflict, deleted, changed, empty, full, missing, purged,
/// unknown_topic, empty_name or filed.
struct StoredNoteResult: Decodable, Equatable {
    let status: String
    var note: StoredNote?
    /// With `conflict`: the other text, kept as a note of its own.
    var copy: StoredNote?
    var limit: Int?
    var topic: TopicRef?
    var existed: Bool?
}

struct StoredTopicNotes: Decodable, Equatable {
    let notes: [StoredNoteSummary]
    let total: Int64
}

/// One group of the notes list: Unfiled, or a topic.
struct NoteGroup: Equatable, Identifiable {
    /// Nil: Unfiled.
    let topicKey: String?
    let title: String
    let notes: [StoredNoteSummary]
    var id: String { topicKey ?? "" }
}

enum NotesLogic {
    /// The most a note holds, in Unicode scalar values.
    static let limit = 100_000

    /// A note's length as the limit counts it: Unicode scalar values after `\r\n` is turned into `\n`. Not `String.count`,
    /// which gives another number for emoji and accents.
    static func length(_ text: String) -> Int {
        text.replacingOccurrences(of: "\r\n", with: "\n").unicodeScalars.count
    }

    static func isFull(_ text: String) -> Bool { length(text) > limit }

    /// Only white space: the core never stores it.
    static func isEmpty(_ text: String) -> Bool {
        text.unicodeScalars.allSatisfy { CharacterSet.whitespacesAndNewlines.contains($0) }
    }

    /// The first line with something in it, as the list and the delete question show it; nil when there is none.
    static func firstLine(_ text: String) -> String? {
        text.split(whereSeparator: \.isNewline).map { $0.trimmingCharacters(in: .whitespaces) }.first { !$0.isEmpty }
    }

    /// The list in groups: Unfiled first, then each topic that holds a note, by name. A note under two topics is in both.
    /// A key with no live topic in `topics` is left out (the core sends live keys only).
    static func groups(_ notes: [StoredNoteSummary], topics: [TopicRef], unfiledTitle: String) -> [NoteGroup] {
        var out: [NoteGroup] = []
        let unfiled = notes.filter { $0.topicKeys.isEmpty }
        if !unfiled.isEmpty { out.append(NoteGroup(topicKey: nil, title: unfiledTitle, notes: unfiled)) }
        let named = topics.sorted { $0.name.localizedCaseInsensitiveCompare($1.name) == .orderedAscending }
        for topic in named {
            let filed = notes.filter { $0.topicKeys.contains(topic.key) }
            if !filed.isEmpty { out.append(NoteGroup(topicKey: topic.key, title: topic.name, notes: filed)) }
        }
        return out
    }

    /// The text cut into notes that each fit the limit, in order; one piece for a note that is not full. Used only
    /// when the app closes on a full note: nothing can be asked then, so the rest is kept as notes of its own.
    static func pieces(_ text: String) -> [String] {
        let scalars = Array(text.replacingOccurrences(of: "\r\n", with: "\n").unicodeScalars)
        guard scalars.count > limit else { return [text] }
        return stride(from: 0, to: scalars.count, by: limit).map { start in
            var piece = String.UnicodeScalarView()
            piece.append(contentsOf: scalars[start..<min(start + limit, scalars.count)])
            return String(piece)
        }
    }

    /// The topic a new name would collide with: the same name ignoring capitals and spaces.
    static func topicNamed(_ name: String, in topics: [TopicRef]) -> TopicRef? {
        func plain(_ s: String) -> String { s.lowercased().filter { !$0.isWhitespace } }
        let wanted = plain(name)
        guard !wanted.isEmpty else { return nil }
        return topics.first { plain($0.name) == wanted }
    }
}

/// What the editor holds for one note, and what a save's answer does to it. A person can type while a save runs, so the
/// answer is always judged against the text that was **sent**, never the text now on screen.
struct NoteDraft: Equatable {
    /// Nil until the first save creates the note.
    var id: String?
    /// The text loaded or last saved successfully.
    var loaded: String
    /// The text on screen.
    var text: String

    /// What the page does after a save's answer.
    enum Effect: Equatable {
        case none
        /// The list changed (a first save, a new title, a conflict copy).
        case reloadList
        /// Save again: the answer was for older text, and saving once more keeps both texts.
        case saveAgain
        /// The note was deleted while open: save the text on screen as a new note.
        case saveAsNew
        /// The note was deleted for good with its client: close the editor and keep nothing.
        case close
        case full
        case failed
    }

    /// Whether there is text the core does not hold yet.
    var needsSave: Bool { text != loaded && !NotesLogic.isEmpty(text) }

    /// Applies the answer to a save that sent `sent`. Nil is a failed call.
    mutating func finished(sent: String, result: StoredNoteResult?) -> Effect {
        guard let result else { return .failed }
        switch result.status {
        case "ok", "unchanged":
            if id == nil { id = result.note?.id }
            loaded = sent
            return result.status == "ok" ? .reloadList : .none
        case "conflict":
            loaded = sent
            return .reloadList
        case "newer":
            guard let note = result.note else { return .failed }
            // Only if nothing was typed since the save was sent. Otherwise leave everything and save again: that save
            // returns a conflict and keeps both texts.
            guard text == sent else { return .saveAgain }
            text = note.body
            loaded = note.body
            return .reloadList
        case "missing": return .saveAsNew
        case "purged": return .close
        case "full": return .full
        // The core never stores white space alone: what was stored stays, and the text on screen stays.
        case "empty": return .none
        default: return .failed
        }
    }

    /// The text the core holds for the note after a save that sent `sent`; `loaded` when nothing was stored (a failed
    /// call, a full note). A delete names this text, never the text on screen.
    static func storedText(after result: StoredNoteResult?, sent: String, loaded: String) -> String {
        guard let result else { return loaded }
        switch result.status {
        case "ok", "unchanged", "conflict": return result.note?.body ?? sent
        case "newer": return result.note?.body ?? loaded
        default: return loaded
        }
    }

    /// A note another computer changed while it is open: its text replaces the editor's only if nothing was typed since
    /// `loaded`. With typing, the editor is left alone and the next save keeps both.
    mutating func changedElsewhere(_ note: StoredNote) -> Bool {
        guard text == loaded else { return false }
        text = note.body
        loaded = note.body
        return true
    }
}
