import SwiftUI

// MARK: Note feedback: "How is this summary? Good / Not good"

/// The person's answer about one note.
public enum WNoteRating: String, Codable, Equatable, Sendable { case good, notGood }

/// What the foot of a note shows about feedback.
public enum WNoteFeedback: Equatable, Sendable {
    /// The question with Good, Not good and Hide.
    case ask
    /// The answer was just given: a short thanks in place of the question, until the note is opened again.
    case thanks
    /// The answer was just given and the line offers what can help: Regenerate and a stronger model after Not good,
    /// and the optional email after either answer. Dismissed with Hide.
    case followUp(WNoteFollowUp)
}

/// What the line after an answer offers. Each field is a plain fact the page already knows.
public struct WNoteFollowUp: Equatable, Sendable {
    /// Not good on a note whose transcript is here: Regenerate is offered.
    public var offersRegenerate: Bool
    /// Not good on a summary the small local model wrote: choosing a stronger model is suggested.
    public var suggestsStrongerModel: Bool
    /// The email text is ready: "Email us about this" is offered.
    public var offersEmail: Bool

    public init(offersRegenerate: Bool, suggestsStrongerModel: Bool, offersEmail: Bool) {
        self.offersRegenerate = offersRegenerate
        self.suggestsStrongerModel = suggestsStrongerModel
        self.offersEmail = offersEmail
    }

    /// The provider the core names for the small downloadable model that the bundled helper runs
    /// (`llm::Provider::Local`, "local"). Ollama models are the person's own choice and size, so they are not small here.
    public static let smallLocalProvider = "local"

    /// The line for an answer. Regenerate and the model hint belong to Not good only.
    public static func after(rating: WNoteRating, provider: String?, canRegenerate: Bool, emailReady: Bool) -> WNoteFollowUp {
        let notGood = rating == .notGood
        return WNoteFollowUp(
            offersRegenerate: notGood && canRegenerate,
            suggestsStrongerModel: notGood && provider == smallLocalProvider,
            offersEmail: emailReady)
    }
}

/// The note feedback this device keeps. It is never synced and the app never sends it: it stores it in its local settings,
/// and nothing reads it but the app. (The core also keeps each answer, with the summary's facts and no text; the person
/// may open an email about it from the line after the answer, and sends it themselves.) Each answer records the meeting and the model that wrote the summary, so a later
/// look at the log can tell which model's notes people liked.
public struct WNoteFeedbackLog: Codable, Equatable, Sendable {
    public struct Entry: Codable, Equatable, Sendable {
        public var meetingId: Int64
        public var rating: WNoteRating
        /// The model that wrote the summary on screen ("gpt-5"), when known.
        public var summaryModel: String?
        /// Where that model ran ("hosted", "ollama"), when known.
        public var summaryProvider: String?
        public var atUnixMs: Int64

        public init(meetingId: Int64, rating: WNoteRating, summaryModel: String?, summaryProvider: String?, atUnixMs: Int64) {
            self.meetingId = meetingId
            self.rating = rating
            self.summaryModel = summaryModel
            self.summaryProvider = summaryProvider
            self.atUnixMs = atUnixMs
        }
    }

    /// The most answers kept. Older ones drop off first, so the log stays small.
    public static let limit = 500

    public private(set) var entries: [Entry]
    /// Meetings where the person hid the question without answering.
    public private(set) var hidden: [Int64]

    public init(entries: [Entry] = [], hidden: [Int64] = []) {
        self.entries = entries
        self.hidden = hidden
    }

    /// Adds an answer. A second answer for the same meeting is kept too: the log is a record, not a setting.
    public mutating func record(_ entry: Entry) {
        entries.append(entry)
        if entries.count > Self.limit { entries.removeFirst(entries.count - Self.limit) }
    }

    /// The person closed the question on this note without answering.
    public mutating func hide(meetingId: Int64) {
        hidden.removeAll { $0 == meetingId }
        hidden.append(meetingId)
        if hidden.count > Self.limit { hidden.removeFirst(hidden.count - Self.limit) }
    }

    /// Whether the question is done for this meeting: answered or hidden. It is asked once per note.
    public func isSettled(meetingId: Int64) -> Bool {
        hidden.contains(meetingId) || entries.contains { $0.meetingId == meetingId }
    }

    /// What the foot of a note shows. The question is asked only on a finished note that has lines Whimbrel wrote,
    /// in the note view, not while editing, and only once per meeting.
    public static func shown(
        meetingId: Int64, log: WNoteFeedbackLog, justAnswered: Bool, mode: WNoteMode, state: WNoteState,
        hasAILines: Bool, isEditing: Bool, followUp: WNoteFollowUp? = nil
    ) -> WNoteFeedback? {
        guard mode == .note, !isEditing, state == .ready else { return nil }
        if justAnswered { return followUp.map(WNoteFeedback.followUp) ?? .thanks }
        guard hasAILines, !log.isSettled(meetingId: meetingId) else { return nil }
        return .ask
    }

    /// The log as stored, and back. A log that cannot be read starts empty rather than failing the note.
    public func encoded() -> Data? { try? JSONEncoder().encode(self) }
    public static func decoded(_ data: Data?) -> WNoteFeedbackLog {
        guard let data, let log = try? JSONDecoder().decode(WNoteFeedbackLog.self, from: data) else { return WNoteFeedbackLog() }
        return log
    }
}

/// The feedback row at the foot of a note: the question with two answers and a way to close it, or a short thanks
/// with what can help.
struct WNoteFeedbackRow: View {
    @Environment(\.wTheme) private var theme
    @Environment(\.wStrings) private var strings

    let feedback: WNoteFeedback
    let rate: (WNoteRating) -> Void
    let hide: () -> Void
    var regenerate: () -> Void = {}
    var chooseModel: () -> Void = {}
    var emailUs: () -> Void = {}

    var body: some View {
        Group {
            switch feedback {
            case .ask:
                WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(6)) {
                    Text(strings.note.feedbackQuestion).wFont(.secondary).foregroundStyle(theme.textSecondary)
                    WButton(strings.note.feedbackGood, glyph: "hand.thumbsup", kind: .secondary) { rate(.good) }.fixedSize()
                    WButton(strings.note.feedbackNotGood, glyph: "hand.thumbsdown", kind: .secondary) { rate(.notGood) }.fixedSize()
                    WButton(strings.note.feedbackHide, kind: .quiet, action: hide).fixedSize()
                }
                .accessibilityElement(children: .contain)
                .accessibilityLabel(strings.note.feedbackQuestion)
            case .thanks:
                Text(strings.note.feedbackThanks).wFont(.secondary).foregroundStyle(theme.textSecondary)
                    .fixedSize(horizontal: false, vertical: true)
            case .followUp(let help):
                WFlowLayout(spacing: theme.space(8), lineSpacing: theme.space(6)) {
                    Text(strings.note.feedbackThanks).wFont(.secondary).foregroundStyle(theme.textSecondary)
                    if help.offersRegenerate {
                        WButton(strings.note.regenerate, glyph: "arrow.clockwise", kind: .secondary, action: regenerate).fixedSize()
                    }
                    if help.suggestsStrongerModel {
                        Text(strings.note.feedbackStrongerModel).wFont(.secondary).foregroundStyle(theme.textSecondary)
                        WButton(strings.note.feedbackChooseModel, kind: .quiet, action: chooseModel).fixedSize()
                    }
                    if help.offersEmail {
                        WButton(strings.note.feedbackEmail, kind: .quiet, action: emailUs).fixedSize()
                    }
                    WButton(strings.note.feedbackHide, kind: .quiet, action: hide).fixedSize()
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
