import Foundation
import os
import OSLog

/// JSON shape matching core/memory's `CaptureItem` (NFR-PRT-1 FFI boundary).
/// One stretch of captures with no 10 minute gap, from `whimbrel_memory_day_blocks`: time, app and window title only.
struct CoreDayBlock: Codable {
    struct App: Codable {
        let appBundleId: String
        let items: [String]
        let moreItems: Int
        enum CodingKeys: String, CodingKey {
            case appBundleId = "app_bundle_id"
            case items
            case moreItems = "more_items"
        }
    }
    let startUnixMs: Int64
    let endUnixMs: Int64
    let apps: [App]
    let moreApps: Int
    enum CodingKeys: String, CodingKey {
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case apps
        case moreApps = "more_apps"
    }
}

/// An app with captures in a range, from `whimbrel_memory_capture_apps`.
struct CoreCaptureApp: Codable {
    let appBundleId: String
    let captures: Int
    enum CodingKeys: String, CodingKey {
        case appBundleId = "app_bundle_id"
        case captures
    }
}

struct CoreCaptureItem: Codable {
    let id: Int64
    let deviceId: String
    let tsUnixMs: Int64
    let appBundleId: String
    let windowTitle: String
    let url: String?
    let text: String
    let hash: Int64
    let source: String?

    enum CodingKeys: String, CodingKey {
        case id
        case deviceId = "device_id"
        case tsUnixMs = "ts_unix_ms"
        case appBundleId = "app_bundle_id"
        case windowTitle = "window_title"
        case url, text, hash, source
    }
}

/// JSON shape matching core/memory's `MeetingTranscriptSegment` (FR-CHAT-1 follow-on).
struct CoreMeetingTranscriptSegment: Codable, Identifiable {
    let id: Int64
    let meetingId: Int64
    let meetingTitle: String
    let startCs: Int64
    let speakerLabel: String
    let text: String
    /// The line's end on the clock of `startCs`; only for a line stored with one (new recordings).
    var endCs: Int64? = nil

    enum CodingKeys: String, CodingKey {
        case id
        case meetingId = "meeting_id"
        case meetingTitle = "meeting_title"
        case startCs = "start_cs"
        case speakerLabel = "speaker_label"
        case text
        case endCs = "end_cs"
    }
}

/// JSON shape returned by `whimbrel_memory_get_transcript_segments_page`.
struct CoreTranscriptSegmentsPage: Codable {
    let segments: [CoreMeetingTranscriptSegment]
    let total: Int
}

/// One transcript line to insert — matches `whimbrel_memory_insert_transcript_segments`'s
/// expected per-element JSON shape (`meeting_id` is passed separately to that function,
/// not repeated per element, so it's not a field here).
struct NewTranscriptSegmentInput: Encodable {
    let startCs: Int64
    let speakerLabel: String
    let text: String
    /// Nil leaves the JSON exactly as it was.
    var endCs: Int64? = nil

    enum CodingKeys: String, CodingKey {
        case startCs = "start_cs"
        case speakerLabel = "speaker_label"
        case text
        case endCs = "end_cs"
    }
}

/// One calendar-event item to upsert — matches
/// `whimbrel_memory_upsert_calendar_event_items`'s expected per-element JSON shape.
/// One meeting a calendar reports, for `whimbrel_calendar_presence_replace`.
struct PresentEvent: Codable, Equatable {
    let externalId: String
    let startUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case externalId = "external_id"
        case startUnixMs = "start_unix_ms"
    }
}

/// JSON shape of the presence calls' result.
struct CalendarMarkOutcome: Codable, Equatable {
    let marked: Int
    let unmarked: Int
}

struct CalendarDeleteOutcome: Codable, Equatable {
    let deleted: Int
    let emptied: Int
}

struct NewCalendarEventItemInput: Codable, Equatable {
    let deviceId: String
    let source: String
    let externalId: String
    let tsUnixMs: Int64
    let title: String
    let actors: [String]

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case source
        case externalId = "external_id"
        case tsUnixMs = "ts_unix_ms"
        case title
        case actors
    }
}

/// JSON shape matching core/ingest's `IngestStats`.
struct CoreIngestStats: Codable {
    let recordsRead: Int
    let itemsInserted: Int
    let itemsDeduped: Int
    let parseErrors: Int

    enum CodingKeys: String, CodingKey {
        case recordsRead = "records_read"
        case itemsInserted = "items_inserted"
        case itemsDeduped = "items_deduped"
        case parseErrors = "parse_errors"
    }
}

/// JSON shape matching `whimbrel_mcp_list_client_tokens`'s per-element metadata (Task
/// 5's `core/memory::list_mcp_client_tokens`) — deliberately excludes the token
/// hash/salt, which the FFI layer never surfaces to Swift.
struct CoreMcpClientTokenInfo: Codable, Identifiable {
    let id: Int64
    let name: String
    let scopes: [String]
    let createdAtUnixMs: Int64
    let revokedAtUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, name, scopes
        case createdAtUnixMs = "created_at_unix_ms"
        case revokedAtUnixMs = "revoked_at_unix_ms"
    }
}

/// An approved cloud app (MCP relay, task 11): one row of `whimbrel_mcp_list_remote_clients`. Revoked ones are not listed.
struct CoreRemoteMcpClient: Codable, Identifiable, Equatable {
    let id: Int64
    let name: String
    let scopes: [String]
    let createdAtUnixMs: Int64
    let approvedAtUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, name, scopes
        case createdAtUnixMs = "created_at_unix_ms"
        case approvedAtUnixMs = "approved_at_unix_ms"
    }
}

/// JSON shape matching core/llm's `ContextItemRef` — a citation tagged with which table
/// (capture item, transcript segment, routine run, episode, or thread) the id belongs to.
struct CoreContextItemRef: Codable, Equatable {
    enum Kind: String, Codable {
        case capture, transcript
        case routineRun = "routine_run"
        case episode, thread, snapshot
        /// An item a local MCP client (such as Claude) added. Opens nothing yet.
        case mcpItem = "mcp_item"
        /// A note the person wrote. Opens nothing yet.
        case note
    }
    let kind: Kind
    let id: Int64
}

/// JSON shape matching core/llm's `ChatAnswer` (FR-CHAT-1).
struct CoreChatAnswer: Codable {
    let text: String
    let citations: [CoreContextItemRef]
}

/// The model that really answered (core's `ask::AnsweredBy`): never the client's name.
struct CoreAnsweredBy: Decodable, Equatable {
    let provider: String
    let model: String
    /// The answering link runs on this Mac.
    let local: Bool
}

/// `whimbrel_llm_answer_detailed`'s success payload: the answer, what exclusion did, and which model answered.
struct CoreDetailedAnswer: Decodable {
    let text: String
    let citations: [CoreContextItemRef]
    let exclusion: CoreExclusionOutcome?
    let answeredBy: CoreAnsweredBy?

    enum CodingKeys: String, CodingKey {
        case text, citations, exclusion
        case answeredBy = "answered_by"
    }

    var chatAnswer: CoreChatAnswer { CoreChatAnswer(text: text, citations: citations) }
}

/// What client exclusion did to one answer (core's `exclusion::ExclusionOutcome`, tagged by `kind`). Shown
/// locally under the answer; never part of a prompt.
enum CoreExclusionOutcome: Decodable, Equatable {
    case allowed
    /// A hosted model answered without `leftOut` retrieved items (items, not clients).
    case filteredHosted(leftOut: Int)
    case localOnly
    case refused
    /// A kind a newer core added.
    case other

    private enum CodingKeys: String, CodingKey { case kind, leftOut = "left_out" }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "allowed": self = .allowed
        case "filtered_hosted": self = .filteredHosted(leftOut: try c.decodeIfPresent(Int.self, forKey: .leftOut) ?? 0)
        case "local_only": self = .localOnly
        case "refused": self = .refused
        default: self = .other
        }
    }

    /// How many retrieved items the answer was made without; 0 unless a hosted model answered without some.
    var leftOut: Int {
        if case .filteredHosted(let n) = self { return n }
        return 0
    }
}

/// #74: `whimbrel_llm_prepare_ask`'s success payload (and `whimbrel_llm_prepare_ask_in_topic`'s).
struct CorePrepareAskData: Decodable {
    let prepareId: String
    let prompt: String
    /// Nil from a core that does not say (the answer then shows no left-out note).
    let exclusion: CoreExclusionOutcome?
    /// A topic-scoped prepare found nothing in the topic: nothing was stashed or sent, and
    /// `prepareId` and `prompt` are empty. False when absent.
    let scopeEmpty: Bool

    enum CodingKeys: String, CodingKey {
        case prepareId = "prepare_id"
        case prompt, exclusion
        case scopeEmpty = "scope_empty"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        prepareId = try c.decode(String.self, forKey: .prepareId)
        prompt = try c.decode(String.self, forKey: .prompt)
        exclusion = try c.decodeIfPresent(CoreExclusionOutcome.self, forKey: .exclusion)
        scopeEmpty = try c.decodeIfPresent(Bool.self, forKey: .scopeEmpty) ?? false
    }
}

/// What a conversation's Ask answers from (core's conversation scope JSON:
/// `{"kind":"everything"}`, `{"kind":"topic","id":N}` or `{"kind":"meeting","id":N}`).
enum CoreConversationScope: Equatable, Codable {
    case everything
    case topic(Int64)
    case meeting(Int64)

    private enum CodingKeys: String, CodingKey { case kind, id }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "topic": self = .topic(try c.decode(Int64.self, forKey: .id))
        case "meeting": self = .meeting(try c.decode(Int64.self, forKey: .id))
        // "everything", and any kind a newer core added, asks of everything.
        default: self = .everything
        }
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .everything:
            try c.encode("everything", forKey: .kind)
        case .topic(let id):
            try c.encode("topic", forKey: .kind)
            try c.encode(id, forKey: .id)
        case .meeting(let id):
            try c.encode("meeting", forKey: .kind)
            try c.encode(id, forKey: .id)
        }
    }
}

/// One row of the Conversations list (`whimbrel_conversation_rows`): the summary fields, the live topic (nil:
/// none, or gone) and the first line of the latest answer (nil before any answer).
struct CoreConversationRow: Decodable, Identifiable, Equatable {
    let id: Int64
    let title: String
    let starred: Bool
    let updatedAtUnixMs: Int64
    let topic: TopicRef?
    let latestAnswerLine: String?

    var summary: CoreMemoryStore.ConversationSummary {
        CoreMemoryStore.ConversationSummary(id: id, title: title, starred: starred, updatedAtUnixMs: updatedAtUnixMs)
    }

    /// The rows from core's JSON array (snake_case keys).
    static func decodeList(_ data: Data) throws -> [CoreConversationRow] {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode([CoreConversationRow].self, from: data)
    }
}

/// A conversation's topic link (`whimbrel_conversation_topic`, decoded with `.convertFromSnakeCase`):
/// the topic, or nil when it has none, and whether the user chose it.
struct CoreConversationTopic: Decodable, Equatable {
    let topic: TopicRef?
    let setByUser: Bool
}

/// `whimbrel_llm_prepare_meeting_ask`'s success payload.
struct CorePrepareMeetingAskData: Decodable {
    let prepareId: String
    let prompt: String
    let narrowed: Bool

    enum CodingKeys: String, CodingKey {
        case prepareId = "prepare_id"
        case prompt, narrowed
    }
}

/// Where a window question and its text will go (core's `window_ask::Destination`, serde
/// snake_case: `"local_only"`, `"local"`, `{"hosted":{"provider":"..."}}`).
enum WindowAskDestination: Decodable, Equatable {
    case localOnly
    case local
    case hosted(provider: String)

    private struct Hosted: Decodable { let provider: String }
    private enum CodingKeys: String, CodingKey { case hosted }

    init(from decoder: Decoder) throws {
        if let single = try? decoder.singleValueContainer().decode(String.self) {
            switch single {
            case "local_only": self = .localOnly
            case "local": self = .local
            default:
                throw DecodingError.dataCorrupted(.init(codingPath: decoder.codingPath, debugDescription: "unknown destination \(single)"))
            }
            return
        }
        let container = try decoder.container(keyedBy: CodingKeys.self)
        self = .hosted(provider: try container.decode(Hosted.self, forKey: .hosted).provider)
    }
}

/// `whimbrel_llm_prepare_window_ask`'s success payload.
struct WindowAskPrepared: Decodable {
    let prepareId: String
    let prompt: String
    let truncated: Bool
    let destination: WindowAskDestination

    enum CodingKeys: String, CodingKey {
        case prepareId = "prepare_id"
        case prompt, truncated, destination
    }
}

/// Why an "Ask about this window" prepare failed: `.noText`, `.localModelMissing`, or the
/// usual spend-cap/provider cases.
typealias WindowAskFailure = CoreLLMError

/// `whimbrel_llm_answer_meeting`'s success payload.
struct CoreMeetingAnswer: Decodable {
    let text: String
    let citations: [CoreContextItemRef]
    let narrowed: Bool
}

/// #74: `whimbrel_llm_finalize_ask`'s plain (non-envelope) response shape.
private struct CoreFinalizeAskData: Decodable {
    let citations: [CoreContextItemRef]
}

/// JSON shape matching core/llm's `ChatTurn`/`ChatRole` — one turn of prior
/// conversation, oldest first, fed back into `askQuestion` for multi-turn follow-ups.
struct CoreChatTurn: Codable {
    enum Role: String, Codable {
        case user = "User"
        case assistant = "Assistant"
    }
    let role: Role
    let text: String
}

/// JSON shape matching core/llm's `DailyDigest` (FR-MEM-3).
struct CoreDailyDigest: Codable {
    let summary: String
    let openLoops: [String]

    enum CodingKeys: String, CodingKey {
        case summary
        case openLoops = "open_loops"
    }
}

/// JSON shape matching core/memory's `RoutineRun` (FR-RTN-1..4) — one completed
/// (or failed) execution of a routine, as returned by `whimbrel_routines_tick`.
/// `Equatable` (final-review fix) so `RoutinesInboxView` can `.onChange(of:)`
/// `RoutineScheduler.recentRuns` as a "go refresh from persisted history" signal.
/// What Away Mode knows about a meeting it could not attend (core's `AwayFollowupRequest`).
struct AwayFollowupRequest: Encodable {
    let meetingId: Int64
    let meetingTitle: String
    let meetingStartUnixMs: Int64
    let organizerEmail: String?
    let organizerName: String?
    let selfIsOrganizer: Bool
    let profileName: String
    let nowUnixMs: Int64
    /// The tag the to-do and organizer email are written in ("" is English).
    var outputLanguage: String = AppLanguage.currentOutputTag()

    enum CodingKeys: String, CodingKey {
        case meetingId = "meeting_id", meetingTitle = "meeting_title", meetingStartUnixMs = "meeting_start_unix_ms"
        case organizerEmail = "organizer_email", organizerName = "organizer_name", selfIsOrganizer = "self_is_organizer"
        case profileName = "profile_name", nowUnixMs = "now_unix_ms", outputLanguage = "output_language"
    }
}

/// `routineRunId` is the pending organizer draft in the approvals inbox, nil when none was filed.
struct AwayFollowupResult: Decodable {
    let followupId: Int64
    let routineRunId: Int64?

    enum CodingKeys: String, CodingKey {
        case followupId = "followup_id", routineRunId = "routine_run_id"
    }
}

/// A to-do Away Mode left behind for a meeting it could not attend (core's `MeetingFollowup`).
struct CoreMeetingFollowup: Decodable, Identifiable {
    let id: Int64
    let meetingId: Int64
    let text: String
    let routineRunId: Int64?
    let createdAtUnixMs: Int64
    let doneAtUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, text
        case meetingId = "meeting_id", routineRunId = "routine_run_id"
        case createdAtUnixMs = "created_at_unix_ms", doneAtUnixMs = "done_at_unix_ms"
    }
}

/// A brief stored for a calendar event (core's `MeetingPrepRow`). `briefJson` is the
/// serialized brief; `brief` decodes it, or is nil if it does not parse.
struct CoreMeetingPrep: Decodable, Identifiable {
    let eventId: String
    let title: String
    let startUnixMs: Int64
    let generatedAtUnixMs: Int64
    let briefJson: String
    let provider: String
    let model: String

    var id: String { eventId }
    var brief: CoreMeetingBrief? {
        try? JSONDecoder().decode(CoreMeetingBrief.self, from: Data(briefJson.utf8))
    }

    enum CodingKeys: String, CodingKey {
        case eventId = "event_id", title, startUnixMs = "start_unix_ms", generatedAtUnixMs = "generated_at_unix_ms"
        case briefJson = "brief_json", provider, model
    }
}

struct CoreMeetingBrief: Decodable {
    struct Claim: Decodable { let text: String; let sources: [String] }
    struct AttendeeNote: Decodable {
        let who: String
        let note: String
        let sources: [String]
        let lastInteractionUnixMs: Int64?
        enum CodingKeys: String, CodingKey { case who, note, sources, lastInteractionUnixMs = "last_interaction_unix_ms" }
    }
    struct Source: Decodable, Identifiable {
        let id: String
        let kind: String
        let title: String
        let tsUnixMs: Int64
        let meetingId: Int64?
        let threadId: Int64?
        enum CodingKeys: String, CodingKey {
            case id, kind, title, tsUnixMs = "ts_unix_ms", meetingId = "meeting_id", threadId = "thread_id"
        }
    }
    let summary: Claim
    let attendees: [AttendeeNote]
    let openItems: [Claim]
    let openQuestions: [Claim]
    let sources: [Source]
    enum CodingKeys: String, CodingKey {
        case summary, attendees, openItems = "open_items", openQuestions = "open_questions", sources
    }
}

struct CoreRoutineRun: Codable, Identifiable, Equatable {
    let id: Int64
    let routineId: Int64
    let ranAtUnixMs: Int64
    let status: String
    let outputSummary: String
    let outputJson: String

    enum CodingKeys: String, CodingKey {
        case id
        case routineId = "routine_id"
        case ranAtUnixMs = "ran_at_unix_ms"
        case status
        case outputSummary = "output_summary"
        case outputJson = "output_json"
    }
}

/// JSON shape matching core/memory's `RoutineRunWithName` (FR-RTN-8 final-review fix) —
/// `CoreRoutineRun` plus the owning routine's `name`, as returned by
/// `whimbrel_routines_recent_runs`. This is the persisted-history shape `RoutinesInboxView`
/// fetches from, distinct from `CoreRoutineRun` (which comes from the in-memory,
/// relaunch-fragile `RoutineScheduler.recentRuns`).
struct CoreRoutineRunWithName: Codable, Identifiable {
    let id: Int64
    let routineId: Int64
    let routineName: String
    let ranAtUnixMs: Int64
    let status: String
    let outputSummary: String
    let outputJson: String
    /// The device that ran this routine, when it is not this one (a run pulled from another device).
    let originDeviceId: String?

    enum CodingKeys: String, CodingKey {
        case id
        case routineId = "routine_id"
        case routineName = "routine_name"
        case ranAtUnixMs = "ran_at_unix_ms"
        case status
        case outputSummary = "output_summary"
        case outputJson = "output_json"
        case originDeviceId = "origin_device_id"
    }
}

/// One row from `episodes` — see `whimbrel_memory_recent_episodes`/`whimbrel_memory_get_episode`.
/// One device's capture count and newest capture time over a range.
struct CoreDeviceActivity: Decodable, Equatable {
    let deviceId: String
    let captures: Int64
    let lastTsUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case captures
        case lastTsUnixMs = "last_ts_unix_ms"
    }
}

struct CoreEpisode: Codable, Identifiable {
    let id: Int64
    let deviceId: String
    let appBundleId: String
    let windowTitle: String?
    let startTsUnixMs: Int64
    let endTsUnixMs: Int64
    let itemCount: Int64
    let summary: String?
    let status: String

    enum CodingKeys: String, CodingKey {
        case id
        case deviceId = "device_id"
        case appBundleId = "app_bundle_id"
        case windowTitle = "window_title"
        case startTsUnixMs = "start_ts_unix_ms"
        case endTsUnixMs = "end_ts_unix_ms"
        case itemCount = "item_count"
        case summary
        case status
    }
}

/// One row from `threads` — see `whimbrel_threads_needing_attention`/`whimbrel_memory_get_thread`.
struct CoreThread: Codable, Identifiable {
    let id: Int64
    let source: String
    let externalThreadId: String
    let accountEmail: String
    let subject: String?
    let messageCount: Int64
    let lastActivityTsUnixMs: Int64
    let lastMessageFrom: String
    let summary: String?
    let status: String
    let summarizeStatus: String

    enum CodingKeys: String, CodingKey {
        case id
        case source
        case externalThreadId = "external_thread_id"
        case accountEmail = "account_email"
        case subject
        case messageCount = "message_count"
        case lastActivityTsUnixMs = "last_activity_ts_unix_ms"
        case lastMessageFrom = "last_message_from"
        case summary
        case status
        case summarizeStatus = "summarize_status"
    }
}

/// JSON shape matching core/memory's `Routine` (FR-RTN-1..4) — a scheduled
/// automation's config, as returned by `whimbrel_routines_list`.
struct CoreRoutine: Codable, Identifiable {
    let id: Int64
    let name: String
    let template: String
    let scheduleHhmm: String
    let enabled: Bool
    let autoApproveWriteActions: Bool
    /// Which model chain the routine's runs use: `default`, `cheapest`, or
    /// `<provider>/<model>` (core/api::routing::RoutineModelPref).
    var modelPref: String = "default"
    let createdAtUnixMs: Int64
    /// The person's own part of a custom routine (`template == "custom"`); nil for every built-in.
    var custom: CoreCustomRoutine?

    enum CodingKeys: String, CodingKey {
        case id, name, template
        case scheduleHhmm = "schedule_hhmm"
        case enabled
        case autoApproveWriteActions = "auto_approve_write_actions"
        case modelPref = "model_pref"
        case createdAtUnixMs = "created_at_unix_ms"
        case custom
    }

    init(id: Int64, name: String, template: String, scheduleHhmm: String, enabled: Bool, autoApproveWriteActions: Bool, modelPref: String = "default", createdAtUnixMs: Int64, custom: CoreCustomRoutine? = nil) {
        self.id = id
        self.name = name
        self.template = template
        self.scheduleHhmm = scheduleHhmm
        self.enabled = enabled
        self.autoApproveWriteActions = autoApproveWriteActions
        self.modelPref = modelPref
        self.createdAtUnixMs = createdAtUnixMs
        self.custom = custom
    }

    var isCustom: Bool { template == "custom" }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int64.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        template = try c.decode(String.self, forKey: .template)
        scheduleHhmm = try c.decode(String.self, forKey: .scheduleHhmm)
        enabled = try c.decode(Bool.self, forKey: .enabled)
        autoApproveWriteActions = try c.decode(Bool.self, forKey: .autoApproveWriteActions)
        // Absent from a core older than the column: read as the chain it ran on before.
        modelPref = try c.decodeIfPresent(String.self, forKey: .modelPref) ?? "default"
        createdAtUnixMs = try c.decode(Int64.self, forKey: .createdAtUnixMs)
        // A custom part this build cannot read leaves the routine without one; the screens then show it as a
        // routine they cannot edit rather than dropping the whole list.
        custom = try? c.decodeIfPresent(CoreCustomRoutine.self, forKey: .custom)
    }
}

/// JSON shape matching core/memory's `custom_routine::CustomRoutine`: what a custom routine reads, when it
/// runs and what it may propose (docs/superpowers/specs/2026-11-29-custom-routines-design.md).
struct CoreCustomRoutine: Codable, Equatable {
    struct Cadence: Codable, Equatable {
        /// `daily`, `weekdays`, `weekly` or `after_meeting`.
        let kind: String
        /// ISO weekdays (1 Monday ... 7 Sunday) for `weekdays`.
        var days: [Int]?
        /// The ISO weekday for `weekly`.
        var day: Int?
    }

    let uid: String
    let instructions: String
    let cadence: Cadence
    /// Core's source codes: `meetings`, `transcripts`, `calendar`, `routine_results`, `captured_notes`, `gmail`.
    let sources: [String]
    /// `since_last_run`, `last_day` or `last_week`.
    let window: String
    let notify: Bool
    let proposeGmailDraft: Bool
    let updatedAtUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case uid, instructions, cadence, sources, window, notify
        case proposeGmailDraft = "propose_gmail_draft"
        case updatedAtUnixMs = "updated_at_unix_ms"
    }
}

/// Why a check skipped a due routine (#1273): core's `"skipped"` entries. The design's own waits are never listed.
enum CoreSkipReason: Equatable {
    /// Today's spending limit is reached; it resets at `resetAt` (the next UTC midnight).
    case spendCap(resetAt: Date)
    /// The monthly budget of `provider` (a core id such as "openai") is used up.
    case budgetSpent(provider: String)
    /// Every model failed; the first failure core could explain, nil when none could be.
    case noModelAnswered(CoreLLMError.ProviderFailureReason?)
    /// The routine's last run could not be read; `detail` is the database's error, in English.
    case lastRunUnreadable(detail: String)
    /// The model answered but the run could not be saved; `detail` is the database's error, in English.
    case notSaved(detail: String)
    /// A reason this app does not know yet.
    case other
}

/// One due routine a check skipped, and why.
struct CoreRoutineSkip: Equatable, Decodable {
    let routineId: Int64
    let reason: CoreSkipReason

    private enum CodingKeys: String, CodingKey {
        case routineId = "routine_id"
        case reason, provider, failures, detail
        case resetAtUnixMs = "reset_at_unix_ms"
    }

    /// One failure in `failures`: a kind without its own message decodes as nil.
    private struct Failure: Decodable {
        let reason: CoreLLMError.ProviderFailureReason?
        init(from decoder: Decoder) throws { reason = try? CoreLLMError.ProviderFailureReason(from: decoder) }
    }

    init(routineId: Int64, reason: CoreSkipReason) {
        self.routineId = routineId
        self.reason = reason
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        routineId = try c.decode(Int64.self, forKey: .routineId)
        let detail = (try? c.decode(String.self, forKey: .detail)) ?? ""
        switch try c.decode(String.self, forKey: .reason) {
        case "spend_cap":
            let ms = try c.decode(Int64.self, forKey: .resetAtUnixMs)
            reason = .spendCap(resetAt: Date(timeIntervalSince1970: Double(ms) / 1000))
        case "budget_spent": reason = .budgetSpent(provider: try c.decode(String.self, forKey: .provider))
        case "no_model_answered":
            let failures = (try? c.decode([Failure].self, forKey: .failures)) ?? []
            reason = .noModelAnswered(failures.lazy.compactMap(\.reason).first)
        case "last_run_unreadable": reason = .lastRunUnreadable(detail: detail)
        case "not_saved": reason = .notSaved(detail: detail)
        default: reason = .other
        }
    }

    /// A `"skipped"` list; an entry that does not read is left out rather than losing the rest.
    static func list(_ entries: [Lenient]?) -> [CoreRoutineSkip] { (entries ?? []).compactMap(\.skip) }

    struct Lenient: Decodable {
        let skip: CoreRoutineSkip?
        init(from decoder: Decoder) throws { skip = try? CoreRoutineSkip(from: decoder) }
    }
}

/// What one scheduled routine check did (`whimbrel_routines_tick`, `whimbrel_routines_tick_cloud`).
enum CoreTickOutcome: Equatable {
    /// The check ran; these runs completed (usually none), and these due routines were skipped.
    case ran([CoreRoutineRun], skipped: [CoreRoutineSkip])
    /// Routines are paused while a client's items are deleted or expire (`whimbrel_client_job_begin`).
    case paused
    /// The check could not run; nothing ran. `kind` is core's (`bad_input`, `db`, `internal`), or empty when core gave
    /// no answer or the reply did not read; `detail` is core's one line, in English.
    case failed(kind: String, detail: String)

    static let noAnswer = CoreTickOutcome.failed(kind: "", detail: "")

    /// Core's reply to a check, read directly so an error keeps its kind and detail.
    static func parse(_ text: String) -> CoreTickOutcome {
        struct Failure: Decodable {
            let kind: String
            let detail: String?
        }
        struct Reply: Decodable {
            let ok: Bool
            let data: [CoreRoutineRun]?
            let skipped: [CoreRoutineSkip.Lenient]?
            let error: Failure?
        }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: Data(text.utf8)) else { return .noAnswer }
        guard reply.ok else {
            guard let error = reply.error else { return .noAnswer }
            return .failed(kind: error.kind, detail: error.detail ?? "")
        }
        return .ran(reply.data ?? [], skipped: CoreRoutineSkip.list(reply.skipped))
    }
}

/// What Run now did (`whimbrel_routine_run_now`).
enum CoreRunNowOutcome: Equatable {
    /// The runs it made; none when the spend cap, a budget or the providers stopped it, and then `skipped` says why.
    case ran([CoreRoutineRun], skipped: [CoreRoutineSkip])
    /// A meeting is recording; routines wait until it ends.
    case recording
    /// Meeting Prep and the Away follow-up are not run on demand.
    case notRunnable
    case notFound
    /// Routines are paused while a client's items are deleted or expire (`whimbrel_client_job_begin` refused).
    case paused
    /// The routine scheduler has not started yet, so there is nothing to run with.
    case notStarted
    /// Core could not start the run: `kind` is `bad_input` or `db`, `detail` the underlying error on one line.
    case failed(kind: String, detail: String)
    /// Core's reply could not be read.
    case unreadable
}

/// Why core did not save or delete a custom routine; `code` is `CustomRoutineError::code`.
struct CoreCustomRoutineError: Error, Equatable {
    let code: String
}

/// JSON shape matching core/agent's `WriteActionPayload` (Task 2) -- the exact
/// payload `whimbrel_routines_pending_action_json` returns for one pending write
/// action. A single `"kind"`-tagged enum, not two separate structs, so decoding
/// can switch straight to the right variant off the JSON's own `"kind"` field
/// rather than guessing which shape to try first -- same discriminated-decode
/// pattern as `CoreLLMError`'s own `init(from:)` above.
enum CoreWriteActionPayload: Decodable {
    case createCalendarEvent(title: String, startUnixMs: Int64, endUnixMs: Int64)
    case sendEmail(to: String, subject: String, body: String)
    /// A custom routine's proposed email: the person opens it in Gmail and sends it themselves. Whimbrel never sends it.
    case createGmailDraft(to: String, subject: String, body: String)

    private enum CodingKeys: String, CodingKey {
        case kind, title
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case to, subject, body
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "create_calendar_event":
            self = .createCalendarEvent(
                title: try container.decode(String.self, forKey: .title),
                startUnixMs: try container.decode(Int64.self, forKey: .startUnixMs),
                endUnixMs: try container.decode(Int64.self, forKey: .endUnixMs)
            )
        case "send_email":
            self = .sendEmail(
                to: try container.decode(String.self, forKey: .to),
                subject: try container.decode(String.self, forKey: .subject),
                body: try container.decode(String.self, forKey: .body)
            )
        case "create_gmail_draft":
            self = .createGmailDraft(
                to: try container.decode(String.self, forKey: .to),
                subject: try container.decode(String.self, forKey: .subject),
                body: try container.decode(String.self, forKey: .body)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "unknown write action kind: \(kind)")
        }
    }
}

/// JSON shape of `whimbrel_routines_plan_write_action`'s `plan` (core/api::write_action).
struct CoreWriteActionPlan: Codable, Equatable {
    let runId: Int64
    /// `"google-calendar"` or `"gmail"`.
    let connector: String
    let tool: String
    let argsJson: String
    let tokenEnv: String
    let noTokenMessage: String
    let successSummary: String
    let terminalFailureSummary: String

    enum CodingKeys: String, CodingKey {
        case runId = "run_id"
        case connector, tool
        case argsJson = "args_json"
        case tokenEnv = "token_env"
        case noTokenMessage = "no_token_message"
        case successSummary = "success_summary"
        case terminalFailureSummary = "terminal_failure_summary"
    }
}

enum CoreWriteActionPlanResult {
    case notClaimable
    case undecodable
    /// A custom routine's run held an action other than an email draft; core finalized it as failed and nothing is called.
    case refused
    /// A custom routine's email draft: core finalized it as done when the person opened it in Gmail; nothing is called.
    case handedOff
    case planned(CoreWriteActionPlan)
}

/// The real outcome of one connector round trip, as `whimbrel_routines_settle_write_action`
/// takes it. `success`/`terminalFailure` reached Google (finalize); `retryableFailure`/
/// `noToken` did not (release, the draft survives).
enum CoreWriteActionOutcome: Equatable {
    case success(resultJson: String)
    /// `reason` is the connector's own error (for example "Gmail API returned 403 (insufficientPermissions)"), kept
    /// after the run's summary; nil when the connector gave none.
    case terminalFailure(reason: String?)
    case retryableFailure(reason: String)
    case noToken

    /// A rejected send's line with the connector's reason after it, the way core stores a run's
    /// (`write_action::failure_summary`): one line, at most 300 characters, in parentheses.
    static func rejected(_ line: String, reason: String?) -> String {
        let words = (reason ?? "").split(whereSeparator: { $0.isWhitespace || $0.isNewline }).joined(separator: " ")
        var kept = words
        while kept.hasSuffix(".") { kept.removeLast() }
        guard !kept.isEmpty else { return line }
        if kept.count > 300 { kept = String(kept.prefix(300)) + "…" }
        return "\(line) (\(kept))"
    }

    fileprivate var json: String {
        switch self {
        case let .success(resultJson):
            let data = (try? JSONSerialization.data(withJSONObject: ["kind": "success", "result_json": resultJson])) ?? Data()
            return String(decoding: data, as: UTF8.self)
        case let .terminalFailure(reason):
            var object: [String: Any] = ["kind": "terminal_failure"]
            if let reason, !reason.isEmpty { object["reason"] = reason }
            let data = (try? JSONSerialization.data(withJSONObject: object)) ?? Data()
            return String(decoding: data, as: UTF8.self)
        case let .retryableFailure(reason):
            let data = (try? JSONSerialization.data(withJSONObject: ["kind": "retryable_failure", "reason": reason])) ?? Data()
            return String(decoding: data, as: UTF8.self)
        case .noToken: return #"{"kind":"no_token"}"#
        }
    }
}

/// What `whimbrel_oauth_begin` takes (core/api::oauth::ProviderConfig).
struct CoreOAuthConfig: Encodable {
    let provider: String
    let clientId: String
    let clientSecret: String?
    let scope: String

    enum CodingKeys: String, CodingKey {
        case provider
        case clientId = "client_id"
        case clientSecret = "client_secret"
        case scope
    }
}

/// What `whimbrel_oauth_begin` returns: open `authURL` in a browser, then wait.
struct CoreOAuthSession: Decodable {
    let sessionId: String
    let authURL: URL
    let redirectURI: String

    enum CodingKeys: String, CodingKey {
        case sessionId = "session_id"
        case authURL = "auth_url"
        case redirectURI = "redirect_uri"
    }
}

/// core/api::oauth's error set, as `whimbrel_oauth_wait`/`whimbrel_oauth_refresh` report it.
enum CoreOAuthError: Error, Equatable {
    case listenerFailed
    case stateMismatch
    case timedOut
    case authorizationDenied(String)
    case tokenExchangeFailed
    case tokenRefreshFailed
    /// The provider answered `invalid_grant`: the refresh token is revoked or expired.
    case refreshTokenRevoked
    case noRefreshTokenReturned
    case cancelled
    case unknownSession
    case unknownProvider

    fileprivate init(code: String, reason: String?) {
        switch code {
        case "state_mismatch": self = .stateMismatch
        case "timed_out": self = .timedOut
        case "authorization_denied": self = .authorizationDenied(reason ?? "")
        case "token_exchange_failed": self = .tokenExchangeFailed
        case "token_refresh_failed": self = .tokenRefreshFailed
        case "refresh_token_revoked": self = .refreshTokenRevoked
        case "no_refresh_token_returned": self = .noRefreshTokenReturned
        case "cancelled": self = .cancelled
        case "unknown_session": self = .unknownSession
        case "unknown_provider": self = .unknownProvider
        default: self = .listenerFailed
        }
    }
}

struct CoreWriteActionSettled: Decodable {
    let finalized: Bool
    let userMessage: String?

    enum CodingKeys: String, CodingKey {
        case finalized, code, params
        case userMessage = "user_message"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        finalized = try c.decode(Bool.self, forKey: .finalized)
        userMessage = try c.decodeIfPresent(String.self, forKey: .userMessage).map {
            CoreUserMessage(
                code: try c.decodeIfPresent(String.self, forKey: .code),
                params: try c.decodeIfPresent([String: CoreParam].self, forKey: .params),
                message: $0
            ).localized()
        }
    }
}

/// A Google Calendar access problem core read from the connector's error
/// (`whimbrel_connector_classify_calendar_error`).
struct CoreCalendarAccessIssue: Decodable, Equatable {
    enum Code: String, Decodable {
        /// Google's grant doesn't include Calendar; signing in again and allowing it fixes it.
        case notGranted = "calendar_access_not_granted"
        /// Any other non-rate-limit 403: the API is off or a Workspace admin blocks the app.
        case blocked = "calendar_access_blocked"
    }
    let code: Code
    let status: Int
    let reason: String?
}

/// One connector tool call the shell makes between `*SyncRequest` and `apply*Sync`
/// (core/api::connectors::ToolCall).
struct CoreConnectorToolCall: Decodable {
    let tool: String
    let argsJson: String

    enum CodingKeys: String, CodingKey {
        case tool
        case argsJson = "args_json"
    }
}

/// JSON shape of `whimbrel_connector_calendar_apply`'s result.
struct CoreCalendarApplyOutcome: Decodable {
    let needsFullResync: Bool
    let meetings: [QualifyingMeeting]
    /// Every event the account holds, meeting or not (Ask's schedule answers read these).
    let schedule: [CoreScheduleEvent]
    let cancelledCount: Int
    let deletionFailed: Bool
    let tokenSaved: Bool

    enum CodingKeys: String, CodingKey {
        case needsFullResync = "needs_full_resync"
        case meetings, schedule
        case cancelledCount = "cancelled_count"
        case deletionFailed = "deletion_failed"
        case tokenSaved = "token_saved"
    }
}

/// One event on a Google calendar, meeting or not, all-day ones too (core/api::connectors::calendar's
/// `ScheduleEvent`). Read only to answer schedule questions in Ask; never prompts or records.
struct CoreScheduleEvent: Codable, Equatable {
    var id: String
    var title: String
    var startUnixMs: Int64
    var endUnixMs: Int64
    var allDay: Bool
    var attendees: [String]
    var link: String
    var location: String
    var selfResponse: SelfResponse?

    enum CodingKeys: String, CodingKey {
        case id, title, attendees, link, location
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case allDay = "all_day"
        case selfResponse = "self_response"
    }
}

/// JSON shape of `whimbrel_connector_gmail_apply`'s result.
struct CoreGmailApplyOutcome: Decodable {
    let needsFullResync: Bool
    let deleted: Int
    let upserted: Int
    let applied: Bool
    let historySaved: Bool

    enum CodingKeys: String, CodingKey {
        case needsFullResync = "needs_full_resync"
        case deleted, upserted, applied
        case historySaved = "history_saved"
    }
}

/// JSON shape of `whimbrel_connector_accounts_list`'s result (core/api::connectors::accounts).
struct CoreConnectorAccounts: Decodable, Equatable {
    let emails: [String]
    let defaultEmail: String?

    enum CodingKeys: String, CodingKey {
        case emails
        case defaultEmail = "default_email"
    }
}

/// One calendar event, as sent to `whimbrel_routines_tick`'s `today_events_json`
/// parameter (Swift's EventKit read of today's qualifying meetings).
struct CoreCalendarEventSummary: Encodable {
    let title: String
    let startUnixMs: Int64
    /// The event's calendar id: core leaves a client's event out of the brief by it (X6).
    var id: String? = nil

    enum CodingKeys: String, CodingKey {
        case title
        case startUnixMs = "start_unix_ms"
        case id
    }
}

/// JSON shape sent to `whimbrel_llm_answer`/`whimbrel_llm_daily_digest` as
/// `routing_config_json` (Settings UI — see
/// docs/superpowers/specs/2026-07-27-settings-ui-routing-design.md). Null key fields
/// mean "no key configured"; null cap fields mean "unset, use the conservative built-in
/// default" — `0` is the distinct, meaningful "explicit opt-out" value, so callers must
/// never coerce an unset cap to `0` before constructing this.
struct CoreRoutingConfig: Encodable {
    let anthropicKey: String?
    let openaiKey: String?
    let googleKey: String?
    let typesafeKey: String?
    let userDailyCapCents: Int?
    let globalDailyCapCents: Int?
    let sensitive: Bool
    let preferredProvider: String
    let preferredModel: String
    let customInstructions: String
    let dailyDigestInstructions: String
    let weeklyDigestInstructions: String
    /// The user's Profile text (empty when off); core composes it into prompts.
    var profile: String = ""
    /// Cheap-first routing: light tasks use the cheapest model the user has. Core's
    /// default is on (docs/superpowers/specs/2026-10-29-cheap-first-routing-and-key-on-ramp-design.md).
    var cheapFirst: Bool = true
    /// Whether Ollama is a link in the chain at all; ignored in local-only mode.
    var useLocalModel: Bool = true
    var openrouterKey: String? = nil
    /// The user's OpenRouter pick; empty means none yet, and core adds no link.
    var openrouterModel: String = ""
    /// Cents per 1K input and output per OpenRouter model id, cached from the catalogue.
    var openrouterPrices: [String: Price] = [:]
    /// BCP 47 tag notes and summaries are written in; "" adds no language line (AppLanguage.outputTag).
    var outputLanguage: String = ""
    /// The signed-in sync account's Google ID token and this device's public key, for
    /// Whimbrel AI (`SyncState.whimbrelCredentials`); nil when sync isn't signed in.
    var whimbrelIdToken: String? = nil
    var whimbrelDeviceKey: String? = nil
    /// The Ollama model every call streams with. Core treats an Ollama cloud model as hosted, and
    /// in local-only mode refuses to stream when it is cloud or unknown (client exclusion, X6).
    var ollamaModel: String = ""
    /// Google "Limited Use" (core/api routing::LimitedUseSettings). Always encoded:
    /// core keeps them process-wide, and a routing JSON without them turns them off.
    var googleAiBillingConfirmed: Bool = false
    var remoteOllamaGoogleData: Bool = false
    /// The Ollama model THIS call's prompt is streamed against (read per call by
    /// `whimbrel_llm_prepare_ask` / `whimbrel_llm_prepare_window_ask`); "" is unknown, and
    /// core then fails closed.
    var streamedOllamaModel: String = ""
    /// That Ollama's base URL; "" is core's default, http://localhost:11434.
    var streamedOllamaBaseUrl: String = ""
    /// The user's own OpenAI-compatible server (issue 1480): core uses it only while `preferredProvider` is "custom".
    var customBaseUrl: String = ""
    var customModel: String = ""
    var customApiKey: String? = nil
    var customContextTokens: Int? = nil
    /// The calendar a schedule question ("what do I have tomorrow?") is answered from, set per Ask by
    /// `AppState.askCalendarSnapshot`. Nil leaves the Ask as it was (core/llm calendar_ask).
    var calendar: CoreAskCalendar? = nil

    /// Cents per 1K tokens, in and out, as core's price table counts.
    struct Price: Codable, Equatable {
        let `in`: Double
        let out: Double
    }

    /// A copy carrying the TypeSafe key; set only at the moment of the core call.
    func withTypesafeKey(_ key: String?) -> CoreRoutingConfig {
        CoreRoutingConfig(
            anthropicKey: anthropicKey, openaiKey: openaiKey, googleKey: googleKey, typesafeKey: key,
            userDailyCapCents: userDailyCapCents, globalDailyCapCents: globalDailyCapCents,
            sensitive: sensitive, preferredProvider: preferredProvider, preferredModel: preferredModel,
            customInstructions: customInstructions, dailyDigestInstructions: dailyDigestInstructions,
            weeklyDigestInstructions: weeklyDigestInstructions, profile: profile,
            cheapFirst: cheapFirst, useLocalModel: useLocalModel,
            openrouterKey: openrouterKey, openrouterModel: openrouterModel, openrouterPrices: openrouterPrices,
            outputLanguage: outputLanguage,
            whimbrelIdToken: whimbrelIdToken, whimbrelDeviceKey: whimbrelDeviceKey,
            ollamaModel: ollamaModel,
            googleAiBillingConfirmed: googleAiBillingConfirmed, remoteOllamaGoogleData: remoteOllamaGoogleData,
            streamedOllamaModel: streamedOllamaModel, streamedOllamaBaseUrl: streamedOllamaBaseUrl,
            customBaseUrl: customBaseUrl, customModel: customModel, customApiKey: customApiKey, customContextTokens: customContextTokens,
            calendar: calendar
        )
    }

    /// A copy for a call that must stay on this computer: core's `sensitive` (local-only) routing, which keeps every hosted link out of the chain.
    func localOnly() -> CoreRoutingConfig {
        CoreRoutingConfig(
            anthropicKey: anthropicKey, openaiKey: openaiKey, googleKey: googleKey, typesafeKey: typesafeKey,
            userDailyCapCents: userDailyCapCents, globalDailyCapCents: globalDailyCapCents,
            // A preferred custom server stays named: core keeps it in a local-only chain only when it is on this computer.
            sensitive: true, preferredProvider: preferredProvider == "custom" ? "custom" : "ollama", preferredModel: preferredModel,
            customInstructions: customInstructions, dailyDigestInstructions: dailyDigestInstructions,
            weeklyDigestInstructions: weeklyDigestInstructions, profile: profile,
            cheapFirst: cheapFirst, useLocalModel: useLocalModel,
            openrouterKey: openrouterKey, openrouterModel: openrouterModel, openrouterPrices: openrouterPrices,
            outputLanguage: outputLanguage,
            whimbrelIdToken: whimbrelIdToken, whimbrelDeviceKey: whimbrelDeviceKey,
            ollamaModel: ollamaModel,
            googleAiBillingConfirmed: googleAiBillingConfirmed, remoteOllamaGoogleData: remoteOllamaGoogleData,
            streamedOllamaModel: streamedOllamaModel, streamedOllamaBaseUrl: streamedOllamaBaseUrl,
            customBaseUrl: customBaseUrl, customModel: customModel, customApiKey: customApiKey, customContextTokens: customContextTokens,
            calendar: calendar
        )
    }

    enum CodingKeys: String, CodingKey {
        case anthropicKey = "anthropic_key"
        case openaiKey = "openai_key"
        case googleKey = "google_key"
        case typesafeKey = "typesafe_key"
        case userDailyCapCents = "user_daily_cap_cents"
        case globalDailyCapCents = "global_daily_cap_cents"
        case sensitive
        case preferredProvider = "preferred_provider"
        case preferredModel = "preferred_model"
        case customInstructions = "custom_instructions"
        case dailyDigestInstructions = "daily_digest_instructions"
        case weeklyDigestInstructions = "weekly_digest_instructions"
        case outputLanguage = "output_language"
        case profile
        case cheapFirst = "cheap_first"
        case useLocalModel = "use_local_model"
        case openrouterKey = "openrouter_key"
        case openrouterModel = "openrouter_model"
        case openrouterPrices = "openrouter_prices"
        case whimbrelIdToken = "whimbrel_id_token"
        case whimbrelDeviceKey = "whimbrel_device_key"
        case ollamaModel = "ollama_model"
        case googleAiBillingConfirmed = "google_ai_billing_confirmed"
        case remoteOllamaGoogleData = "remote_ollama_google_data"
        case streamedOllamaModel = "streamed_ollama_model"
        case streamedOllamaBaseUrl = "streamed_ollama_base_url"
        case customBaseUrl = "custom_base_url"
        case customModel = "custom_model"
        case customApiKey = "custom_api_key"
        case customContextTokens = "custom_context_tokens"
        case calendar
    }
}

/// The calendar one Ask carries so core can answer a schedule question ("what meetings do I have
/// tomorrow?") from it: the events Today shows, from a little before now to the end of the week window,
/// as the `calendar` object of the routing JSON (core/api routing `parse_calendar`).
struct CoreAskCalendar: Encodable, Equatable {
    /// A calendar is connected and was read (EventKit access, or a connected Google account).
    var connected: Bool
    /// The events cover `[fromUnixMs, untilUnixMs)`: a quiet stretch inside it is a free one.
    var fromUnixMs: Int64
    var untilUnixMs: Int64
    var events: [Event]
    /// How to connect a calendar, in the user's words (core says it when none is connected).
    var connectHint: String
    /// Some events are only the meetings (the ones other devices synced): core then says "meetings" and never
    /// calls a time free. False when every source sends all its events.
    var meetingsOnly: Bool

    struct Event: Encodable, Equatable {
        var id: String
        var title: String
        var startUnixMs: Int64
        var endUnixMs: Int64
        var allDay: Bool
        var attendees: [String]
        var link: String
        /// "google" for the Google connector (Limited Use data in core), "eventkit" otherwise.
        var source: String
        var location: String = ""

        enum CodingKeys: String, CodingKey {
            case id, title, attendees, link, source, location
            case startUnixMs = "start_unix_ms"
            case endUnixMs = "end_unix_ms"
            case allDay = "all_day"
        }
    }

    enum CodingKeys: String, CodingKey {
        case connected, events
        case fromUnixMs = "from_unix_ms"
        case untilUnixMs = "until_unix_ms"
        case connectHint = "connect_hint"
        case meetingsOnly = "meetings_only"
    }

    /// `events` (already merged and deduped the way Today shows them) as one Ask's calendar. Events that
    /// repeat an id and start are listed once.
    static func make(events all: [Event], connected: Bool, meetingsOnly: Bool, from: Date, until: Date, connectHint: String) -> CoreAskCalendar {
        func ms(_ d: Date) -> Int64 { Int64((d.timeIntervalSince1970 * 1000).rounded()) }
        var seen = Set<String>()
        let events = all.filter { seen.insert("\($0.id)#\($0.startUnixMs)").inserted }
        return CoreAskCalendar(connected: connected, fromUnixMs: ms(from), untilUnixMs: ms(until), events: events, connectHint: connectHint, meetingsOnly: meetingsOnly)
    }
}

extension CoreAskCalendar.Event {
    /// An EventKit, synced or detected meeting as an Ask event.
    init(_ m: QualifyingMeeting) {
        func ms(_ d: Date) -> Int64 { Int64((d.timeIntervalSince1970 * 1000).rounded()) }
        self.init(
            id: m.id, title: m.title, startUnixMs: ms(m.startDate), endUnixMs: ms(m.endDate), allDay: m.isAllDay,
            attendees: m.attendees, link: m.conferenceLink?.url.absoluteString ?? "",
            source: m.source == .googleCalendar ? "google" : "eventkit"
        )
    }

    /// A Google Calendar event as an Ask event (Limited Use data: core withholds it from a provider that may not receive it).
    init(google e: CoreScheduleEvent) {
        self.init(
            id: e.id, title: e.title, startUnixMs: e.startUnixMs, endUnixMs: e.endUnixMs, allDay: e.allDay,
            attendees: e.attendees, link: e.link, source: "google", location: e.location
        )
    }
}

/// One OpenRouter catalogue entry with its price, as `whimbrel_key_check` returns it
/// for that provider (core/api::hosted_models::OpenRouterModel).
struct CoreOpenRouterModel: Codable, Equatable {
    let id: String
    let inCentsPer1k: Double
    let outCentsPer1k: Double

    enum CodingKeys: String, CodingKey {
        case id
        case inCentsPer1k = "in_cents_per_1k"
        case outCentsPer1k = "out_cents_per_1k"
    }
}

/// JSON shape matching `whimbrel_data_counts` (core/memory::DataCounts): rows per kind.
struct CoreDataCounts: Codable, Equatable {
    let captures: Int64
    let transcriptLines: Int64
    let snapshots: Int64
    let emails: Int64
    let calendarEvents: Int64
    let meetings: Int64
    let episodes: Int64
    let threads: Int64
    let conversations: Int64
    let routines: Int64
    let routineRuns: Int64
    let topics: Int64
    let entities: Int64
    let usageRows: Int64
    let liveAlerts: Int64
}

/// JSON shape matching `whimbrel_export_all` (core/api::your_data::ExportAllReport).
struct CoreExportAllReport: Codable, Equatable {
    let folder: String
    let files: Int
    let bytes: Int64
    let meetings: Int
    let transcriptLines: Int
    let captures: Int
    let emails: Int
    let calendarEvents: Int
    let snapshots: Int
    let conversations: Int
    let routines: Int
    let topicsWritten: Int
}

/// A failed `whimbrel_vault_update`: `message` is core's raw error text, for the log.
struct CoreVaultError: Error, Equatable {
    let message: String
}

/// The `report` of `whimbrel_vault_update` (core/api::topics_export::VaultReport).
struct CoreVaultReport: Decodable, Equatable {
    let written: Int
    let unchanged: Int
    let archived: Int
    let deleted: Int
    let skipped: Int
}

/// JSON shape matching `whimbrel_usage_totals` (core/api::usage::UsageTotals): spend in
/// cents for the windows the Model usage screen shows, UTC days.
struct CoreUsageTotals: Codable, Equatable {
    struct ProviderSpend: Codable, Equatable {
        let provider: String
        let cents: Int64
    }

    let todayCents: Int64
    let last30DaysCents: Int64
    let monthToDateCents: Int64
    let last30DaysByProvider: [ProviderSpend]
    /// This UTC month's spend per paid provider, the user's other computers included; nil
    /// from a core without it.
    var monthToDateByProvider: [ProviderSpend]? = nil

    enum CodingKeys: String, CodingKey {
        case todayCents = "today_cents"
        case last30DaysCents = "last_30_days_cents"
        case monthToDateCents = "month_to_date_cents"
        case last30DaysByProvider = "last_30_days_by_provider"
        case monthToDateByProvider = "month_to_date_by_provider"
    }

    /// Last-30-day spend for one provider id, zero when it made no calls.
    func cents(for provider: String) -> Int64 {
        last30DaysByProvider.first { $0.provider == provider }?.cents ?? 0
    }

    /// This month's spend for one provider id, zero when it made no calls.
    func monthCents(for provider: String) -> Int64 {
        monthToDateByProvider?.first { $0.provider == provider }?.cents ?? 0
    }
}

/// One call as `whimbrel_usage_list` returns it (core/api::usage::UsageRow).
struct CoreUsageRow: Codable, Identifiable, Equatable {
    let tsUnixMs: Int64
    let task: String
    let provider: String
    let model: String
    let inputTokens: Int64?
    let outputTokens: Int64?
    let estimatedCostCents: Int64
    /// A local call is not metered; the screen says "local", never a zero.
    let local: Bool

    var id: String { "\(tsUnixMs)-\(provider)-\(model)-\(task)" }

    enum CodingKeys: String, CodingKey {
        case tsUnixMs = "ts_unix_ms"
        case task, provider, model, local
        case inputTokens = "input_tokens"
        case outputTokens = "output_tokens"
        case estimatedCostCents = "estimated_cost_cents"
    }
}

/// One row of the key on-ramp table (`whimbrel_providers`, core/api::providers).
struct CoreProviderInfo: Codable, Identifiable, Equatable {
    struct DataTerms: Codable, Equatable {
        let noteId: String?
        let text: String
        /// `text` from the String Catalog by `note_id`.
        var localizedText: String { CoreUserMessage(code: noteId, params: nil, message: text).localized() }
        /// ISO date the policy page was last read.
        let checked: String

        enum CodingKeys: String, CodingKey {
            case noteId = "note_id"
            case text, checked
        }
    }

    let id: String
    let name: String
    let keyPageUrl: String?
    let policyUrl: String?
    let keyPrefix: String?
    let dataTerms: DataTerms?
    let cheapModel: String

    enum CodingKeys: String, CodingKey {
        case id, name
        case keyPageUrl = "key_page_url"
        case policyUrl = "policy_url"
        case keyPrefix = "key_prefix"
        case dataTerms = "data_terms"
        case cheapModel = "cheap_model"
    }
}

/// What the address of the user's own model server says by itself (`whimbrel_custom_server_place`, core
/// `llm::CustomServer`): core's rules, with no request. A name that needs looking up is `pending` until
/// `lookUp` has answered it off the main thread.
struct CoreCustomServerPlace: Decodable, Equatable {
    /// The address parsed, so with a model the server is set up.
    var usable = false
    /// localhost or a loopback address.
    var thisComputer = false
    /// On this computer, or (when the person's switch allows) on their network or Tailscale, and the model is not
    /// one of Ollama's cloud models: what Local-only mode and excluded clients allow.
    var local = false
    /// The address is a name that has to be looked up before `local` is known.
    var pending = false
    var https = false
    var problem: String?

    enum CodingKeys: String, CodingKey {
        case usable, local, https, pending, problem
        case thisComputer = "this_computer"
    }

    /// Never blocks. A name answers with what `lookUp` last found for it.
    static func of(address: String, model: String) -> CoreCustomServerPlace {
        let now = read(address: address, model: model, whimbrel_custom_server_place)
        guard now.pending else { return now }
        return lookups.withLock { $0[address + "\n" + model] } ?? now
    }

    /// The address is a name core has to look up. Never blocks.
    static func needsLookUp(address: String, model: String) -> Bool {
        read(address: address, model: model, whimbrel_custom_server_place).pending
    }

    /// Blocking: never on the main thread.
    static func lookUp(address: String, model: String) -> CoreCustomServerPlace {
        var found = read(address: address, model: model, whimbrel_custom_server_place_looked_up)
        found.pending = false
        lookups.withLock { $0[address + "\n" + model] = found }
        return found
    }

    private static let lookups = OSAllocatedUnfairLock<[String: CoreCustomServerPlace]>(initialState: [:])

    private static func read(
        address: String, model: String, _ ask: (UnsafePointer<CChar>?, UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>?
    ) -> CoreCustomServerPlace {
        guard let json = address.withCString({ a in model.withCString { m in ask(a, m) } }) else { return CoreCustomServerPlace() }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode(CoreCustomServerPlace.self, from: Data(String(cString: json).utf8))) ?? CoreCustomServerPlace()
    }
}

/// What the user's own model server answered to Check (`whimbrel_custom_server_check`, core/api::hosted_models::
/// CustomServerCheck). Never holds the key.
struct CoreCustomServerCheck: Decodable, Equatable {
    /// "this_computer", "private_network" or "public"; nil when the address could not be placed.
    var scope: String?
    var models: [String] = []
    /// nil when the list was read; else a stable code.
    var problem: String?

    /// Blocking (up to 30 s): call off the main actor and never on the store queue. Nil when core gave no answer.
    static func run(address: String, apiKey: String?) -> CoreCustomServerCheck? {
        let ask: (UnsafePointer<CChar>?) -> UnsafeMutablePointer<CChar>? = { key in address.withCString { whimbrel_custom_server_check($0, key) } }
        guard let json = apiKey.map({ $0.withCString(ask) }) ?? ask(nil) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreCustomServerCheck.self, from: Data(String(cString: json).utf8))
    }
}

/// What saving a key found out (`whimbrel_key_check`, core/api::hosted_models::KeyCheck),
/// decoded off its `status` tag.
enum CoreKeyCheck: Equatable {
    /// `prices` is filled for OpenRouter only.
    case valid(models: [String], prices: [CoreOpenRouterModel])
    case refused(message: String)
    case unreachable(message: String)
    case other(message: String)

    /// The one line the key row shows for this outcome.
    var message: String {
        switch self {
        case let .valid(models, _):
            return String(localized: "Saved. \(models.count) models available.")
        case let .refused(message), let .unreachable(message), let .other(message):
            return message
        }
    }

    /// Whether the line is a problem the user has to act on (a refused key) rather than
    /// a note (saved, or offline for now).
    var isError: Bool {
        if case .refused = self { return true }
        if case .other = self { return true }
        return false
    }
}

extension CoreKeyCheck: Decodable {
    private enum CodingKeys: String, CodingKey { case status, models, prices, message, code, params }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let status = try container.decode(String.self, forKey: .status)
        switch status {
        case "valid":
            self = .valid(
                models: try container.decodeIfPresent([String].self, forKey: .models) ?? [],
                prices: try container.decodeIfPresent([CoreOpenRouterModel].self, forKey: .prices) ?? []
            )
        case "refused", "unreachable":
            let message = CoreUserMessage(
                code: try container.decodeIfPresent(String.self, forKey: .code),
                params: try container.decodeIfPresent([String: CoreParam].self, forKey: .params),
                message: try container.decode(String.self, forKey: .message)
            ).localized()
            self = status == "refused" ? .refused(message: message) : .unreachable(message: message)
        default:
            self = .other(message: try container.decodeIfPresent(String.self, forKey: .message) ?? String(localized: "Couldn't check the key."))
        }
    }
}

/// JSON shape matching `whimbrel_llm_spend_today`'s return value (FR-CHAT-2
/// governance): today's spend so far, in cents, using the same UTC-midnight day
/// boundary as `check_spend_cap`.
struct CoreSpendToday: Codable {
    let userCents: Int64
    let globalCents: Int64

    enum CodingKeys: String, CodingKey {
        case userCents = "user_cents"
        case globalCents = "global_cents"
    }
}

/// Discriminated result of an LLM-governed FFI call (`whimbrel_llm_answer`,
/// `whimbrel_llm_daily_digest`, `whimbrel_llm_summarize_meeting`) — LB0-5. A `nil`
/// return on the enclosing `Result<T, CoreLLMError>?` (see `askQuestion`, etc.) is
/// unrelated to this type — it means genuinely invalid usage (null/invalid handle,
/// malformed argument JSON), not a well-formed error. `CoreLLMError` only ever
/// represents a real `{"ok":false,"error":{...}}` envelope from a call that reached
/// the Rust core.
enum CoreLLMError: Error, Equatable, Decodable {
    case spendCap(scope: Scope, spentCents: Int64, capCents: Int64)
    case providerFailure
    /// A provider failure core could explain (the envelope's optional `reason`).
    case providerFailureBecause(ProviderFailureReason)
    case noTranscript
    /// Ask about this window: the window's text is empty or blank.
    case noText
    /// Ask about this window: local-only mode, and no local model is installed.
    case localModelMissing
    /// Every provider left is over its monthly budget (`provider` is a core id such as "openai").
    case budgetSpent(provider: String, spentCents: Int64, budgetCents: Int64)
    /// The sourced Ask calls refused the request for a reason of their own that is not a provider problem (a filter that does not
    /// validate, `invalid_filter`, or a kind a later core adds). Only `CoreLLMEnvelope.sourcedResult` produces it; every other call
    /// decodes such a kind as `.providerFailure`, as before.
    case searchNotRun

    enum Scope: String, Decodable {
        case user
        case global
    }

    /// Why every provider failed, from `llm::ProviderFailureKind`. Kinds without their own
    /// message (network, other) and unknown ones fail to decode, leaving `.providerFailure`.
    enum ProviderFailureReason: Equatable, Decodable {
        case ollamaNotRunning
        case ollamaModelMissing(model: String)
        case noProviderConfigured
        case unauthorized(provider: String)
        case rateLimited(provider: String)
        /// The Whimbrel AI prepaid credit is used up.
        case creditExhausted
        /// The provider has no such model, and no default answered for it either.
        case modelUnavailable(provider: String, model: String)
        /// Not sent: the request involves a client excluded from hosted models (core never names the client).
        /// A refused stream is retried with local-only routing (Task 10).
        case excludedClient
        /// Ollama's answer filled the model's context window before it was finished.
        case ollamaCutOff(model: String)
        /// Not sent to `provider`: the meeting may hold Google Calendar text.
        case googleDataWithheld(provider: String)
        /// Not sent: the exclusion setting could not be read, so no hosted request goes until it can.
        case exclusionUnreadable
        /// The user's own server (issue 1480) could not be reached.
        case customServerUnreachable

        private enum CodingKeys: String, CodingKey { case kind, model, provider }

        init(from decoder: Decoder) throws {
            let container = try decoder.container(keyedBy: CodingKeys.self)
            switch try container.decode(String.self, forKey: .kind) {
            case "ollama_not_running": self = .ollamaNotRunning
            case "ollama_model_missing": self = .ollamaModelMissing(model: try container.decode(String.self, forKey: .model))
            case "no_provider_configured": self = .noProviderConfigured
            case "unauthorized": self = .unauthorized(provider: try container.decode(String.self, forKey: .provider))
            case "rate_limited": self = .rateLimited(provider: try container.decode(String.self, forKey: .provider))
            case "credit_exhausted": self = .creditExhausted
            case "model_unavailable":
                self = .modelUnavailable(
                    provider: try container.decode(String.self, forKey: .provider),
                    model: try container.decode(String.self, forKey: .model))
            case "excluded_client": self = .excludedClient
            case "ollama_cut_off": self = .ollamaCutOff(model: try container.decode(String.self, forKey: .model))
            case "google_data_withheld": self = .googleDataWithheld(provider: try container.decode(String.self, forKey: .provider))
            case "exclusion_unreadable": self = .exclusionUnreadable
            // Only for the user's own server: any other provider keeps the general line.
            case "network" where ["custom", "custom_local"].contains((try? container.decode(String.self, forKey: .provider)) ?? ""):
                self = .customServerUnreachable
            default: throw DecodingError.dataCorruptedError(forKey: .kind, in: container, debugDescription: "no message of its own")
            }
        }
    }

    private enum CodingKeys: String, CodingKey {
        case kind, scope, provider, reason
        case spentCents = "spent_cents"
        case capCents = "cap_cents"
        case budgetCents = "budget_cents"
    }

    init(from decoder: Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        let kind = try container.decode(String.self, forKey: .kind)
        switch kind {
        case "spend_cap":
            let scope = try container.decode(Scope.self, forKey: .scope)
            let spentCents = try container.decode(Int64.self, forKey: .spentCents)
            let capCents = try container.decode(Int64.self, forKey: .capCents)
            self = .spendCap(scope: scope, spentCents: spentCents, capCents: capCents)
        case "no_transcript":
            self = .noTranscript
        case "no_text":
            self = .noText
        case "local_model_missing":
            self = .localModelMissing
        case "budget_spent":
            self = .budgetSpent(
                provider: try container.decode(String.self, forKey: .provider),
                spentCents: try container.decode(Int64.self, forKey: .spentCents),
                budgetCents: try container.decode(Int64.self, forKey: .budgetCents))
        default:
            // "provider_failure", or any future kind this build doesn't recognize yet
            // -- falls back to the generic case rather than failing to decode,
            // matching this codebase's forward-compat convention for unrecognized
            // string enums (e.g. core/memory's MeetingTrigger::from_str).
            let reason = try? container.decode(ProviderFailureReason.self, forKey: .reason)
            self = reason.map { .providerFailureBecause($0) } ?? .providerFailure
        }
    }

    /// User-facing text for the Ask-chat and meeting-summary-regenerate UIs (LB0-5) —
    /// kept here, not duplicated per call site, so both surfaces stay in sync.
    var userFacingMessage: String {
        switch self {
        case .spendCap(.user, let spentCents, let capCents):
            return String(localized: "Daily spend cap reached (\(String(spentCents))¢/\(String(capCents))¢). Try again after it resets, or raise the cap in Settings.")
        case .spendCap(.global, let spentCents, let capCents):
            return String(localized: "The app-wide daily spend limit was reached (\(String(spentCents))¢/\(String(capCents))¢). This isn't specific to you — try again later.")
        case .providerFailure:
            return String(localized: "Couldn't reach the AI provider. Try again.")
        case .providerFailureBecause(.ollamaModelMissing(let model)):
            return String(localized: "Ollama doesn't have the model \(model). Pick one you have in Settings → AI Providers, or run: ollama pull \(model)")
        case .providerFailureBecause(.ollamaNotRunning):
            return String(localized: "Ollama isn't running on this computer. Start Ollama, or add an API key in Settings → AI Providers.")
        case .providerFailureBecause(.noProviderConfigured):
            return String(localized: "No AI provider is set up. Add one in Settings → AI Providers.")
        case .providerFailureBecause(.unauthorized(let provider)):
            let name = Self.providerNames[provider] ?? provider
            return String(localized: "\(name) rejected the API key. Check it in Settings → AI Providers.")
        case .providerFailureBecause(.rateLimited(let provider)):
            let name = Self.providerNames[provider] ?? provider
            return String(localized: "\(name) is busy or out of credit. Try again shortly.")
        case .providerFailureBecause(.creditExhausted):
            if PlusCopy.isPlusAccount.isOn { return PlusCopy.creditExhaustedMessage }
            return String(localized: "Whimbrel AI credit is used up. Add credit in Settings.")
        case .providerFailureBecause(.modelUnavailable(let provider, let model)):
            let name = Self.providerNames[provider] ?? provider
            return String(localized: "\(name) doesn't offer the model \(model) to your key. Choose another in Settings → AI Providers.")
        case .providerFailureBecause(.ollamaCutOff(let model)):
            return String(localized: "\(model) ran out of room before it finished. Choose another model in Settings → AI Providers.")
        case .providerFailureBecause(.googleDataWithheld(let provider)):
            let name = Self.providerNames[provider] ?? provider
            return String(localized: "Not sent to \(name): this meeting may hold Google Calendar text, which it isn't allowed to receive.")
        case .providerFailureBecause(.excludedClient):
            return Self.excludedClientMessage
        case .providerFailureBecause(.exclusionUnreadable):
            return Self.exclusionUnreadableMessage
        case .providerFailureBecause(.customServerUnreachable):
            return String(localized: "Whimbrel couldn't reach your custom server. Check that it is running, and its address in Settings → AI.")
        case .noTranscript:
            return String(localized: "There is no transcript for this meeting to ask about.")
        case .noText:
            return String(localized: "There is no text in this window to ask about.")
        case .localModelMissing:
            return String(localized: "Local-only mode is on, but no local model is installed. Install one in Settings → AI Providers.")
        case .searchNotRun:
            return String(localized: "That search could not be run.", comment: "Shown when Library's Ask was refused for a reason that is not a problem with the AI provider, for example a filter that could not be applied.")
        case let .budgetSpent(provider, spentCents, budgetCents):
            let name = Self.providerNames[provider] ?? provider
            return String(localized: "Your \(name) budget for this month is spent (\(AIProvidersSettingsPane.dollars(spentCents)) of \(AIProvidersSettingsPane.dollars(budgetCents))). Raise it in Settings → AI Providers.")
        }
    }

    /// Ask streams against one provider. When that provider's budget is spent, Ask answers
    /// through the governed chain instead (the next provider with budget left), and shows
    /// the message only when that also fails.
    func fallsBackToGovernedAsk(alreadyFellBack: Bool) -> Bool {
        if case .budgetSpent = self { return !alreadyFellBack }
        return false
    }

    /// Nothing was sent: the request involves a client excluded from hosted models, and only a model on this Mac
    /// may answer it. Shown once that local answer was tried (or there is no local model).
    static let excludedClientMessage = String(localized: "Not sent: only a local model on this Mac may answer this (it involves a client excluded from hosted models, or Local-only mode is on), and none could. Set one up in Settings → AI Providers.")
    /// Nothing was sent: which clients are excluded could not be read, so no hosted request goes until it can.
    static let exclusionUnreadableMessage = String(localized: "Not sent: Whimbrel couldn't read which clients are excluded from hosted models, so nothing goes to a hosted model until it can. Try again in a moment, or use a local model.")

    /// Either exclusion refusal: the gate held the request back and nothing was sent. Only `.excludedClient`
    /// is retried with local-only routing; `.exclusionUnreadable` holds every hosted request until the setting
    /// reads again.
    var isExclusionRefusal: Bool {
        switch self {
        case .providerFailureBecause(.excludedClient), .providerFailureBecause(.exclusionUnreadable): return true
        default: return false
        }
    }

    /// Whether the message's fix is in Settings → AI Providers, so the surface offers a way there.
    var opensAIProvidersSettings: Bool {
        switch self {
        case .budgetSpent, .localModelMissing, .providerFailureBecause(.ollamaModelMissing), .providerFailureBecause(.ollamaNotRunning),
             .providerFailureBecause(.noProviderConfigured), .providerFailureBecause(.unauthorized),
             .providerFailureBecause(.creditExhausted), .providerFailureBecause(.modelUnavailable),
             .providerFailureBecause(.excludedClient), .providerFailureBecause(.ollamaCutOff):
            return true
        default:
            return false
        }
    }

    /// Display names for core's paid provider ids (`RoutingSettings.Provider.displayName`).
    static let providerNames = [
        "anthropic": "Anthropic", "openai": "OpenAI", "google": "Google", "openrouter": "OpenRouter", "whimbrel": "Whimbrel AI",
        "custom": String(localized: "Custom server"), "custom_local": String(localized: "Custom server"),
    ]
}

/// A provider reached 80 or 100 percent of its monthly budget (`memory::provider_budget::BudgetNotice`).
struct CoreBudgetNotice: Decodable, Equatable {
    let provider: String
    let threshold: Int
    let spentCents: Int64
    let budgetCents: Int64
    /// UTC calendar month, "YYYY-MM".
    let month: String

    enum CodingKeys: String, CodingKey {
        case provider, threshold, month
        case spentCents = "spent_cents"
        case budgetCents = "budget_cents"
    }
}

/// The full envelope shape `whimbrel_llm_answer`/`whimbrel_llm_daily_digest`/
/// `whimbrel_llm_summarize_meeting` now return (LB0-5) — `data`'s type varies per
/// call site, so this is generic over it.
struct CoreLLMEnvelope<T: Decodable>: Decodable {
    let ok: Bool
    let data: T?
    let error: CoreLLMError?

    private static var log: Logger { Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge") }

    /// The envelope at `json` as a `Result`; an undecodable one is `.providerFailure`.
    static func result(_ json: UnsafeMutablePointer<CChar>) -> Result<T, CoreLLMError> {
        result(data: Data(String(cString: json).utf8))
    }

    /// The error kinds `CoreLLMError` has a meaning for. Any other kind is, for every call but the sourced Ask ones, a provider failure.
    static var recognizedErrorKinds: Set<String> { ["spend_cap", "no_transcript", "no_text", "local_model_missing", "budget_spent", "provider_failure"] }

    /// The same, for the sourced Ask calls only: an error envelope whose kind is not one `CoreLLMError` knows (`invalid_filter`, or a kind a
    /// later core adds) is `.searchNotRun`, not "Couldn't reach the AI provider". Everything else decodes exactly as `result` does.
    static func sourcedResult(_ json: UnsafeMutablePointer<CChar>) -> Result<T, CoreLLMError> {
        sourcedResult(data: Data(String(cString: json).utf8))
    }

    static func sourcedResult(data: Data) -> Result<T, CoreLLMError> {
        if let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any], object["ok"] as? Bool == false,
           let error = object["error"] as? [String: Any], let kind = error["kind"] as? String, !recognizedErrorKinds.contains(kind) {
            return .failure(.searchNotRun)
        }
        return result(data: data)
    }

    static func result(data: Data) -> Result<T, CoreLLMError> {
        guard let envelope = try? JSONDecoder().decode(CoreLLMEnvelope<T>.self, from: data) else {
            log.error("decodeLLMResult: failed to decode envelope JSON")
            return .failure(.providerFailure)
        }
        if envelope.ok, let value = envelope.data {
            return .success(value)
        }
        return .failure(envelope.error ?? .providerFailure)
    }
}

/// JSON shape matching core/transcribe's `TranscriptSegment` (FR-MTG-4). Timestamps are
/// centiseconds (10s of milliseconds), as whisper.cpp reports them.
/// Matches core's `transcribe::engine::Inputs`.
struct CoreEngineInputs: Encodable {
    let quality: TranscriptionQuality
    let customModel: Bool
    let speechAnalyzer: Bool
    let turboPresent: Bool
    let basePresent: Bool
    let detecting: Bool
    let turboSpeed: Double?

    enum CodingKeys: String, CodingKey {
        case quality
        case customModel = "custom_model"
        case speechAnalyzer = "speech_analyzer"
        case turboPresent = "turbo_present"
        case basePresent = "base_present"
        case detecting
        case turboSpeed = "turbo_speed"
    }
}

enum CoreEngine: String, Decodable {
    case speechAnalyzer = "speech_analyzer"
    case turbo, base, current
}

/// Matches core's `transcribe::engine::Choice`.
struct CoreEngineChoice: Decodable {
    let batch: CoreEngine
    let live: CoreEngine
    let offerTurbo: Bool

    static let current = CoreEngineChoice(batch: .current, live: .current, offerTurbo: false)

    enum CodingKeys: String, CodingKey {
        case batch, live
        case offerTurbo = "offer_turbo"
    }
}

/// Matches core's `api::import::ImportOutcome`.
struct CoreImportOutcome: Decodable, Equatable {
    let meetingIds: [Int64]
    let notes: Int
    let skipped: Int
    let overlapping: Int
    let failed: [String]

    enum CodingKeys: String, CodingKey {
        case meetingIds = "meeting_ids"
        case notes, skipped, overlapping, failed
    }
}

struct CoreTranscriptSegment: Codable {
    let startCs: Int64
    let endCs: Int64
    let text: String

    enum CodingKeys: String, CodingKey {
        case startCs = "start_cs"
        case endCs = "end_cs"
        case text
    }
}

/// JSON shape matching core/diarize's `SpeakerSegment`.
struct CoreSpeakerSegment: Codable {
    let startCs: Int64
    let endCs: Int64
    let speakerId: Int

    enum CodingKeys: String, CodingKey {
        case startCs = "start_cs"
        case endCs = "end_cs"
        case speakerId = "speaker_id"
    }
}

/// One diarized speaker's voice (core/diarize's `SpeakerVoice`); sent back as-is to name speakers.
struct CoreVoice: Codable, Equatable {
    let speakerId: Int
    let embedding: [Float]
    let speechCs: Int64

    enum CodingKeys: String, CodingKey {
        case speakerId = "speaker_id"
        case embedding
        case speechCs = "speech_cs"
    }
}

/// `whimbrel_diarize_wav_voices`: the segments plus one voice per speaker.
struct CoreDiarization: Decodable {
    let segments: [CoreSpeakerSegment]
    let voices: [CoreVoice]
}

/// A calendar invitee (core `speaker_names::Attendee`).
struct CoreAttendee: Codable, Equatable {
    let name: String
    let email: String?
}

/// The summary as the meeting page shows it, for `whimbrel_recap_render`.
struct CoreRecapSummary: Encodable, Equatable {
    var title: String
    var tldr: String
    var decisions: [String]
    var actionItems: [String]
    var openQuestions: [String]

    enum CodingKeys: String, CodingKey {
        case title, tldr, decisions
        case actionItems = "action_items"
        case openQuestions = "open_questions"
    }
}

/// The app's translated headings and footer for `whimbrel_recap_render`.
struct CoreRecapLabels: Encodable, Equatable {
    let decisions: String
    let actionItems: String
    let openQuestions: String
    let footer: String

    enum CodingKeys: String, CodingKey {
        case decisions, footer
        case actionItems = "action_items"
        case openQuestions = "open_questions"
    }

    static var localized: CoreRecapLabels {
        CoreRecapLabels(
            decisions: String(localized: "Decisions"),
            actionItems: String(localized: "Action items"),
            openQuestions: String(localized: "Open questions"),
            footer: String(localized: "Sent with Whimbrel")
        )
    }
}

/// `whimbrel_recap_mailto`'s draft. When `bodyInUrl` is false the body goes on the clipboard.
struct CoreMailtoDraft: Decodable, Equatable {
    let url: String
    let bodyInUrl: Bool

    enum CodingKeys: String, CodingKey {
        case url
        case bodyInUrl = "body_in_url"
    }
}

/// The stored row of a thumbs answer; only its id is read (the rest stays in the core).
struct CoreSummaryFeedbackRow: Decodable, Equatable { let id: Int64 }

/// The text of the optional email about a thumbs answer: the rating, model, provider, prompt version, meeting
/// length and language, and no meeting content. The person reads it and sends it themselves.
struct CoreSummaryFeedbackEmail: Decodable, Equatable {
    let subject: String
    let body: String
}

/// The meeting's last recap send.
struct CoreRecapSent: Decodable, Equatable {
    let sentUnixMs: Int64
    let recipientCount: Int

    enum CodingKeys: String, CodingKey {
        case sentUnixMs = "sent_unix_ms"
        case recipientCount = "recipient_count"
    }
}

/// A meeting's speaker and who it was assigned to; `status` is "confirmed", "guess" or nil.
struct CoreMeetingSpeaker: Decodable, Equatable {
    let speakerId: Int
    let personKey: String?
    let name: String?
    let status: String?

    enum CodingKeys: String, CodingKey {
        case speakerId = "speaker_id"
        case personKey = "person_key"
        case name, status
    }
}

/// A transcript label as shown: "Speaker N" becomes its assigned name; `guess` when unconfirmed.
/// `personKey` is the named person's, so confirming a guess confirms that person.
struct CoreDisplayLabel: Decodable, Equatable {
    let label: String
    let guess: Bool
    var personKey: String? = nil

    enum CodingKeys: String, CodingKey {
        case label, guess
        case personKey = "person_key"
    }
}

/// A person with a remembered voice.
struct CoreVoicePerson: Decodable, Equatable {
    let personKey: String
    let name: String
    let confirmedCount: Int64

    enum CodingKeys: String, CodingKey {
        case personKey = "person_key"
        case name
        case confirmedCount = "confirmed_count"
    }
}

/// JSON shape matching core/diarize's `LabeledSegment`. `speakerId` is nil when no
/// diarization speaker segment overlapped this transcript segment's midpoint — callers
/// treat that as "keep the pre-diarization label," not an error.
struct CoreLabeledSegment: Codable {
    let startCs: Int64
    let endCs: Int64
    let text: String
    let speakerId: Int?

    enum CodingKeys: String, CodingKey {
        case startCs = "start_cs"
        case endCs = "end_cs"
        case text
        case speakerId = "speaker_id"
    }
}

/// One speaker's contiguous turn in a transcript, derived by
/// `CoreMemoryStore.parseTranscriptTurns` from the flat `"[HH:mm:ss] Speaker: text"`
/// transcript string for display only. The flat string stays the source of truth
/// `regenerate()` sends to the LLM. JSON shape matches
/// core/transcribe's `postprocess::Turn`.
struct TranscriptTurn: Codable, Equatable {
    let speaker: String
    let timestamp: String
    let text: String
}

/// JSON shape of `whimbrel_transcript_postprocess`'s result.
private struct CoreTranscriptPostprocessResult: Decodable {
    let lines: [TranscriptionService.Line]
    let micLinesKept: Int

    enum CodingKeys: String, CodingKey {
        case lines
        case micLinesKept = "mic_lines_kept"
    }
}

/// JSON shape matching core/memory's `MeetingTrigger` (FR-MTG-1/2).
enum CoreMeetingTrigger: String, Codable {
    case calendar
    case detected
    case manual
    case away
}

/// JSON shape matching core/memory's `AwayOutcome`: how an Away Mode meeting went.
enum AwayOutcome: String, Codable {
    case attended
    /// Older builds only: stayed although the chat notice wasn't posted. Read for saved meetings, no longer written.
    case chatNotPosted = "chat_not_posted"
    case removed
    case waitingRoom = "waiting_room"
    case passcodeRequired = "passcode_required"
    case signInRequired = "sign_in_required"
    case notMuted = "not_muted"
    case cameraOn = "camera_on"
    case micNotMuted = "mic_not_muted"
    case screenLocked = "screen_locked"
    case appFailed = "app_failed"
    case missedOverlap = "missed_overlap"
    /// Left because the user joined on another device; the recording was kept.
    case userJoinedElsewhere = "user_joined_elsewhere"
    /// Couldn't get in: the Accessibility permission was off, so nothing opened.
    case accessibilityNeeded = "accessibility_needed"
    /// Left early: the meeting audio couldn't be recorded. Away records no microphone to fall back to.
    case audioFailed = "audio_failed"
    /// Left: the recording notice couldn't be posted in the chat. The recording was deleted before any transcript.
    case chatNotPostedLeft = "chat_not_posted_left"
    /// Left early: the recording stopped before the meeting ended. What was recorded is kept (#1324).
    case recordingEndedEarly = "recording_ended_early"
}

/// JSON shape matching core/memory's `MeetingStatus`.
enum CoreMeetingStatus: String, Codable {
    case scheduled
    case recording
    case completed
    case cancelled
}

/// Mirrors core/memory's `MeetingPart`: one recording session of a (possibly continued) meeting.
struct CoreMeetingPart: Decodable, Equatable {
    let partIndex: Int64
    let startUnixMs: Int64
    let endUnixMs: Int64?
    let audioPath: String?
    let transcriptPath: String?
    let transcribed: Bool

    enum CodingKeys: String, CodingKey {
        case partIndex = "part_index"
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case audioPath = "audio_path"
        case transcriptPath = "transcript_path"
        case transcribed
    }
}

/// core's `TrimResult`: the parts a trim removed, the part it cut (with how much of it is
/// kept), and the removed snapshots' files, which the caller deletes.
struct CoreTrimResult: Decodable {
    let removedParts: [Int64]
    let spanningPart: (partIndex: Int64, keepMs: Int64)?
    let removedSnapshotPaths: [String]

    enum CodingKeys: String, CodingKey {
        case removedParts = "removed_parts"
        case spanningPart = "spanning_part"
        case removedSnapshotPaths = "removed_snapshot_paths"
    }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        removedParts = try c.decode([Int64].self, forKey: .removedParts)
        removedSnapshotPaths = try c.decode([String].self, forKey: .removedSnapshotPaths)
        // `[part_index, keep_ms]` or null.
        let pair = try c.decodeIfPresent([Int64].self, forKey: .spanningPart)
        spanningPart = pair.flatMap { $0.count == 2 ? ($0[0], $0[1]) : nil }
    }
}

/// Mirrors core/api's `media_retention::MediaStep`.
enum CoreMediaStep: String, Codable, Equatable {
    case moveAudio = "move_audio"
    case moveSnapshots = "move_snapshots"
    case compress
    case deleteAudio = "delete_audio"
    case shrinkImages = "shrink_images"
}

/// Mirrors core/api's `media_retention::MeetingWork`.
struct CoreMeetingWork: Codable, Equatable {
    let meetingId: Int64
    let steps: [CoreMediaStep]
    let audioPaths: [String]
    let shrinkSnapshotIds: [Int64]

    enum CodingKeys: String, CodingKey {
        case meetingId = "meeting_id"
        case steps
        case audioPaths = "audio_paths"
        case shrinkSnapshotIds = "shrink_snapshot_ids"
    }
}

/// Mirrors `whimbrel_store_space_json`.
struct CoreDbSpace: Codable, Equatable {
    let fileBytes: Int64
    let freeBytes: Int64

    enum CodingKeys: String, CodingKey {
        case fileBytes = "file_bytes"
        case freeBytes = "free_bytes"
    }
}

/// Mirrors `whimbrel_store_compact`. `reason` is "ran", "not_worth_it" or "not_enough_disk".
struct CoreCompactResult: Codable, Equatable {
    let ran: Bool
    let reason: String
    let needBytes: Int64?
    let fileBytesBefore: Int64
    let fileBytesAfter: Int64
    /// Another connection's read kept the freed space in the WAL; it returns at a later checkpoint.
    var spacePending: Bool? = nil

    enum CodingKeys: String, CodingKey {
        case ran, reason
        case needBytes = "need_bytes"
        case spacePending = "space_pending"
        case fileBytesBefore = "file_bytes_before"
        case fileBytesAfter = "file_bytes_after"
    }
}

/// Mirrors core/api's `media_retention::MediaUsage`.
struct CoreMediaUsage: Codable, Equatable {
    let audioFullBytes: Int64
    let audioCompressedBytes: Int64
    let imageBytes: Int64
    /// What deleting audio would free now (at the preview age while deletion is off).
    var audioDeletableBytes: Int64 = 0

    enum CodingKeys: String, CodingKey {
        case audioFullBytes = "audio_full_bytes"
        case audioCompressedBytes = "audio_compressed_bytes"
        case imageBytes = "image_bytes"
        case audioDeletableBytes = "audio_deletable_bytes"
    }
}

/// Mirrors core/api's `media_retention::MediaPlan`.
struct CoreMediaPlan: Codable, Equatable {
    let work: [CoreMeetingWork]
    let disconnectedMeetings: Int
    let usage: CoreMediaUsage

    enum CodingKeys: String, CodingKey {
        case work
        case disconnectedMeetings = "disconnected_meetings"
        case usage
    }
}

/// Mirrors core/memory's `SplitResult`.
struct CoreSplitResult: Decodable, Equatable {
    let newMeetingId: Int64
    /// Snapshot files now owned by the new meeting; the caller moves them on disk and then
    /// calls `setMeetingSnapshotPaths`.
    let movedSnapshotPaths: [String]

    enum CodingKeys: String, CodingKey {
        case newMeetingId = "new_meeting_id"
        case movedSnapshotPaths = "moved_snapshot_paths"
    }
}

/// JSON shape sent to `whimbrel_memory_insert_meeting`, matching core/memory's `NewMeeting`.
struct CoreNewMeeting: Encodable {
    let deviceId: String
    let startUnixMs: Int64
    let endUnixMs: Int64?
    let title: String
    let attendees: [String]
    let trigger: CoreMeetingTrigger
    let audioPath: String?
    let status: CoreMeetingStatus

    enum CodingKeys: String, CodingKey {
        case deviceId = "device_id"
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case title, attendees, trigger
        case audioPath = "audio_path"
        case status
    }
}

/// Mirrors core/memory's `MeetingSnapshot`: one slide image saved from a meeting.
/// A slide-OCR search hit (`memory::MeetingSnapshotHit`); `id` is the items row id.
struct CoreMeetingSnapshotHit: Codable, Identifiable, Equatable {
    let id: Int64
    let meetingId: Int64
    let meetingTitle: String
    let text: String
    let filePath: String

    enum CodingKeys: String, CodingKey {
        case id
        case meetingId = "meeting_id"
        case meetingTitle = "meeting_title"
        case text
        case filePath = "file_path"
    }
}

struct CoreMeetingSnapshot: Codable, Identifiable, Equatable {
    let id: Int64
    let meetingId: Int64
    let capturedUnixMs: Int64
    let filePath: String
    let width: Int
    let height: Int
    let ocrText: String

    enum CodingKeys: String, CodingKey {
        case id
        case meetingId = "meeting_id"
        case capturedUnixMs = "captured_unix_ms"
        case filePath = "file_path"
        case width, height
        case ocrText = "ocr_text"
    }
}

/// JSON shape matching core/memory's `Meeting` (FR-MTG-1/2/5). `Identifiable` (via the
/// existing `id`) so Timeline's meeting detail view can be presented with
/// `.sheet(item:)`.
/// Another recording of the same call as the meeting it's listed under.
struct CoreMeetingCopy: Codable, Identifiable, Equatable {
    let id: Int64
    let deviceId: String
    let title: String

    enum CodingKeys: String, CodingKey {
        case id
        case deviceId = "device_id"
        case title
    }
}

struct CoreMeeting: Codable, Identifiable {
    let id: Int64
    let deviceId: String
    let startUnixMs: Int64
    let endUnixMs: Int64?
    let title: String
    let attendees: [String]
    let trigger: CoreMeetingTrigger
    let audioPath: String?
    let status: CoreMeetingStatus
    let transcriptPath: String?
    let notes: String?
    let summaryTldr: String?
    let summaryDecisions: [String]
    let summaryActionItems: [String]
    let summaryOpenQuestions: [String]
    let summaryProvider: String?
    let summaryModel: String?
    let estimatedSpeakerCount: Int64?
    /// Other recordings of the same call; only set by `recentMeetingsGrouped`.
    var alsoRecorded: [CoreMeetingCopy]? = nil
    /// Away Mode outcome; nil on a non-away meeting, and on an away one that was attended.
    var awayOutcome: AwayOutcome? = nil
    var awayOutcomeAtUnixMs: Int64? = nil
    /// "Keep media": exempt from the retention compress/shrink/delete steps. Stored
    /// optional so a payload without the key decodes (as false) instead of failing.
    var keepMediaStored: Bool? = nil
    var keepMedia: Bool { keepMediaStored ?? false }

    /// This device's own recording of the call: the meeting itself, or its copy in
    /// `alsoRecorded` when the lead is a peer's. nil when this device has none.
    func ownCopyId(deviceId: String) -> Int64? {
        if self.deviceId == deviceId { return id }
        return alsoRecorded?.first { $0.deviceId == deviceId }?.id
    }
    /// When Whimbrel was removed from the call (`.removed` only).
    var awayOutcomeAt: Date? {
        awayOutcomeAtUnixMs.map { Date(timeIntervalSince1970: TimeInterval($0) / 1000) }
    }

    enum CodingKeys: String, CodingKey {
        case id
        case deviceId = "device_id"
        case startUnixMs = "start_unix_ms"
        case endUnixMs = "end_unix_ms"
        case title, attendees, trigger
        case alsoRecorded = "also_recorded"
        case audioPath = "audio_path"
        case status
        case transcriptPath = "transcript_path"
        case notes
        case summaryTldr = "summary_tldr"
        case summaryDecisions = "summary_decisions"
        case summaryActionItems = "summary_action_items"
        case summaryOpenQuestions = "summary_open_questions"
        case summaryProvider = "summary_provider"
        case summaryModel = "summary_model"
        case estimatedSpeakerCount = "estimated_speaker_count"
        case awayOutcome = "away_outcome"
        case awayOutcomeAtUnixMs = "away_outcome_at_unix_ms"
        case keepMediaStored = "keep_media"
    }
}

/// JSON shape matching core/memory's `MeetingNoteDraft`.
struct CoreMeetingNoteDraft: Codable {
    let meetingId: Int64
    let summaryEdited: String?
    let decisionsEdited: [String]?
    let openQuestionsEdited: [String]?
    let personalNotes: String?
    let lastEditedUnixMs: Int64
    let lastRegeneratedSeenUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case meetingId = "meeting_id"
        case summaryEdited = "summary_edited"
        case decisionsEdited = "decisions_edited"
        case openQuestionsEdited = "open_questions_edited"
        case personalNotes = "personal_notes"
        case lastEditedUnixMs = "last_edited_unix_ms"
        case lastRegeneratedSeenUnixMs = "last_regenerated_seen_unix_ms"
    }
}

/// JSON shape matching core/memory's `MeetingActionItem`.
struct CoreMeetingActionItem: Codable, Identifiable, Equatable {
    let id: Int64
    let meetingId: Int64
    let text: String
    let completed: Bool
    let orderIndex: Int64
    let source: String
    let createdUnixMs: Int64
    let updatedUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case id
        case meetingId = "meeting_id"
        case text, completed
        case orderIndex = "order_index"
        case source
        case createdUnixMs = "created_unix_ms"
        case updatedUnixMs = "updated_unix_ms"
    }
}

/// JSON shape matching core/memory's `DeletedMeetingFiles`; round-trips to JSON so it can be
/// handed back to `CoreMemoryStore.deleteAllMeetingFiles`.
struct CoreOutboxBacklog: Decodable, Equatable {
    let pending: Int64
    let oldestUnixMs: Int64?

    var oldest: Date? { oldestUnixMs.map { Date(timeIntervalSince1970: Double($0) / 1000) } }

    enum CodingKeys: String, CodingKey {
        case pending
        case oldestUnixMs = "oldest_unix_ms"
    }
}

struct CoreDeletedMeetingFiles: Codable, Equatable {
    let audioPath: String?
    let transcriptPath: String?
    /// Nil when the meeting kept its snapshots or another meeting still has snapshots in the folder.
    let snapshotsDir: String?
    /// Every part's audio / transcript path (a continued meeting has several).
    let audioPaths: [String]
    let transcriptPaths: [String]

    enum CodingKeys: String, CodingKey {
        case audioPath = "audio_path"
        case transcriptPath = "transcript_path"
        case snapshotsDir = "snapshots_dir"
        case audioPaths = "audio_paths"
        case transcriptPaths = "transcript_paths"
    }
}

/// JSON shape matching core/memory's `RetentionResult` (FR-MEM-4).
struct CoreRetentionResult: Codable {
    let captureItemsDeleted: Int
    let meetingsDeleted: Int
    let deletedMeetingFiles: [CoreDeletedMeetingFiles]
    let conversationsDeleted: Int
    /// Not run: a client delete was in progress. Nothing was deleted; the next run sweeps. Never from core.
    var skippedForClientDelete = false

    enum CodingKeys: String, CodingKey {
        case captureItemsDeleted = "capture_items_deleted"
        case meetingsDeleted = "meetings_deleted"
        case deletedMeetingFiles = "deleted_meeting_files"
        case conversationsDeleted = "conversations_deleted"
    }
}

/// JSON shape of `whimbrel_retention_scan_orphans`'s result: full paths of the orphaned
/// recording files and their summed on-disk size.
struct CoreOrphanScan: Codable {
    let orphaned: [String]
    let totalBytes: Int64

    enum CodingKeys: String, CodingKey {
        case orphaned
        case totalBytes = "total_bytes"
    }
}

/// JSON shape of `whimbrel_models_download_poll`'s result (core/api::models).
struct CoreModelDownloadProgress: Decodable {
    let fraction: Double
    let status: String
    let done: Bool
    let cancelled: Bool
    let error: String?
}

/// JSON shape of `whimbrel_update_check_manifest`'s result (core/api::update).
struct CoreUpdateManifestCheck: Decodable {
    let manifest: UpdateChecker.VersionManifest
    let newer: Bool
}

/// One built-in Ask starter prompt (core/api::prompts), surfaced as a chip in Ask mode.
struct LibraryPrompt: Identifiable, Decodable, Equatable {
    let id: String
    let title: String
    let query: String
}

/// JSON shape matching `whimbrel_llm_summarize_meeting`'s return value and
/// `core/llm::MeetingSummary` (FR-MTG-5).
struct CoreMeetingSummary: Codable {
    let tldr: String
    let decisions: [String]
    let actionItems: [String]
    let openQuestions: [String]
    let provider: String?
    let model: String?
    /// Set when the summary was meant for Whimbrel AI and another model wrote it.
    var fallback: CoreSummaryFallback? = nil

    enum CodingKeys: String, CodingKey {
        case tldr
        case decisions
        case actionItems = "action_items"
        case openQuestions = "open_questions"
        case provider
        case model
        case fallback
    }
}

/// core's `api::summary::SummaryFallback`: a summary meant for `preferred` ("whimbrel") that
/// `used` wrote with `model`, and a content-free `reason` code (`not_signed_in`,
/// `no_device_key`, `unauthorized`, `budget`, `credit_exhausted`, `timeout`, `network`,
/// `rate_limited`, `model_unavailable`, `unavailable`, ...).
struct CoreSummaryFallback: Codable, Equatable {
    let preferred: String
    let used: String
    let model: String
    let reason: String
    var httpStatus: Int? = nil

    enum CodingKeys: String, CodingKey {
        case preferred, used, model, reason
        case httpStatus = "http_status"
    }
}

/// The words and the one action of the line under a summary that Whimbrel AI was meant to
/// write. Pure, so the wording is testable.
enum SummaryFallbackNotice {
    enum Action: Equatable {
        case resummarize
        /// The reason is fixed by signing in, so the button leads to sign-in.
        case signIn
    }

    /// What a core reason code means to the user: reasons that read the same share one sentence.
    private enum Cause {
        case signedOut, credit, model, localOnly, unavailable

        init(reason: String) {
            switch reason {
            case "not_signed_in", "no_device_key", "unauthorized": self = .signedOut
            case "budget", "credit_exhausted": self = .credit
            case "model_unavailable": self = .model
            case "local_only": self = .localOnly
            default: self = .unavailable
            }
        }
    }

    /// "Summarized on this Mac with gemma4:12b because you were not signed in to Whimbrel."
    /// One whole sentence per cause (never composed from pieces), so each translates as a unit.
    static func line(for fallback: CoreSummaryFallback) -> String {
        let model = fallback.model
        if fallback.used == "ollama" || fallback.used == "local" || fallback.used == "custom_local" {
            switch Cause(reason: fallback.reason) {
            case .signedOut: return String(localized: "Summarized on this Mac with \(model) because you were not signed in to Whimbrel.")
            case .credit: return String(localized: "Summarized on this Mac with \(model) because your Whimbrel AI credit or budget ran out.")
            case .model: return String(localized: "Summarized on this Mac with \(model) because Whimbrel does not offer the chosen model.")
            case .localOnly, .unavailable: return String(localized: "Summarized on this Mac with \(model) because Whimbrel was not available.")
            }
        }
        switch Cause(reason: fallback.reason) {
        case .signedOut: return String(localized: "Summarized with \(model) because you were not signed in to Whimbrel.")
        case .credit: return String(localized: "Summarized with \(model) because your Whimbrel AI credit or budget ran out.")
        case .model: return String(localized: "Summarized with \(model) because Whimbrel does not offer the chosen model.")
        case .localOnly, .unavailable: return String(localized: "Summarized with \(model) because Whimbrel was not available.")
        }
    }

    /// Decided by whether this Mac is signed in now, not by the stored reason: after signing in
    /// (the usual fix for "not signed in") the button must offer the re-summary.
    static func action(signedIn: Bool) -> Action {
        signedIn ? .resummarize : .signIn
    }

    /// What a failed "Re-summarize with Whimbrel" says.
    static func failureMessage(reason: String) -> String {
        switch Cause(reason: reason) {
        case .signedOut: return String(localized: "Couldn't re-summarize because you are not signed in to Whimbrel.")
        case .credit: return String(localized: "Couldn't re-summarize because your Whimbrel AI credit or budget ran out.")
        case .model: return String(localized: "Couldn't re-summarize because Whimbrel does not offer the chosen model.")
        case .localOnly: return String(localized: "Couldn't re-summarize because local-only mode is on.")
        case .unavailable: return String(localized: "Couldn't re-summarize because Whimbrel was not available.")
        }
    }
}

/// Thin Swift wrapper over core/ffi's C-ABI (NFR-PRT-1). Not thread-safe — the owner
/// must serialize access to a given instance, matching the FFI's own contract.
final class CoreMemoryStore {
    /// FR-MTG-5: every background FFI call into ANY `CoreMemoryStore` instance must
    /// serialize through this single queue rather than the generic concurrent
    /// `DispatchQueue.global` — the class's own contract above requires serialized
    /// access, and using the generic global queue independently at each call site does
    /// NOT provide that: two calls from two different call sites (e.g. the at-a-glance
    /// panel's digest generation and a background meeting-summarize pipeline) could
    /// otherwise run truly concurrently on different threads against the same handle.
    static let accessQueue = DispatchQueue(label: "com.mpointer.kestrel.corestore-access", qos: .userInitiated)
    private static let log = Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge")
    /// Runs after each governed AI call returns (on the caller's thread); AppState uses it to
    /// post budget notices. Nil in tests. `nonisolated(unsafe)`: set once on the main thread at
    /// launch, before any governed call can run, and only read after that.
    nonisolated(unsafe) static var afterGovernedCall: (() -> Void)?
    /// Runs after a write that content sync should send (a meeting, its notes, transcript rows, calendar
    /// items, an ingest), on the caller's thread. `ContentSyncCoordinator` uses it to start a round a few
    /// seconds later instead of waiting for the next minute. Set once on the main thread at launch.
    nonisolated(unsafe) static var afterLocalWrite: (() -> Void)?

    /// The connection. Read it only through `handle`, which checks the queue in debug builds.
    private let rawHandle: OpaquePointer

    /// The serial queue this connection belongs to, once `bindOwner(_:)` has run: `accessQueue`
    /// for `AppState.coreStore`, `slowLaneQueue`, `backgroundQueue` or `backgroundModelQueue` for
    /// the other three. Nil for a store nobody bound (tests, short-lived connections), which
    /// skips the check. Set once at launch, before the store is shared.
    private(set) var ownerQueue: DispatchQueue?

    /// Records the queue every later call must run on. In debug builds a call from anywhere
    /// else stops at `dispatchPrecondition`, at the call site, instead of a rusqlite
    /// "already borrowed" panic that aborts the app later (#1185, #1187). Release builds
    /// only store the queue.
    func bindOwner(_ queue: DispatchQueue) {
        ownerQueue = queue
    }

    /// The connection for an FFI call. Every method reads the handle through here, so this
    /// is the one place the owning-queue rule is checked.
    private var handle: OpaquePointer {
        #if DEBUG
        if let ownerQueue {
            dispatchPrecondition(condition: .onQueue(ownerQueue))
        }
        #endif
        return rawHandle
    }

    /// The database key this store was opened with (`openKeyed`), nil for a plain store.
    /// The slow lane opens with it too.
    let dbKey: Data?

    /// The key of the encrypted main store, for the per-call opens (skin calls) and the MCP
    /// server's stdin. Nil while the store is plain. `nonisolated(unsafe)`: set once on the
    /// main thread at launch by whoever opens the main store keyed (launch wiring), before
    /// any call that reads it, and only read after that.
    nonisolated(unsafe) static var databaseKey: Data?

    /// Adopts a handle `whimbrel_memory_open_keyed` returned.
    init(adopting handle: OpaquePointer, dbKey: Data?) {
        self.rawHandle = handle
        self.dbKey = dbKey
    }

    init?(path: URL, modelsDir: URL?) {
        dbKey = nil
        let handle: OpaquePointer? = path.path.withCString { pathC in
            if let modelsDir {
                return modelsDir.path.withCString { modelsDirC in
                    whimbrel_memory_open(pathC, modelsDirC)
                }
            } else {
                return whimbrel_memory_open(pathC, nil)
            }
        }
        guard let handle else {
            return nil
        }
        self.rawHandle = handle
    }

    /// The slow lane (docs/adr/0001, M3.3 Decision 2): calls that hold a store across an
    /// LLM request run here, on `AppState.slowStore`, so `accessQueue` and every UI read
    /// never wait behind a model.
    static let slowLaneQueue = DispatchQueue(label: "com.mpointer.kestrel.corestore-slow", qos: .utility)

    /// The background lane: long maintenance (content sync rounds, screen-text ingest, the
    /// episode and job batches, retention) runs here, on `AppState.backgroundStore`, so the
    /// screens that use `accessQueue` never wait behind it. Never hold this connection across
    /// an LLM request (that is the slow lane's job); a step here is bounded work or a sync round.
    /// Lock order: slow lane, then background, then access queue (`StorageCompaction`).
    static let backgroundQueue = DispatchQueue(label: "com.mpointer.kestrel.corestore-background", qos: .utility)

    /// The background model lane: background jobs that call a model (thread and episode summaries,
    /// topic steps and naming, routines, profile suggestions, titles) run here, on
    /// `AppState.backgroundModelStore`, so a question the user types never queues behind them on
    /// `slowLaneQueue`. A job here also waits for `UserModelGate` before it starts a request.
    /// Lock order: slow lane, then this, then background, then access queue (`StorageCompaction`).
    static let backgroundModelQueue = DispatchQueue(label: "com.mpointer.kestrel.corestore-background-model", qos: .utility)

    /// How long a statement on a screen, slow-lane or background connection waits for another
    /// connection's write lock. The default is 5 s; with four connections a user write (starting
    /// a recording above all) must wait out a background write rather than fail.
    static let busyTimeoutMs: UInt64 = 30_000

    /// Raises this connection's busy timeout (`busyTimeoutMs`). Call on its own queue, or at launch
    /// before anything else uses it.
    @discardableResult
    func setBusyTimeout(ms: UInt64 = CoreMemoryStore.busyTimeoutMs) -> Bool {
        whimbrel_memory_set_busy_timeout(handle, ms)
    }

    /// `text` with credentials replaced (core `memory::redact`); unchanged on failure.
    static func redactSecrets(_ text: String) -> String {
        guard let out = text.withCString({ whimbrel_redact_secrets($0) }) else { return text }
        defer { whimbrel_core_free_string(out) }
        return String(cString: out)
    }

    /// A second connection to `path` sharing `primary`'s embedder (and its database key),
    /// for `slowLaneQueue`. Must be called on `accessQueue`, since it reads `primary`.
    init?(secondaryTo primary: CoreMemoryStore, path: URL) {
        let opened = path.path.withCString { p in
            Self.withKeyBytes(primary.dbKey) { k, n in whimbrel_memory_open_secondary(primary.handle, p, k, n) }
        }
        guard let handle = opened else {
            return nil
        }
        self.rawHandle = handle
        dbKey = primary.dbKey
    }

    /// Runs `body` with `key`'s bytes as the C ABI's nullable `(const uint8_t *, size_t)`.
    static func withKeyBytes<R>(_ key: Data?, _ body: (UnsafePointer<UInt8>?, Int) -> R) -> R {
        guard let key else { return body(nil, 0) }
        return key.withUnsafeBytes { raw in body(raw.bindMemory(to: UInt8.self).baseAddress, raw.count) }
    }

    deinit {
        // Not `handle`: the last reference can go on any thread.
        whimbrel_memory_close(rawHandle)
    }

    /// Whether this library needs a new device identity (#1510, core `library_identity`). Call on `accessQueue`.
    func libraryIdentity(recorded: String?, deviceId: String, restoreUnsettled: Bool) -> LibraryCheck? {
        let out = deviceId.withCString { d in
            if let recorded {
                return recorded.withCString { whimbrel_sync_library_identity(handle, $0, d, restoreUnsettled) }
            }
            return whimbrel_sync_library_identity(handle, nil, d, restoreUnsettled)
        }
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(LibraryCheck.self, from: Data(String(cString: out).utf8))
    }

    /// The library `kv` the backup scheduler keeps. Keys start with `backup:`; core refuses any other. Call on
    /// `accessQueue`.
    func backupKVGet(_ key: String) -> String? {
        key.withCString { LiveBackupEngine.kvValue(whimbrel_backup_kv_get(handle, $0)) }
    }

    /// The rebuild progress of a restored library. Call on `accessQueue`.
    func restoreIndexingProgress() -> RestoreIndexingProgress? {
        guard let out = whimbrel_backup_restore_state(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return RestoreIndexingProgress.decode(String(cString: out))
    }

    /// A backup restored over this Mac's own library, then kept: core puts the id the library had before the restore on
    /// the list of ids this Mac sends for, so edits to meetings recorded before the restore reach the other devices.
    /// Core lists nothing unless `root`'s marker says a kept restore over this Mac's own library, and never after a
    /// Start fresh. True when the id was added now, nil when core gave no answer. Call on `accessQueue`.
    func listKeptFormerDevice(root: URL) -> Bool? {
        guard let out = root.path.withCString({ whimbrel_backup_list_kept_former_device(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return DeviceStanding.listed(String(cString: out))
    }

    /// What this library knows about the computer `deviceId`. Nil when core gave no answer. Call on `accessQueue`.
    func deviceStanding(_ deviceId: String) -> DeviceStanding? {
        guard let out = deviceId.withCString({ whimbrel_backup_device_standing(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return DeviceStanding.decode(String(cString: out))
    }

    /// Sets a `backup:` key, or deletes it for nil. False when core refused or the write failed.
    @discardableResult
    func backupKVSet(_ key: String, _ value: String?) -> Bool {
        key.withCString { k in
            if let value { return value.withCString { LiveBackupEngine.kvOK(whimbrel_backup_kv_set(handle, k, $0)) } }
            return LiveBackupEngine.kvOK(whimbrel_backup_kv_set(handle, k, nil))
        }
    }

    /// "Check encryption speed" (core `api::speed_check::run_with`), local only: the JSON
    /// `{"ok":true,"report":{...}}` (timings and hardware class only) or
    /// `{"ok":false,"error":"..."}`. `openMs`: the main store's open time at launch
    /// (`LaunchOpened.openMs`). Blocking for seconds: call on `accessQueue`. `progress` (0...1)
    /// runs on that thread.
    func speedCheck(openMs: UInt64?, physicalMemory: UInt64?, progress: ((Float) -> Void)?) -> String? {
        final class Box { let f: (Float) -> Void; init(_ f: @escaping (Float) -> Void) { self.f = f } }
        let box = progress.map(Box.init)
        let ctx = box.map { Unmanaged.passUnretained($0).toOpaque() }
        let cb: whimbrel_speed_progress_fn = { ctx, fraction in
            guard let ctx else { return }
            Unmanaged<Box>.fromOpaque(ctx).takeUnretainedValue().f(fraction)
        }
        let out = withExtendedLifetime(box) {
            whimbrel_speed_check_run(handle, openMs.map { Int64(clamping: $0) } ?? -1, physicalMemory ?? 0,
                                     box == nil ? nil : cb, ctx)
        }
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        return String(cString: out)
    }

    /// docs/adr/0001 slice 2: registers this device's own sync id so meeting and
    /// transcript writes enqueue outbox rows for rows this device authored. Called once
    /// from `AppState.init`, before any other store work is queued.
    @discardableResult
    func setDeviceId(_ deviceId: String) -> Bool {
        deviceId.withCString { whimbrel_memory_set_device_id(handle, $0) }
    }

    /// Re-embeds up to `maxRows` pre-existing rows (Task 2's `Store::reindex_batch`).
    /// Returns the count actually processed (0 = fully caught up), or -1 on error.
    func reindexBatch(maxRows: Int) -> Int64 {
        Self.jobTick(idle: 0) { whimbrel_memory_reindex_batch(handle, UInt64(maxRows)) }
    }

    /// Runs up to `maxJobs` pending jobs (see `Store::run_jobs_batch`). Returns the
    /// count actually processed (0 = nothing eligible), or -1 on error.
    func runJobsBatch(maxJobs: Int) -> Int64 {
        Self.jobTick(idle: 0) { whimbrel_memory_run_jobs_batch(handle, UInt64(maxJobs)) }
    }

    /// Runs up to `maxJobs` pending `episode_segment` jobs only, independent of
    /// `runJobsBatch`'s shared `reindex_sweep`/`thread_state_sync` queue (see
    /// `Store::run_episode_segment_batch`). Returns the count actually processed
    /// (0 = nothing eligible), or -1 on error.
    func runEpisodeSegmentBatch(maxJobs: Int) -> Int64 {
        Self.jobTick(idle: 0) { whimbrel_memory_run_episode_segment_batch(handle, UInt64(maxJobs)) }
    }

    /// Runs up to `maxJobs` pending episode-summarize jobs against the given local
    /// Ollama `model` (see `Store::claim_episode_summarize_jobs`). Returns the count
    /// actually processed (0 = nothing eligible), or -1 on error.
    func runEpisodeSummarizeBatch(model: String, maxJobs: Int, customInstructions: String) -> Int64 {
        Self.jobTick(idle: 0) { model.withCString { modelPtr in
            customInstructions.withCString { instructionsPtr in
                whimbrel_episodes_run_summarize_batch(handle, modelPtr, UInt64(maxJobs), instructionsPtr, AppLanguage.currentOutputTag())
            }
        } }
    }

    /// Runs up to `maxJobs` pending thread-summarize jobs against the given local
    /// Ollama `model` (see `Store::claim_thread_summarize_jobs`). Returns the count
    /// actually processed (0 = nothing eligible), or -1 on error.
    func runThreadSummarizeBatch(model: String, maxJobs: Int, customInstructions: String) -> Int64 {
        Self.jobTick(idle: 0) { model.withCString { modelPtr in
            customInstructions.withCString { instructionsPtr in
                whimbrel_threads_run_summarize_batch(handle, modelPtr, UInt64(maxJobs), instructionsPtr, AppLanguage.currentOutputTag())
            }
        } }
    }

    /// Runs up to `maxJobs` pending thread-priority jobs against TypeSafe (Reply
    /// Priorities). Returns the count processed (0 = nothing eligible), -1 on a null
    /// handle or key, or -2 when TypeSafe rejected the key.
    func runThreadPriorityBatch(apiKey: String, maxJobs: Int) -> Int64 {
        Self.jobTick(idle: 0) { apiKey.withCString { keyPtr in
            whimbrel_threads_run_priority_batch(handle, keyPtr, UInt64(maxJobs))
        } }
    }

    /// Publishes this device's topic pages for the phone. Returns the count published; 0 is
    /// normal until the store has its own device id, and -1 is an error.
    func publishTopicSnapshots(builtBy: String) -> Int {
        // Not while a client delete runs: a page published part-way through would outlive the client.
        Self.jobTick(idle: 0) { Int(builtBy.withCString { whimbrel_topics_publish_snapshots(handle, $0) }) }
    }

    /// Brings the Obsidian vault under `root` up to date. The failure is the raw message
    /// from core (or a short note when core gave nothing); callers log it and show their own text.
    func updateVault(root: URL) -> Result<CoreVaultReport, CoreVaultError> {
        guard let json = root.path.withCString({ whimbrel_vault_update(handle, $0) }) else {
            return .failure(.init(message: "no reply from core"))
        }
        defer { whimbrel_core_free_string(json) }
        struct Reply: Decodable { let ok: Bool; let report: CoreVaultReport?; let error: String? }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: Data(String(cString: json).utf8)) else {
            return .failure(.init(message: "unreadable reply from core"))
        }
        if reply.ok, let report = reply.report { return .success(report) }
        return .failure(.init(message: reply.error ?? "unknown error"))
    }

    /// Indexes and clusters one batch of topic sources. 1 = more work, 0 = idle, -1 = error.
    func runTopicsBatch() -> Int64 {
        Self.jobTick(idle: 0) { whimbrel_topics_run_batch(handle) }
    }

    /// Judges up to `max` queued sources with TypeSafe. Returns the count processed, -2 when
    /// the key was rejected, -3 when the first pass's budget is spent, -4 when today's
    /// allowance is spent (resumes tomorrow), -5 when core has no budget (Start again), -1 on
    /// error.
    func runTopicJudgeBatch(apiKey: String, max: Int, usdPerMillion: Double) -> Int64 {
        Self.jobTick(idle: 0) { apiKey.withCString { whimbrel_topics_run_judge_batch(handle, $0, UInt64(max), usdPerMillion) } }
    }

    /// Size and cost of judging the current queue, or nil on failure.
    func topicJudgeEstimate(usdPerMillion: Double) -> TopicSortSettings.Estimate? {
        guard let out = whimbrel_topics_judge_estimate_json(handle, usdPerMillion) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Raw: Decodable { let sources: Int; let tokens: Int; let usd: Double; let indexing: Bool }
        guard let raw = try? JSONDecoder().decode(Raw.self, from: Data(String(cString: out).utf8)) else { return nil }
        return .init(sources: raw.sources, tokens: raw.tokens, usd: raw.usd, indexing: raw.indexing)
    }

    /// Allows judging up to `budgetTokens` and resets the tokens used. True on success.
    func topicJudgeStart(budgetTokens: Int64) -> Bool {
        whimbrel_topics_judge_start(handle, budgetTokens) == 0
    }

    /// Reads up to `max` queued sources for steps. `apiKey` nil or blank runs the local model
    /// (never a hosted one); a key runs TypeSafe. Returns the count processed, -2 key rejected,
    /// -3 over budget, -4 paused for today, -5 not started, -6 no local model, -1 on error.
    func runTopicStepsBatch(routing: CoreRoutingConfig, ollamaModel: String, apiKey: String?, max: Int, usdPerMillion: Double) -> Int64 {
        guard let data = try? JSONEncoder().encode(routing) else { return -1 }
        return Self.jobTick(idle: 0) { String(decoding: data, as: UTF8.self).withCString { r in
            ollamaModel.withCString { m in
                (apiKey ?? "").withCString { whimbrel_topics_run_steps_batch(handle, r, m, $0, UInt64(max), usdPerMillion) }
            }
        } }
    }

    /// Size and cost of reading the current queue for steps, or nil on failure.
    func topicStepsEstimate(usdPerMillion: Double) -> TopicSortSettings.Estimate? {
        topicJSON(whimbrel_topics_steps_estimate_json(handle, usdPerMillion))
    }

    /// Allows the paid steps pass up to `budgetTokens`. True on success.
    func topicStepsStart(budgetTokens: Int64) -> Bool {
        whimbrel_topics_steps_start(handle, budgetTokens) == 0
    }

    struct TopicNames: Decodable { let names: [String]; let suggested: [String] }

    /// "Names I go by" and the suggestions for it, or nil on failure.
    func topicNames() -> TopicNames? {
        topicJSON(whimbrel_topics_names_json(handle))
    }

    /// Replaces "Names I go by". True on success.
    func topicNamesSet(_ names: [String]) -> Bool {
        guard let data = try? JSONEncoder().encode(names) else { return false }
        return String(decoding: data, as: UTF8.self).withCString { whimbrel_topics_names_set_json(handle, $0) } == 0
    }

    /// Seed topics (named by the user), or nil on failure.
    func topicSeeds() -> [TopicSeed]? {
        guard let out = whimbrel_topics_seeds_json(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode([TopicSeed].self, from: Data(String(cString: out).utf8))
    }

    /// Creates (`key` nil) or updates a seed. True on success.
    func topicSeedSave(key: String?, name: String, aliases: [String], kind: String?) -> Bool {
        struct Input: Encodable { let key: String?; let name: String; let aliases: [String]; let kind: String? }
        guard let data = try? JSONEncoder().encode(Input(key: key, name: name, aliases: aliases, kind: kind)),
              let out = String(decoding: data, as: UTF8.self).withCString({ whimbrel_topics_seed_save_json(handle, $0) })
        else { return false }
        whimbrel_core_free_string(out)
        return true
    }

    func topicSeedDelete(key: String) -> Bool {
        key.withCString { whimbrel_topics_seed_delete(handle, $0) } == 0
    }

    func topicSeedMerge(keep: String, absorb: String) -> Bool {
        keep.withCString { k in absorb.withCString { whimbrel_topics_seed_merge(handle, k, $0) } } == 0
    }

    /// Names up to `limit` topics with the user's AI model, through the routing, spend cap and
    /// budgets of other background model tasks. The first model failure ends the batch.
    /// Returns nil on failure.
    func runTopicNamingBatch(routing: CoreRoutingConfig, ollamaModel: String, limit: Int) -> TopicNamingReport? {
        guard let data = try? JSONEncoder().encode(routing) else { return nil }
        // Paused while a client delete runs: an empty batch, not a failure.
        return Self.jobTick(idle: TopicNamingReport(named: 0, fallback: 0, modelNamed: 0)) { String(decoding: data, as: UTF8.self).withCString { r in
            ollamaModel.withCString { m in
                topicJSON(whimbrel_topics_run_naming_batch(handle, r, m, UInt32(limit)))
            }
        } }
    }

    /// How many topics still show a placeholder name, or nil on failure.
    func topicNamingStatus() -> TopicNamingStatus? {
        topicJSON(whimbrel_topics_naming_status_json(handle))
    }

    /// Suggested topics, or nil on failure.
    func topicSuggestions(limit: Int = 20) -> [TopicSuggestion]? {
        guard let out = whimbrel_topics_suggestions_json(handle, UInt32(limit)) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode([TopicSuggestion].self, from: Data(String(cString: out).utf8))
    }

    func topicSuggestionAccept(topicId: Int64, name: String) -> Bool {
        name.withCString { whimbrel_topics_suggestion_accept(handle, topicId, $0) } == 0
    }

    func topicSuggestionDismiss(topicId: Int64) -> Bool {
        whimbrel_topics_suggestion_dismiss(handle, topicId) == 0
    }

    /// Decodes a core JSON string (snake_case keys) and frees it; nil on NULL or bad JSON.
    private func topicJSON<T: Decodable>(_ out: UnsafeMutablePointer<CChar>?) -> T? {
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        do {
            return try decoder.decode(T.self, from: Data(String(cString: out).utf8))
        } catch {
            Self.log.error("topics: could not decode \(String(describing: T.self), privacy: .public): \(String(describing: error), privacy: .public)")
            return nil
        }
    }

    /// The Topics tab's list (live seed topics by name), or nil on failure.
    func topicPageList() -> [TopicListEntry]? {
        topicJSON(whimbrel_topics_page_list_json(handle))
    }

    // MARK: Notes (issue 1402). Nil is a failed call: the editor then keeps its text.

    func noteCreate(body: String, deviceId: String) -> StoredNoteResult? {
        topicJSON(body.withCString { b in deviceId.withCString { whimbrel_note_create_json(handle, b, $0) } })
    }

    /// `loaded` is the text the editor loaded or last saved.
    func noteSave(id: String, loaded: String, body: String, deviceId: String) -> StoredNoteResult? {
        topicJSON(id.withCString { i in
            loaded.withCString { l in body.withCString { b in deviceId.withCString { whimbrel_note_save_json(handle, i, l, b, $0) } } }
        })
    }

    func noteGet(id: String) -> StoredNoteResult? {
        topicJSON(id.withCString { whimbrel_note_get_json(handle, $0) })
    }

    /// Newest edit first. `query` nil or empty: every note.
    func noteList(query: String?) -> [StoredNoteSummary]? {
        guard let query, !query.isEmpty else { return topicJSON(whimbrel_note_list_json(handle, nil)) }
        return topicJSON(query.withCString { whimbrel_note_list_json(handle, $0) })
    }

    /// Deletes the note only while its text is still `seen`.
    func noteDelete(id: String, seen: String, deviceId: String) -> StoredNoteResult? {
        topicJSON(id.withCString { i in seen.withCString { s in deviceId.withCString { whimbrel_note_delete_json(handle, i, s, $0) } } })
    }

    /// The editor closed: the waiting save is sent now.
    func noteEditorClosed(id: String) {
        _ = id.withCString { whimbrel_note_editor_closed(handle, $0) }
    }

    /// The note behind an `items` row (what a citation holds).
    func noteId(forItem itemId: Int64) -> String? {
        struct Reply: Decodable { let noteId: String? }
        let reply: Reply? = topicJSON(whimbrel_note_for_item_json(handle, itemId))
        return reply?.noteId
    }

    /// The devices holding notes sync back until they update.
    func notesWaitingDeviceIds() -> [String] {
        topicJSON(whimbrel_notes_waiting_devices_json(handle)) ?? []
    }

    /// The notes other computers changed or removed since the last call. Call after a sync round, from one place
    /// (the Notes page): a call empties the list for the whole app.
    func notesTakeChanged() -> [String] {
        topicJSON(whimbrel_notes_take_changed_json()) ?? []
    }

    func noteTopics(id: String) -> [TopicRef] {
        topicJSON(id.withCString { whimbrel_note_topics_json(handle, $0) }) ?? []
    }

    func noteFile(id: String, topicKey: String) -> StoredNoteResult? {
        topicJSON(id.withCString { i in topicKey.withCString { whimbrel_note_file_json(handle, i, $0) } })
    }

    func noteUnfile(id: String, topicKey: String) -> StoredNoteResult? {
        topicJSON(id.withCString { i in topicKey.withCString { whimbrel_note_unfile_json(handle, i, $0) } })
    }

    /// The topic to offer for the note, or nil.
    func noteSuggestedTopic(id: String) -> TopicRef? {
        struct Reply: Decodable { let topic: TopicRef? }
        let reply: Reply? = topicJSON(id.withCString { whimbrel_note_suggest_topic_json(handle, $0) })
        return reply?.topic
    }

    func noteLeaveUnfiled(id: String) -> StoredNoteResult? {
        topicJSON(id.withCString { whimbrel_note_leave_unfiled_json(handle, $0) })
    }

    func noteCreateTopicAndFile(id: String, name: String) -> StoredNoteResult? {
        topicJSON(id.withCString { i in name.withCString { whimbrel_note_create_topic_and_file_json(handle, i, $0) } })
    }

    /// A topic's notes, newest edit first, and how many there are.
    func topicNotes(topicId: Int64, limit: Int) -> StoredTopicNotes? {
        topicJSON(whimbrel_topic_notes_json(handle, topicId, UInt32(clamping: limit)))
    }

    /// Home's client threads between two moments (issue 1403), in the core's order; nil on failure.
    func clientThreads(startUnixMs: Int64, endUnixMs: Int64) -> CoreClientThreads? {
        topicJSON(whimbrel_client_threads_json(handle, startUnixMs, endUnixMs))
    }

    /// One client opened on Home (issue 1403). Nil: the read failed. `.some(nil)`: the topic is not (or no longer) a
    /// named topic.
    func clientThreadDetail(topicId: Int64) -> CoreClientThreadDetail?? {
        topicJSON(whimbrel_client_thread_detail_json(handle, topicId))
    }

    /// One topic's page, or nil when it is absent (or on failure).
    func topicPage(topicId: Int64) -> TopicPage? {
        topicJSON(whimbrel_topics_page_json(handle, topicId))
    }

    /// Applies a step action. True on success or an unknown key (the step is gone).
    func topicStepAction(key: String, action: TopicStepAction) -> Bool {
        guard let data = try? JSONEncoder().encode(action) else { return false }
        let code = key.withCString { k in
            String(decoding: data, as: UTF8.self).withCString { whimbrel_topics_step_action(handle, k, $0) }
        }
        return code >= 0
    }

    /// Sets (empty clears) the role text of seed topic `topicKey`. True on success.
    func topicRoleSet(topicKey: String, text: String) -> Bool {
        topicKey.withCString { k in text.withCString { whimbrel_topics_role_set(handle, k, $0) } } == 0
    }

    /// The meeting's topic, or nil when it has none (or on failure).
    func topicForMeeting(meetingId: Int64) -> TopicRef? {
        // The core answers JSON `null` for "no topic": decoded as `TopicRef??` that is no topic, not a decode error (#1073).
        let linked: TopicRef?? = topicJSON(whimbrel_topics_for_meeting_json(handle, meetingId))
        return linked ?? nil
    }

    /// A calendar event's topic (series topic, else a seed its title names), or nil.
    func topicForEvent(eventId: String, title: String) -> TopicRef? {
        let linked: TopicRef?? = topicJSON(eventId.withCString { e in title.withCString { whimbrel_topics_for_event_json(handle, e, $0) } })
        return linked ?? nil
    }

    /// Live seed topics whose aliases appear in `text`, or nil on failure.
    func topicsNamedIn(text: String) -> [TopicRef]? {
        topicJSON(text.withCString { whimbrel_topics_named_in_json(handle, $0) })
    }

    /// Queues a priority job for every thread currently waiting on the user. Returns the
    /// number queued, or -1 on error.
    func seedThreadPriorityJobs() -> Int64 {
        whimbrel_threads_seed_priority_jobs(handle)
    }

    /// Backfills transcript_segment rows for pre-feature meetings (LB0-6's
    /// `Store::backfill_transcript_segments_batch`). Returns the count actually
    /// processed (0 = fully caught up), or -1 on a null handle.
    func backfillTranscriptSegments(maxMeetings: Int) -> Int64 {
        Self.jobTick(idle: 0) { whimbrel_memory_backfill_transcript_segments_batch(handle, UInt64(maxMeetings)) }
    }

    /// Whether the embedding model is currently loaded and usable.
    func embeddingModelLoaded() -> Bool {
        whimbrel_memory_embedding_loaded(handle)
    }

    func ingestJSONL(path: URL, deviceId: String) -> CoreIngestStats? {
        guard let json = path.path.withCString({ jsonlPath in
            deviceId.withCString { device in
                whimbrel_memory_ingest_jsonl(handle, jsonlPath, device)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        Self.afterLocalWrite?()
        return decode(json)
    }

    func searchKeyword(_ query: String, limit: Int = 20) -> [CoreCaptureItem] {
        guard let json = query.withCString({ whimbrel_memory_search_keyword(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Memory blocks for [start, end), cut around `meetings` (start and end in ms). Time, app and title only.
    func dayBlocks(startUnixMs: Int64, endUnixMs: Int64, meetings: [(start: Int64, end: Int64)]) -> [CoreDayBlock] {
        let meetingsJson = (try? JSONSerialization.data(withJSONObject: meetings.map { [$0.start, $0.end] }))
            .flatMap { String(data: $0, encoding: .utf8) } ?? "[]"
        guard let json = meetingsJson.withCString({ whimbrel_memory_day_blocks(handle, startUnixMs, endUnixMs, $0) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Capture search with the Home filters. `app` empty means any; a bound of 0 or less means none.
    func searchCapturesFiltered(_ query: String, semantic: Bool, app: String?, startUnixMs: Int64, endUnixMs: Int64, limit: Int = 20) -> [CoreCaptureItem] {
        let json = query.withCString { q in
            (app ?? "").withCString { a in
                whimbrel_memory_search_captures_filtered(handle, q, semantic, a, startUnixMs, endUnixMs, limit)
            }
        }
        guard let json else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Apps with captures in [start, end), most captures first: the Apps filter's choices.
    func captureApps(startUnixMs: Int64, endUnixMs: Int64, limit: Int = 20) -> [CoreCaptureApp] {
        guard let json = whimbrel_memory_capture_apps(handle, startUnixMs, endUnixMs, limit) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    func searchSemantic(_ query: String, limit: Int = 20) -> [CoreCaptureItem] {
        guard let json = query.withCString({ whimbrel_memory_search_semantic(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// FR-CHAT-1 follow-on (keyword half): FTS5 search over transcript segments.
    func searchTranscriptKeyword(_ query: String, limit: Int = 20) -> [CoreMeetingTranscriptSegment] {
        guard let json = query.withCString({ whimbrel_memory_search_transcript_keyword(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// FR-CHAT-1 follow-on (semantic half): nearest-neighbor search over transcript
    /// segments.
    func searchTranscriptSemantic(_ query: String, limit: Int = 20) -> [CoreMeetingTranscriptSegment] {
        guard let json = query.withCString({ whimbrel_memory_search_transcript_semantic(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    func searchSnapshotKeyword(_ query: String, limit: Int = 20) -> [CoreMeetingSnapshotHit] {
        guard let json = query.withCString({ whimbrel_memory_search_snapshot_keyword(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    func searchSnapshotSemantic(_ query: String, limit: Int = 20) -> [CoreMeetingSnapshotHit] {
        guard let json = query.withCString({ whimbrel_memory_search_snapshot_semantic(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// FR-MEM-1: most recent items, newest first — the default "browse the timeline"
    /// view with no search query.
    func recent(limit: Int = 50) -> [CoreCaptureItem] {
        guard let json = whimbrel_memory_recent(handle, limit) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// FR-CHAT-1: retrieval-grounded chat with citations. `model` is a local Ollama
    /// model name (e.g. "gemma4:12b") — always used for Ollama's own link in the
    /// provider chain, regardless of `routing.preferredProvider`. `history` is prior
    /// conversation turns, oldest first — pass the previous question/answer pairs for a
    /// follow-up question; empty for a fresh conversation. Note retrieval of context for
    /// this call still uses `query` alone, not `history` (see core/llm's
    /// `answer_with_citations` docs). `routing` carries Settings-sourced keys/caps/
    /// local-only-mode plus this conversation's provider+model pick. Returns `nil` only
    /// on genuinely invalid usage (null handle, malformed args) — otherwise (LB0-5) a
    /// `Result` distinguishing success from `.spendCap`/`.providerFailure`.
    func askQuestion(
        _ query: String, model: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CoreChatAnswer, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            model.withCString { m in
                historyString.withCString { h in
                    routingString.withCString { r in
                        whimbrel_llm_answer(handle, q, m, contextLimit, h, r)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// `askQuestion` that also reports which model answered and what client exclusion did
    /// (`whimbrel_llm_answer_detailed`). Same arguments and routing.
    func askQuestionDetailed(
        _ query: String, model: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CoreDetailedAnswer, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            model.withCString { m in
                historyString.withCString { h in
                    routingString.withCString { r in
                        whimbrel_llm_answer_detailed(handle, q, m, contextLimit, h, r)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// Whether this Ask bar question (with the conversation so far) involves a client excluded from hosted
    /// models, so core answers it on this Mac or refuses it. A cheap check, no model call. False when
    /// core cannot say.
    func askNamesExcludedClient(_ query: String, history: [CoreChatTurn] = []) -> Bool {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return false }
        guard let json = query.withCString({ q in
            historyString.withCString { h in
                whimbrel_ask_names_excluded_client(handle, q, h)
            }
        }) else { return false }
        defer { whimbrel_core_free_string(json) }
        if case .success(let names) = CoreLLMEnvelope<Bool>.result(json) { return names }
        return false
    }

    /// #74: the assembly half of `askQuestion`, for a caller that streams the actual
    /// model call via `InferenceStreamClient` instead of blocking on it — see
    /// `whimbrel_llm_prepare_ask`'s doc comment. Same retrieval/spend-cap/history/routing
    /// semantics as `askQuestion`, just split so the (fast, DB-only) assembly and the
    /// (slow, network) generation can run through different execution paths.
    func prepareAsk(
        _ query: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CorePrepareAskData, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            historyString.withCString { h in
                routingString.withCString { r in
                    whimbrel_llm_prepare_ask(handle, q, contextLimit, h, r)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// The topic-scoped counterpart of `prepareAsk`: retrieval keeps only items in topic
    /// `topicId`. When nothing in the topic matched, the data's `scopeEmpty` is true and
    /// nothing was stashed (no `finalizeAsk` / `discardAsk`). Otherwise finish as for `prepareAsk`.
    func prepareAskInTopic(
        topicId: Int64, query: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CorePrepareAskData, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            historyString.withCString { h in
                routingString.withCString { r in
                    whimbrel_llm_prepare_ask_in_topic(handle, topicId, q, contextLimit, h, r)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// The meeting-scoped counterpart of `prepareAsk`: the prompt is built from one
    /// meeting's transcript. Finish with `finalizeAsk` / `discardAsk` as for `prepareAsk`.
    func prepareMeetingAsk(
        meetingId: Int64, query: String, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CorePrepareMeetingAskData, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            historyString.withCString { h in
                routingString.withCString { r in
                    whimbrel_llm_prepare_meeting_ask(handle, meetingId, q, h, r)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// The hotkey panel's "Ask about this window": the prompt is built from the focused
    /// window's text. Finish with `finalizeAsk` / `discardAsk` as for `prepareAsk`. Call on
    /// `accessQueue`; nil only on invalid usage (null handle, malformed args).
    func prepareWindowAsk(
        _ window: WindowContext, query: String, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<WindowAskPrepared, WindowAskFailure>? {
        guard let windowJSON = try? JSONEncoder().encode(window),
              let windowString = String(data: windowJSON, encoding: .utf8) else { return nil }
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = windowString.withCString({ w in
            query.withCString { q in
                historyString.withCString { h in
                    routingString.withCString { r in
                        whimbrel_llm_prepare_window_ask(handle, w, q, h, r)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// Core's destination line for one hotkey-panel request before Return (`window_ask::destination_for`):
    /// `.localOnly` when the window or the question carries a client excluded from hosted models, and an
    /// Ollama cloud model as `.hosted("ollama")`. Nil on invalid arguments. Reads the store: `accessQueue`.
    func windowAskDestination(_ window: WindowContext, query: String, routing: CoreRoutingConfig) -> WindowAskDestination? {
        guard let windowJSON = try? JSONEncoder().encode(window), let windowString = String(data: windowJSON, encoding: .utf8),
              let routingJSON = try? JSONEncoder().encode(routing), let routingString = String(data: routingJSON, encoding: .utf8),
              let out = windowString.withCString({ w in
                  query.withCString { q in routingString.withCString { whimbrel_window_ask_destination(handle, w, q, $0) } }
              })
        else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(WindowAskDestination.self, from: Data(String(cString: out).utf8))
    }

    /// The blocking, governed counterpart of `prepareMeetingAsk` (not pinned to one
    /// provider), for when the streamed provider's budget is spent. Holds the store across a
    /// model call, so call it on the slow lane.
    func answerMeetingQuestion(
        meetingId: Int64, query: String, model: String, history: [CoreChatTurn] = [], routing: CoreRoutingConfig
    ) -> Result<CoreMeetingAnswer, CoreLLMError>? {
        guard let historyJSON = try? JSONEncoder().encode(history),
              let historyString = String(data: historyJSON, encoding: .utf8) else { return nil }
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = query.withCString({ q in
            model.withCString { m in
                historyString.withCString { h in
                    routingString.withCString { r in
                        whimbrel_llm_answer_meeting(handle, meetingId, q, m, h, r)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// #74: the citation-extraction half, called once a streaming run started from
    /// `prepareAsk`'s prompt reaches a `.completed` terminal event — see
    /// `whimbrel_llm_finalize_ask`'s doc comment. Pass -1 for either token count to omit
    /// it. Returns `[]` (not `nil`) for an unknown/already-finalized `prepareId` — see
    /// that function's doc comment for why. `nil` only on genuinely invalid usage.
    func finalizeAsk(prepareId: String, finalText: String, model: String, inputTokens: Int64, outputTokens: Int64) -> [CoreContextItemRef]? {
        guard let json = prepareId.withCString({ p in
            finalText.withCString { t in
                model.withCString { m in
                    whimbrel_llm_finalize_ask(handle, p, t, m, inputTokens, outputTokens)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        let data: CoreFinalizeAskData? = decode(json)
        return data?.citations
    }

    /// #74: discards a prepared ask's stashed context without extracting citations —
    /// call this on a cancelled or failed-with-no-output streaming run, since
    /// `finalizeAsk` (the only other remover) never runs on those paths. See
    /// `whimbrel_llm_discard_ask`'s doc comment.
    func discardAsk(prepareId: String) {
        prepareId.withCString { p in
            whimbrel_llm_discard_ask(p)
        }
    }

    /// FR-MEM-3: end-of-day digest over a time range (e.g. today's start/end in local
    /// time). `model` is a local Ollama model name. `routing` — see `askQuestion`'s doc
    /// comment. Returns `nil` only on genuinely invalid usage (null handle, malformed
    /// args) — otherwise (LB0-5) a `Result` distinguishing success from
    /// `.spendCap`/`.providerFailure`.
    func dailyDigest(model: String, startUnixMs: Int64, endUnixMs: Int64, routing: CoreRoutingConfig) -> Result<CoreDailyDigest, CoreLLMError>? {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = model.withCString({ m in
            routingString.withCString { r in
                whimbrel_llm_daily_digest(handle, m, startUnixMs, endUnixMs, r)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// FR-RTN-1..4: called once per `RoutineScheduler` tick (Task 6). `model` is a local
    /// Ollama model name, only actually used if some routine is due this call. Returns
    /// the routines that ran and completed THIS call (usually empty), and the due ones it skipped with why, as `.ran`;
    /// `.paused` while a client delete or expiry holds the pause; `.failed` with core's kind and detail when the check
    /// could not run.
    func routinesTick(
        nowUnixMs: Int64, ollamaModel: String, routing: CoreRoutingConfig, todayEvents: [CoreCalendarEventSummary],
        gmailConnected: Bool, recipientEmail: String?, gate: RoutineGate
    ) -> CoreTickOutcome {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return .noAnswer }
        guard let eventsJSON = try? JSONEncoder().encode(todayEvents),
              let eventsString = String(data: eventsJSON, encoding: .utf8) else { return .noAnswer }
        // Paused while a client delete runs: nothing ran this tick.
        guard whimbrel_client_job_begin() else { return .paused }
        defer { whimbrel_client_job_end() }
        guard let json = ollamaModel.withCString({ m in
            routingString.withCString { r in
                eventsString.withCString { e in
                    if let recipientEmail {
                        return recipientEmail.withCString { re in
                            whimbrel_routines_tick(handle, nowUnixMs, m, r, e, gmailConnected, re, gate.rawValue)
                        }
                    }
                    return whimbrel_routines_tick(handle, nowUnixMs, m, r, e, gmailConnected, nil, gate.rawValue)
                }
            }
        }) else { return .noAnswer }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        return CoreTickOutcome.parse(String(cString: json))
    }

    /// `routinesTick` for an account with the cloud runner (`whimbrel_routines_tick_cloud`, the device role): a routine
    /// in `cloudTemplates` is left to the runner until the failover grace past its ready-by time in `readyBy` (its
    /// scheduled time when it has none), then runs here if no run is dated today. `runnerFresh` is passed through;
    /// core does not change this device's rule on it today.
    func routinesTickCloud(
        nowUnixMs: Int64, ollamaModel: String, routing: CoreRoutingConfig, todayEvents: [CoreCalendarEventSummary],
        gmailConnected: Bool, recipientEmail: String?, gate: RoutineGate, cloudTemplates: [String], runnerFresh: Bool,
        readyBy: [String: String] = [:]
    ) -> CoreTickOutcome {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8),
              let eventsJSON = try? JSONEncoder().encode(todayEvents),
              let eventsString = String(data: eventsJSON, encoding: .utf8),
              let cloudString = Self.cloudPolicyJSON(templates: cloudTemplates, readyBy: readyBy) else { return .noAnswer }
        // Paused while a client delete runs: nothing ran this tick.
        guard whimbrel_client_job_begin() else { return .paused }
        defer { whimbrel_client_job_end() }
        guard let json = ollamaModel.withCString({ m in
            routingString.withCString { r in
                eventsString.withCString { e in
                    cloudString.withCString { c in
                        if let recipientEmail {
                            return recipientEmail.withCString { re in
                                whimbrel_routines_tick_cloud(handle, nowUnixMs, m, r, e, gmailConnected, re, gate.rawValue, c, runnerFresh)
                            }
                        }
                        return whimbrel_routines_tick_cloud(handle, nowUnixMs, m, r, e, gmailConnected, nil, gate.rawValue, c, runnerFresh)
                    }
                }
            }
        }) else { return .noAnswer }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        return CoreTickOutcome.parse(String(cString: json))
    }

    /// Whether `template` may run in the cloud and what its grant reads (`whimbrel_routines_cloud_info`).
    static func routinesCloudInfo(template: String) -> CloudRoutineInfo? {
        guard let json = template.withCString({ whimbrel_routines_cloud_info($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CloudRoutineInfo.self, from: Data(String(cString: json).utf8))
    }

    /// Whether the runner's heartbeat (unix ms) is under the failover grace old (`whimbrel_cloud_runner_fresh`).
    static func cloudRunnerFresh(lastRunUnixMs: Int64?, nowUnixMs: Int64) -> Bool {
        guard let lastRunUnixMs else { return false }
        return String(lastRunUnixMs).withCString { whimbrel_cloud_runner_fresh($0, nowUnixMs) }
    }

    /// The cloud policy JSON core's cloud entry points take: `{"templates": [...], "ready_by": {...}}`.
    static func cloudPolicyJSON(templates: [String], readyBy: [String: String]) -> String? {
        struct Policy: Encodable {
            let templates: [String]
            let readyBy: [String: String]
            enum CodingKeys: String, CodingKey {
                case templates
                case readyBy = "ready_by"
            }
        }
        guard let data = try? JSONEncoder().encode(Policy(templates: templates, readyBy: readyBy)) else { return nil }
        return String(data: data, encoding: .utf8)
    }

    /// Prepares briefs for upcoming meetings whose lead window has opened (Meeting Prep).
    /// Returns the routine runs it created (empty when the routine is off or nothing is
    /// due), or nil on a malformed call. With `meeting_prep` in `cloudTemplates` (Run in the cloud), core
    /// leaves each meeting the runner can prepare (from a calendar that is not Google's) to it until five minutes
    /// before it starts (`whimbrel_meeting_prep_run_cloud`); with none, the call is the same as before.
    func meetingPrepRun(
        nowUnixMs: Int64, leadMinutes: Double, ollamaModel: String, routing: CoreRoutingConfig, meetings: [QualifyingMeeting],
        gate: RoutineGate, cloudTemplates: [String] = []
    ) -> [CoreRoutineRun]? {
        guard let routingJSON = try? JSONEncoder().encode(routing), let routingString = String(data: routingJSON, encoding: .utf8),
              let meetingsJSON = try? JSONEncoder().encode(meetings), let meetingsString = String(data: meetingsJSON, encoding: .utf8)
        else { return nil }
        let cloudString = cloudTemplates.isEmpty ? nil : Self.cloudPolicyJSON(templates: cloudTemplates, readyBy: [:])
        if !cloudTemplates.isEmpty && cloudString == nil { return nil }
        // Paused while a client delete runs: no brief this tick.
        guard whimbrel_client_job_begin() else { return [] }
        defer { whimbrel_client_job_end() }
        guard let json = ollamaModel.withCString({ m in
            routingString.withCString { r in
                meetingsString.withCString { u in
                    guard let cloudString else {
                        return whimbrel_meeting_prep_run(handle, nowUnixMs, leadMinutes, m, r, u, gate.rawValue)
                    }
                    return cloudString.withCString { c in
                        whimbrel_meeting_prep_run_cloud(handle, nowUnixMs, leadMinutes, m, r, u, gate.rawValue, c)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        guard let envelope: CoreLLMEnvelope<[CoreRoutineRun]> = decode(json), envelope.ok else { return nil }
        return envelope.data ?? []
    }

    /// Away Mode could not attend a meeting: records the to-do and, when the organizer is known and
    /// is not the user, files the organizer email as a pending approval. Nil on a malformed call
    /// or a database error.
    func recordAwayFollowup(_ req: AwayFollowupRequest) -> AwayFollowupResult? {
        guard let body = try? JSONEncoder().encode(req), let bodyString = String(data: body, encoding: .utf8),
              let json = bodyString.withCString({ whimbrel_away_record_followup(handle, $0) })
        else { return nil }
        defer { whimbrel_core_free_string(json) }
        guard let envelope: CoreLLMEnvelope<AwayFollowupResult> = decode(json), envelope.ok else { return nil }
        return envelope.data
    }

    /// Follow-ups not yet done, oldest first.
    func openFollowups() -> [CoreMeetingFollowup] {
        guard let json = whimbrel_memory_open_followups(handle) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    func completeFollowup(id: Int64) -> Bool {
        whimbrel_memory_complete_followup(handle, id, Int64(Date().timeIntervalSince1970 * 1000))
    }

    /// The stored brief for a `TodayLogic.prepKey`, or nil.
    func meetingPrep(key: String) -> CoreMeetingPrep? {
        guard let json = key.withCString({ whimbrel_meeting_prep_get(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// The brief prepared for a recorded meeting (by its calendar event, else by title and start), or nil.
    func meetingPrep(meetingId: Int64) -> CoreMeetingPrep? {
        guard let json = whimbrel_meeting_prep_for_meeting(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// FR-RTN-5..7 (Phase B approval gate): every routine run currently sitting in
    /// `PendingApproval`, newest first, each with its routine's name joined in (bare
    /// JSON, not an LB0-5 envelope). Note the underlying JSON also carries
    /// `routine_name` (`whimbrel_routines_pending_approvals`'s own doc comment) --
    /// this decode target drops it since `CoreRoutineRun` has no such field; a future
    /// caller that wants the name should decode into `CoreRoutineRunWithName` instead.
    /// Returns `nil` on a null/invalid handle or a DB error.
    func pendingApprovals() -> [CoreRoutineRun]? {
        guard let json = whimbrel_routines_pending_approvals(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// M3.0 Task 7: atomically claims `runId`'s drafted action and builds the connector
    /// call (core/api::write_action::plan). Make the connector call yourself, off the
    /// store queue, then `settleWriteAction`. Nil on a null handle or DB error.
    func planWriteAction(runId: Int64) -> CoreWriteActionPlanResult? {
        guard let json = whimbrel_routines_plan_write_action(handle, runId, AppLanguage.currentOutputTag()) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Envelope: Decodable {
            let status: String
            let plan: CoreWriteActionPlan?
        }
        guard let envelope: Envelope = decode(json) else { return nil }
        switch envelope.status {
        case "not_claimable": return .notClaimable
        case "undecodable": return .undecodable
        case "refused": return .refused
        case "handed_off": return .handedOff
        case "planned":
            guard let plan = envelope.plan else { return nil }
            return .planned(plan)
        default: return nil
        }
    }

    /// Records the connector call's outcome for a planned run: `success` and
    /// `terminalFailure` finalize it, `retryableFailure` and `noToken` release it back to
    /// pending approval so the draft survives. Nil on a null handle, malformed JSON or
    /// DB error.
    func settleWriteAction(runId: Int64, plan: CoreWriteActionPlan, outcome: CoreWriteActionOutcome) -> CoreWriteActionSettled? {
        guard let planData = try? JSONEncoder().encode(plan),
              let planJSON = String(data: planData, encoding: .utf8) else { return nil }
        guard let json = planJSON.withCString({ p in
            outcome.json.withCString { o in whimbrel_routines_settle_write_action(handle, runId, p, o) }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Called by Swift after it has actually executed a pending write action (or the
    /// execution genuinely failed) -- `success` distinguishes which. Returns `false` on
    /// a null/invalid handle or DB error.
    func finalizeRoutineRun(id: Int64, success: Bool, outputSummary: String, outputJson: String) -> Bool {
        outputSummary.withCString { s in
            outputJson.withCString { j in
                whimbrel_routines_finalize_run(handle, id, success, s, j)
            }
        }
    }

    /// A user's deliberate "no" on a pending write action -- discards the draft, no
    /// execution ever attempted. Returns `false` on a null/invalid handle or DB error.
    func rejectRoutineRun(id: Int64) -> Bool {
        whimbrel_routines_reject_run(handle, id)
    }

    /// Reads back one pending run's draft write-action payload (the JSON Swift actually
    /// executes against Calendar/Gmail) WITHOUT claiming it, for display only. Returns
    /// `nil` if the handle is null/invalid, the run doesn't exist, or it has no pending
    /// action (already finalized/rejected).
    func pendingActionJson(forRunId id: Int64) -> String? {
        guard let json = whimbrel_routines_pending_action_json(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return String(cString: json)
    }

    /// Toggles whether a routine's write-step drafts are auto-approved (skipping the
    /// approvals inbox). Returns `false` on a null/invalid handle or DB error.
    func setRoutineAutoApprove(id: Int64, autoApprove: Bool) -> Bool {
        whimbrel_routines_set_auto_approve(handle, id, autoApprove)
    }

    /// FR-RTN-1..4 Settings support: lists every routine (bare JSON, not an LB0-5
    /// envelope). Returns `nil` only on a null/invalid handle or a DB error.
    func listRoutines() -> [CoreRoutine]? {
        guard let json = whimbrel_routines_list(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Creates (`id` 0) or edits a custom routine from `inputJSON` (core's `CustomRoutineInput`). The routine's id,
    /// or core's error code (`limit_reached`, `name_empty`, ...; `bad_input` for JSON core cannot read). Nil on a
    /// null handle or a reply that does not parse.
    func saveCustomRoutine(id: Int64, inputJSON: String) -> Result<Int64, CoreCustomRoutineError>? {
        guard let json = inputJSON.withCString({ whimbrel_routine_custom_save(handle, id, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return Self.customEnvelope(String(cString: json))
    }

    /// Deletes a custom routine; its past results stay. Nil on a null handle.
    func deleteCustomRoutine(id: Int64) -> Result<Int64, CoreCustomRoutineError>? {
        guard let json = whimbrel_routine_custom_delete(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return Self.customEnvelope(String(cString: json))
    }

    static func customEnvelope(_ text: String) -> Result<Int64, CoreCustomRoutineError>? {
        guard let object = try? JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any] else { return nil }
        if object["ok"] as? Bool == true, let data = object["data"] as? [String: Any], let id = data["id"] as? NSNumber {
            return .success(id.int64Value)
        }
        let kind = ((object["error"] as? [String: Any])?["kind"] as? String) ?? "db"
        return .failure(CoreCustomRoutineError(code: kind))
    }

    /// Runs one routine once, now, on this Mac (`whimbrel_routine_run_now`): no schedule, once-a-day, switch or
    /// main-device check; the spend cap, budgets, client exclusions and Limited Use apply as for a scheduled run.
    /// Same inputs as `routinesTick` without the gate. Nil on a null handle, bad input, a DB error, or while a
    /// client delete runs.
    func routineRunNow(
        id: Int64, nowUnixMs: Int64, ollamaModel: String, routing: CoreRoutingConfig, todayEvents: [CoreCalendarEventSummary],
        gmailConnected: Bool, recipientEmail: String?
    ) -> CoreRunNowOutcome {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8),
              let eventsJSON = try? JSONEncoder().encode(todayEvents),
              let eventsString = String(data: eventsJSON, encoding: .utf8) else {
            return .failed(kind: "bad_input", detail: "This Mac could not prepare the routine's settings.")
        }
        guard whimbrel_client_job_begin() else { return .paused }
        defer { whimbrel_client_job_end() }
        guard let json = ollamaModel.withCString({ m in
            routingString.withCString { r in
                eventsString.withCString { e in
                    if let recipientEmail {
                        return recipientEmail.withCString { re in
                            whimbrel_routine_run_now(handle, id, nowUnixMs, m, r, e, gmailConnected, re)
                        }
                    }
                    return whimbrel_routine_run_now(handle, id, nowUnixMs, m, r, e, gmailConnected, nil)
                }
            }
        }) else { return .failed(kind: "db", detail: "The routine store is not open.") }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        return Self.runNowOutcome(String(cString: json))
    }

    /// Core's Run now reply. Read directly, not through `CoreLLMEnvelope`, so an error keeps its kind and detail.
    static func runNowOutcome(_ text: String) -> CoreRunNowOutcome {
        struct Failure: Decodable {
            let kind: String
            let detail: String?
        }
        struct Reply: Decodable {
            let ok: Bool
            let data: Data_?
            let error: Failure?
        }
        struct Data_: Decodable {
            let outcome: String
            let runs: [CoreRoutineRun]
            let skipped: [CoreRoutineSkip.Lenient]?
        }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: Data(text.utf8)) else { return .unreadable }
        guard reply.ok, let data = reply.data else {
            guard let error = reply.error else { return .unreadable }
            return .failed(kind: error.kind, detail: error.detail ?? "")
        }
        switch data.outcome {
        case "ran": return .ran(data.runs, skipped: CoreRoutineSkip.list(data.skipped))
        case "recording": return .recording
        case "not_runnable": return .notRunnable
        case "not_found": return .notFound
        default: return .unreadable
        }
    }

    /// FR-RTN-8 final-review fix: the most recent routine runs across every routine,
    /// newest first, each with its routine's name joined in (bare JSON, not an LB0-5
    /// envelope). This is `RoutinesInboxView`'s real persisted-history source — unlike
    /// `RoutineScheduler.recentRuns` (in-memory only), this survives an app relaunch.
    /// Returns `nil` only on a null/invalid handle or a DB error.
    func recentRoutineRuns(limit: Int) -> [CoreRoutineRunWithName]? {
        guard let json = whimbrel_routines_recent_runs(handle, UInt64(limit)) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Up to `limit` most recent episodes, newest first (see `Store::recent_episodes`).
    /// Returns `nil` only on a null/invalid handle or a DB error.
    func recentEpisodes(limit: Int) -> [CoreEpisode]? {
        guard let json = whimbrel_memory_recent_episodes(handle, UInt64(limit)) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Fetches one episode by id, fresh from the store — used by the per-episode
    /// detail window instead of relying on a value passed in at window-open time.
    func getEpisode(id: Int64) -> CoreEpisode? {
        guard let json = whimbrel_memory_get_episode(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Shows/hides one episode from the default episode list without deleting
    /// anything. Returns whether the update succeeded.
    @discardableResult
    func setEpisodeHidden(id: Int64, hidden: Bool) -> Bool {
        whimbrel_memory_set_episode_hidden(handle, id, hidden, Int64(Date().timeIntervalSince1970 * 1000))
    }

    /// Permanently deletes the episode's underlying source items and the episode
    /// itself. Returns whether a row existed and was deleted.
    @discardableResult
    func forgetEpisodeActivity(id: Int64) -> Bool {
        whimbrel_memory_forget_episode_activity(handle, id)
    }

    /// Resets the episode's existing `episode_summarize` job back to `pending` so
    /// it's picked up again. Returns whether a matching job row existed and was reset.
    @discardableResult
    func regenerateEpisodeSummary(id: Int64) -> Bool {
        whimbrel_memory_regenerate_episode_summary(handle, id, Int64(Date().timeIntervalSince1970 * 1000))
    }

    /// Cross-device hidden-episode marks, already in settings-sync field shape (keys
    /// `episode.hidden.*`) so `SettingsSyncCoordinator` merges them straight into its
    /// push map. Empty on a null/invalid handle or a DB error.
    func hiddenEpisodeSyncFields() -> [String: SyncSettingsField] {
        guard let json = whimbrel_memory_hidden_episode_sync_fields(handle) else { return [:] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? [:]
    }

    /// Applies pulled `episode.hidden.*` fields; the core does its own last-writer-wins
    /// per mark. Returns the number applied, or -1 on failure.
    @discardableResult
    func applyHiddenEpisodeSyncFields(_ fields: [String: SyncSettingsField]) -> Int64 {
        guard let data = try? JSONEncoder().encode(fields),
              let json = String(data: data, encoding: .utf8) else { return -1 }
        return json.withCString { whimbrel_memory_apply_hidden_episode_sync_fields(handle, $0) }
    }

    /// Ids of every hidden episode, regardless of which device captured it. Hidden state
    /// syncs across devices by episode identity (see `hiddenEpisodeSyncFields`).
    /// `deviceId` is accepted for ABI stability but ignored by the core. Returns an empty array on a
    /// null/invalid handle, malformed input, or a DB error.
    func listHiddenEpisodeIds(deviceId: String) -> [Int64] {
        guard let json = deviceId.withCString({ whimbrel_memory_list_hidden_episodes(handle, $0) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Up to `limit` threads needing attention (waiting_on_me/waiting_on_them only —
    /// see `Store::threads_needing_attention`), most recently active first. Returns
    /// `nil` only on a null/invalid handle or a DB error.
    func threadsNeedingAttention(limit: Int) -> [CoreThread]? {
        guard let json = whimbrel_threads_needing_attention(handle, UInt64(limit)) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Email threads whose messages match `query`, each carrying the matching message
    /// (see `whimbrel_memory_search_email_threads`). Ask cites these as threads.
    func searchEmailThreads(_ query: String, limit: Int) -> [CoreThread] {
        guard let json = query.withCString({ whimbrel_memory_search_email_threads(handle, $0, limit) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Fetches one thread by id, fresh from the store — used by the per-thread detail
    /// window instead of relying on a value passed in at window-open time.
    func getThread(id: Int64) -> CoreThread? {
        guard let json = whimbrel_memory_get_thread(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// FR-RTN-1..4 Settings support: enables/disables a routine by id. Returns `false`
    /// on a null/invalid handle, unknown id, or DB error.
    func setRoutineEnabled(id: Int64, enabled: Bool) -> Bool {
        whimbrel_routines_set_enabled(handle, id, enabled)
    }

    /// FR-RTN-1..4 Settings support: updates a routine's HH:MM schedule by id. Returns
    /// `false` on a null/invalid handle, unknown id, or DB error.
    func updateRoutineSchedule(id: Int64, scheduleHhmm: String) -> Bool {
        scheduleHhmm.withCString { whimbrel_routines_set_schedule(handle, id, $0) }
    }

    /// Sets which model chain a routine's runs use: `default`, `cheapest`, or
    /// `<provider>/<model>`. Returns `false` on a null/invalid handle, a value outside
    /// those shapes, or a DB error.
    func setRoutineModelPref(id: Int64, pref: String) -> Bool {
        pref.withCString { whimbrel_routines_set_model_pref(handle, id, $0) }
    }

    /// The Model usage screen's totals (core/api::usage::totals). Nil on a null/invalid
    /// handle.
    func usageTotals() -> CoreUsageTotals? {
        guard let json = whimbrel_usage_totals(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Replaces every monthly provider budget (cents; 0 for none). False on a store error.
    @discardableResult
    func setProviderBudgets(_ budgets: [String: Int]) -> Bool {
        guard let data = try? JSONEncoder().encode(budgets), let json = String(data: data, encoding: .utf8),
              let out = json.withCString({ whimbrel_set_provider_budgets(handle, $0) }) else { return false }
        defer { whimbrel_core_free_string(out) }
        // `data` is `{}`.
        let ok = (try? CoreLLMEnvelope<[String: Int]>.result(out).get()) != nil
        if !ok { Self.log.error("provider budgets not stored") }
        return ok
    }

    /// Every monthly provider budget core holds, in cents. Nil on a store error.
    func providerBudgets() -> [String: Int64]? {
        guard let json = whimbrel_provider_budgets(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? CoreLLMEnvelope<[String: Int64]>.result(json).get()
    }

    /// Budget thresholds newly reached; core returns each notice once. Empty on a store error.
    func takeBudgetNotices() -> [CoreBudgetNotice] {
        guard let json = whimbrel_take_budget_notices(handle) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? CoreLLMEnvelope<[CoreBudgetNotice]>.result(json).get()) ?? []
    }

    /// Rows per kind for the Your data pane (`memory::Store::data_counts`). Nil on a
    /// null/invalid handle.
    func dataCounts() -> CoreDataCounts? {
        guard let json = whimbrel_data_counts(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// "Export everything" (`api::your_data::export_all`) into `root`, the folder the
    /// user picked; writes `Whimbrel export <date>/` inside it. Nil on a bad path or a
    /// write failure.
    func exportAll(root: URL) -> CoreExportAllReport? {
        guard let json = root.path.withCString({ whimbrel_export_all(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// The newest `limit` calls with `since <= ts < until` (core/api::usage::list),
    /// newest first. Nil on a null/invalid handle.
    func usageList(sinceUnixMs: Int64, untilUnixMs: Int64, limit: UInt32) -> [CoreUsageRow]? {
        guard let json = whimbrel_usage_list(handle, sinceUnixMs, untilUnixMs, limit) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// FR-CHAT-2 governance: today's spend-so-far. `userId` may be nil (Whimbrel's
    /// typical single-device "anonymous" identity); `globalCents` always reflects total
    /// spend across all identities. Returns nil on a null/invalid handle.
    func spendToday(userId: String? = nil) -> CoreSpendToday? {
        let json: UnsafeMutablePointer<CChar>?
        if let userId {
            json = userId.withCString { whimbrel_llm_spend_today(handle, $0) }
        } else {
            json = whimbrel_llm_spend_today(handle, nil)
        }
        guard let json else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// FR-MTG-1/2: records a meeting (a qualifying calendar event or a heuristically
    /// detected one). Returns the new row's id, or nil on failure.
    func importFiles(_ urls: [URL], deviceId: String) -> CoreImportOutcome? {
        guard let data = try? JSONEncoder().encode(urls.map(\.path)), let paths = String(data: data, encoding: .utf8),
              let json = deviceId.withCString({ d in paths.withCString { p in whimbrel_import_files(handle, d, p, Self.nowUnixMs) } }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    func importMarkdownFolder(_ folder: URL, deviceId: String) -> CoreImportOutcome? {
        guard let json = deviceId.withCString({ d in folder.path.withCString { f in whimbrel_import_markdown_folder(handle, d, f, Self.nowUnixMs) } }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    private static var nowUnixMs: Int64 { Int64(Date().timeIntervalSince1970 * 1000) }

    func insertMeeting(_ meeting: CoreNewMeeting) -> Int64? {
        guard let json = try? JSONEncoder().encode(meeting), let jsonString = String(data: json, encoding: .utf8) else {
            return nil
        }
        guard let resultJSON = jsonString.withCString({ whimbrel_memory_insert_meeting(handle, $0) }) else {
            return nil
        }
        defer { whimbrel_core_free_string(resultJSON) }
        struct IdResult: Decodable { let id: Int64 }
        return decode(resultJSON).map { (result: IdResult) in result.id }
    }

    /// Updates a meeting's status only. Returns whether the update succeeded.
    @discardableResult
    func updateMeetingStatus(id: Int64, status: CoreMeetingStatus) -> Bool {
        status.rawValue.withCString { whimbrel_memory_update_meeting_status(handle, id, $0) }
    }

    /// Re-roots stored meeting audio/transcript paths after the data folder moved.
    /// Returns the number of meetings changed, or -1 on failure.
    func replaceMeetingPathPrefix(old: String, new: String) -> Int64 {
        old.withCString { o in new.withCString { n in whimbrel_memory_replace_meeting_path_prefix(handle, o, n) } }
    }

    /// Sets a meeting's title (synced). Returns whether it was updated.
    @discardableResult
    func setMeetingTitle(id: Int64, title: String) -> Bool {
        title.withCString { whimbrel_memory_set_meeting_title(handle, id, $0) }
    }

    /// Sets one meeting's estimated_speaker_count (the heuristic speaker-count hint).
    /// Returns whether the update succeeded.
    @discardableResult
    func setMeetingEstimatedSpeakerCount(id: Int64, count: Int) -> Bool {
        whimbrel_memory_set_meeting_estimated_speaker_count(handle, id, Int64(count))
    }

    /// Records an Away Mode outcome on a meeting. `at` is stored only for `.removed`.
    @discardableResult
    func setMeetingAwayOutcome(meetingId: Int64, outcome: AwayOutcome, at: Date) -> Bool {
        outcome.rawValue.withCString {
            whimbrel_memory_set_meeting_away_outcome(handle, meetingId, $0, Int64(at.timeIntervalSince1970 * 1000))
        }
    }

    /// Permanently deletes one meeting's database row. Returns whether a row existed
    /// and was deleted — the caller is responsible for deleting the meeting's
    /// audio/transcript files separately (see `deleteMeetingFiles`); this method only
    /// touches the Rust core's metadata store, never the filesystem.
    @discardableResult
    func deleteMeeting(id: Int64) -> Bool {
        whimbrel_memory_delete_meeting(handle, id)
    }

    /// "Clean up duplicate meetings": deletes `drop` after moving its transcript, slides and
    /// action items to `keep`.
    func foldDuplicateMeeting(keep: Int64, drop: Int64) -> Bool {
        whimbrel_memory_fold_duplicate_meeting(handle, keep, drop)
    }

    // MARK: Meeting parts (continue a meeting within the window)

    /// Adds the next part and returns its 1-based index. The first part also sets the
    /// meeting's continue key.
    func beginMeetingPart(meetingId: Int64, startUnixMs: Int64, continueKey: String?) -> Int64? {
        let json = Self.withOptionalCString(continueKey) { whimbrel_meeting_begin_part(handle, meetingId, startUnixMs, $0) }
        guard let json else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct R: Decodable { let part_index: Int64 }
        return decode(json).map { (r: R) in r.part_index }
    }

    /// The completed meeting with `continueKey` that ended within the continue window (core's
    /// 10 minutes, or `windowMs`), if any.
    func findContinuableMeeting(continueKey: String, nowUnixMs: Int64, windowMs: Int64? = nil) -> Int64? {
        guard let json = continueKey.withCString({ key in
            windowMs.map { whimbrel_meeting_find_continuable_within(handle, key, nowUnixMs, $0) }
                ?? whimbrel_meeting_find_continuable(handle, key, nowUnixMs)
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct R: Decodable { let id: Int64? }
        return decode(json).flatMap { (r: R) in r.id }
    }

    /// Puts a completed meeting back to `recording`.
    @discardableResult
    func reopenMeeting(id: Int64) -> Bool {
        whimbrel_meeting_reopen(handle, id)
    }

    /// Undoes `reopenMeeting` and the part begun after it (never part 1): the meeting is
    /// completed again with its earlier end.
    @discardableResult
    func undoMeetingReopen(meetingId: Int64, partIndex: Int64) -> Bool {
        whimbrel_meeting_undo_reopen(handle, meetingId, partIndex)
    }

    @discardableResult
    func completeMeetingPart(meetingId: Int64, partIndex: Int64, endUnixMs: Int64, audioPath: String?) -> Bool {
        Self.withOptionalCString(audioPath) { whimbrel_meeting_complete_part(handle, meetingId, partIndex, endUnixMs, $0) }
    }

    /// Writes only the meeting's notes (nil clears them).
    @discardableResult
    func setMeetingNotes(meetingId: Int64, notes: String?) -> Bool {
        Self.withOptionalCString(notes) { whimbrel_meeting_set_notes(handle, meetingId, $0) }
    }

    @discardableResult
    func setMeetingPartTranscript(meetingId: Int64, partIndex: Int64, transcriptPath: String) -> Bool {
        transcriptPath.withCString { whimbrel_meeting_set_part_transcript(handle, meetingId, partIndex, $0) }
    }

    /// Parts in order. A legacy meeting with no part rows yields one synthesized part.
    func meetingParts(meetingId: Int64) -> [CoreMeetingPart]? {
        guard let json = whimbrel_meeting_parts(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Replaces this device's segments for one part (`start_cs` is part-relative). Returns
    /// the number inserted, or nil on failure.
    func replacePartTranscriptSegments(meetingId: Int64, partIndex: Int64, segments: [NewTranscriptSegmentInput]) -> Int? {
        guard let data = try? JSONEncoder().encode(segments) else { return nil }
        guard let json = String(decoding: data, as: UTF8.self).withCString({ whimbrel_meeting_replace_part_segments(handle, meetingId, partIndex, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct R: Decodable { let inserted: Int }
        return decode(json).map { (r: R) in r.inserted }
    }

    /// The whole-meeting transcript text, with a divider before each part after the first.
    func meetingTranscriptText(meetingId: Int64) -> String? {
        guard let text = whimbrel_meeting_transcript_text(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(text) }
        return String(cString: text)
    }

    /// Splits a completed meeting at `fromPartIndex` (>= 2) into a new meeting.
    func splitMeeting(meetingId: Int64, fromPartIndex: Int64) -> CoreSplitResult? {
        guard let json = whimbrel_meeting_split(handle, meetingId, fromPartIndex) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// After moving snapshot files on disk: repoints the meeting's snapshot rows and records their folder.
    @discardableResult
    /// "Keep together": moves `from`'s snapshot rows (and continue key) to `into`; the moved
    /// file paths, oldest first. nil on error.
    func absorbSplitMeeting(into: Int64, from: Int64) -> [String]? {
        guard let json = whimbrel_meeting_absorb_split(handle, into, from) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// "Merge with previous meeting": the earlier meeting this one can merge into.
    func previousMergeableMeeting(meetingId: Int64, deviceId: String) -> Int64? {
        let id = deviceId.withCString { whimbrel_meeting_previous_mergeable(handle, meetingId, $0) }
        return id == 0 ? nil : id
    }

    /// "Trim recording": keeps the first `keepMs` (transcript clock) of a meeting this device
    /// recorded. nil when nothing changed (recording, not this device's, keep not shorter);
    /// throws on a store error, when nothing changed either.
    func trimMeeting(meetingId: Int64, keepMs: Int64) throws -> CoreTrimResult? {
        guard let json = whimbrel_trim_meeting(handle, meetingId, keepMs) else { throw CocoaError(.fileWriteUnknown) }
        defer { whimbrel_core_free_string(json) }
        // Not `CoreLLMEnvelope.result`: a no-op is `"ok":true` with `"data":null`.
        guard let envelope: CoreLLMEnvelope<CoreTrimResult> = decode(json), envelope.ok else {
            Self.log.error("meeting \(meetingId): trim failed in the store")
            throw CocoaError(.fileWriteUnknown)
        }
        return envelope.data
    }

    /// A trimmed meeting can't be continued or merged.
    func meetingIsTrimmed(meetingId: Int64) -> Bool {
        whimbrel_meeting_is_trimmed(handle, meetingId)
    }

    /// The meeting's length on the transcript clock, in ms; nil on a store error.
    func meetingLengthMs(meetingId: Int64) -> Int64? {
        let ms = whimbrel_meeting_length_ms(handle, meetingId)
        return ms < 0 ? nil : ms
    }

    /// After `absorbSplitMeeting`: `from`'s parts join `into`, and `from` is deleted.
    func mergeIntoPrevious(into: Int64, from: Int64) -> Bool {
        whimbrel_meeting_merge_into_previous(handle, into, from)
    }

    func setMeetingSnapshotPaths(meetingId: Int64, moves: [(old: String, new: String)], snapshotsDir: String) -> Bool {
        guard let data = try? JSONEncoder().encode(moves.map { [$0.old, $0.new] }) else { return false }
        return String(decoding: data, as: UTF8.self).withCString { movesPtr in
            snapshotsDir.withCString { whimbrel_meeting_set_snapshot_paths(handle, meetingId, movesPtr, $0) }
        }
    }

    /// After moving or compressing audio on disk: rewrites `meeting.audio_path` and every
    /// part's that equals an `old`. Local only. False, with nothing changed, when any `old`
    /// matches no stored path: the caller must then keep the originals.
    func setMeetingAudioPaths(meetingId: Int64, moves: [(old: String, new: String)]) -> Bool {
        guard let data = try? JSONEncoder().encode(moves.map { [$0.old, $0.new] }) else { return false }
        return String(decoding: data, as: UTF8.self).withCString { whimbrel_meeting_set_audio_paths(handle, meetingId, $0) }
    }

    /// After a path rewrite: true only once the commit is on stable storage (FULL WAL
    /// checkpoint with F_FULLFSYNC). On false the rows may already point at the new files,
    /// so delete nothing: neither the originals nor the new files.
    func checkpointDurable() -> Bool {
        whimbrel_store_checkpoint(handle)
    }

    /// Storage retention: what to move, compress, delete or shrink (core `media_retention::plan`).
    /// `busy` meetings get no work. Nil on error.
    func mediaPlan(policy: CoreMediaPolicy, nowUnixMs: Int64, mediaRoot: URL, busy: Set<Int64>) -> CoreMediaPlan? {
        guard let policyData = try? JSONEncoder().encode(policy),
              let busyData = try? JSONEncoder().encode(busy.sorted()) else { return nil }
        let json = String(decoding: policyData, as: UTF8.self).withCString { policyPtr in
            mediaRoot.path.withCString { rootPtr in
                String(decoding: busyData, as: UTF8.self).withCString { whimbrel_media_plan(handle, policyPtr, nowUnixMs, rootPtr, $0) }
            }
        }
        guard let json else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Deletes a meeting's row and returns every part's files plus the snapshot folder
    /// (nil if another meeting still has snapshots in it). Nil when there was no such
    /// meeting. Delete the files with `deleteAllMeetingFiles`.
    func deleteMeetingReturningFiles(id: Int64) -> CoreDeletedMeetingFiles? {
        guard let json = whimbrel_meeting_delete_returning_files(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// The user's "Forget meeting": `deleteMeetingReturningFiles`, plus a tombstone so every
    /// other device deletes it too. Needs `setDeviceId` first (else it is forgotten here only).
    func forgetMeeting(id: Int64) -> CoreDeletedMeetingFiles? {
        guard let json = whimbrel_meeting_forget(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    // MARK: Meeting snapshots (slide images; device-local)

    /// Returns the new snapshot id, or nil on failure or a missing meeting.
    func insertMeetingSnapshot(meetingId: Int64, capturedUnixMs: Int64, filePath: String, width: Int, height: Int, ocrText: String) -> Int64? {
        struct In: Encodable {
            let meetingId, capturedUnixMs: Int64
            let filePath: String
            let width, height: Int
            let ocrText: String
            enum CodingKeys: String, CodingKey {
                case meetingId = "meeting_id", capturedUnixMs = "captured_unix_ms", filePath = "file_path", width, height, ocrText = "ocr_text"
            }
        }
        guard let json = try? JSONEncoder().encode(In(meetingId: meetingId, capturedUnixMs: capturedUnixMs, filePath: filePath, width: width, height: height, ocrText: ocrText)) else { return nil }
        let id = String(decoding: json, as: UTF8.self).withCString { whimbrel_memory_insert_meeting_snapshot(handle, $0) }
        return id < 0 ? nil : id
    }

    @discardableResult
    func replaceMeetingSnapshot(id: Int64, filePath: String, width: Int, height: Int, ocrText: String) -> Bool {
        let obj: [String: Any] = ["file_path": filePath, "width": width, "height": height, "ocr_text": ocrText]
        guard let json = try? JSONSerialization.data(withJSONObject: obj) else { return false }
        return String(decoding: json, as: UTF8.self).withCString { whimbrel_memory_replace_meeting_snapshot(handle, id, $0) }
    }

    /// Deletes the row and returns its file path (the caller removes the file), or nil if no such row.
    @discardableResult
    func deleteMeetingSnapshot(id: Int64) -> String? {
        guard let p = whimbrel_memory_delete_meeting_snapshot(handle, id) else { return nil }
        defer { whimbrel_core_free_string(p) }
        return String(cString: p)
    }

    /// Slide OCR text for the summary prompt: non-blank texts joined by blank lines.
    /// Truncation is the core's job (`cap_slides`). Touches the store synchronously, so
    /// call it on the queue that owns this handle.
    func meetingSlidesText(meetingId: Int64) -> String {
        listMeetingSnapshots(meetingId: meetingId)
            .map { $0.ocrText.trimmingCharacters(in: .whitespacesAndNewlines) }
            .filter { !$0.isEmpty }
            .joined(separator: "\n\n")
    }

    /// A meeting's snapshots, oldest first. Rows whose image file no longer exists are
    /// dropped and deleted so the strip never shows broken slides, but only when the file's
    /// folder is still there: a missing folder (unmounted volume, unreachable root) says
    /// nothing about the file, so those rows are kept as they are.
    func listMeetingSnapshots(meetingId: Int64) -> [CoreMeetingSnapshot] {
        guard let json = whimbrel_memory_list_meeting_snapshots(handle, meetingId) else { return [] }
        defer { whimbrel_core_free_string(json) }
        let all: [CoreMeetingSnapshot] = decode(json) ?? []
        let fm = FileManager.default
        return all.filter { snap in
            let file = URL(fileURLWithPath: snap.filePath)
            if fm.fileExists(atPath: file.path) || !fm.fileExists(atPath: file.deletingLastPathComponent().path) { return true }
            deleteMeetingSnapshot(id: snap.id)
            return false
        }
    }

    func setMeetingSnapshotsDir(meetingId: Int64, dir: String) {
        _ = dir.withCString { whimbrel_memory_set_meeting_snapshots_dir(handle, meetingId, $0) }
    }

    func setKeepSnapshots(meetingId: Int64, keep: Bool) {
        _ = whimbrel_memory_set_keep_snapshots(handle, meetingId, keep)
    }

    /// Sets the synced "Keep media" flag. Returns whether a row changed.
    /// The language this meeting's audio was transcribed in (device-local), nil when unknown.
    func meetingSpokenLanguage(meetingId: Int64) -> String? {
        guard let s = whimbrel_memory_meeting_spoken_language(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(s) }
        return String(cString: s)
    }

    @discardableResult
    func setMeetingSpokenLanguage(meetingId: Int64, language: String?) -> Bool {
        Self.withOptionalCString(language) { whimbrel_memory_set_meeting_spoken_language(handle, meetingId, $0) }
    }

    func setKeepMedia(meetingId: Int64, keep: Bool) -> Bool {
        whimbrel_memory_set_keep_media(handle, meetingId, keep)
    }

    /// nil when the meeting does not exist.
    func meetingSnapshotsInfo(meetingId: Int64) -> (dir: String?, keep: Bool)? {
        guard let json = whimbrel_memory_meeting_snapshots_info(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Info: Decodable { let dir: String?; let keep: Bool }
        return decode(json).map { (i: Info) in (i.dir, i.keep) }
    }

    /// Marks a meeting completed with its actual end time and (if captured) the audio
    /// file path. Returns whether the update succeeded.
    @discardableResult
    func completeMeeting(id: Int64, endUnixMs: Int64, audioPath: String?) -> Bool {
        if let audioPath {
            return audioPath.withCString { whimbrel_memory_complete_meeting(handle, id, endUnixMs, $0) }
        }
        return whimbrel_memory_complete_meeting(handle, id, endUnixMs, nil)
    }

    /// FR-MTG-5: records the transcript file path and captured notes for a completed
    /// meeting. `notes` may be nil (no notes were taken). Returns whether the update
    /// succeeded.
    @discardableResult
    func setMeetingTranscript(id: Int64, transcriptPath: String, notes: String?) -> Bool {
        transcriptPath.withCString { pathPtr in
            if let notes {
                return notes.withCString { notesPtr in
                    whimbrel_memory_set_meeting_transcript(handle, id, pathPtr, notesPtr)
                }
            }
            return whimbrel_memory_set_meeting_transcript(handle, id, pathPtr, nil)
        }
    }

    /// Fetches one meeting's editable-overlay draft, or nil if nothing has been edited yet.
    func getMeetingNoteDraft(meetingId: Int64) -> CoreMeetingNoteDraft? {
        guard let json = whimbrel_memory_get_meeting_note_draft(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Autosaves the During-state live note field. Returns whether the write succeeded.
    @discardableResult
    func savePersonalNotes(meetingId: Int64, notes: String, nowUnixMs: Int64) -> Bool {
        let ok = notes.withCString { whimbrel_memory_save_meeting_personal_notes(handle, meetingId, $0, nowUnixMs) }
        if ok { Self.afterLocalWrite?() }
        return ok
    }

    /// Writes structured overrides for Summary/Decisions/Open-questions. Pass nil for
    /// any section not being edited right now -- it's left untouched. Returns whether
    /// the write succeeded.
    @discardableResult
    func saveNoteOverrides(meetingId: Int64, summaryEdited: String?, decisionsEdited: [String]?, openQuestionsEdited: [String]?, nowUnixMs: Int64) -> Bool {
        struct Overrides: Encodable {
            let summaryEdited: String?
            let decisionsEdited: [String]?
            let openQuestionsEdited: [String]?
            enum CodingKeys: String, CodingKey {
                case summaryEdited = "summary_edited"
                case decisionsEdited = "decisions_edited"
                case openQuestionsEdited = "open_questions_edited"
            }
        }
        let overrides = Overrides(summaryEdited: summaryEdited, decisionsEdited: decisionsEdited, openQuestionsEdited: openQuestionsEdited)
        guard let json = try? JSONEncoder().encode(overrides), let jsonString = String(data: json, encoding: .utf8) else { return false }
        let ok = jsonString.withCString { whimbrel_memory_save_meeting_note_overrides(handle, meetingId, $0, nowUnixMs) }
        if ok { Self.afterLocalWrite?() }
        return ok
    }

    /// "Replace editable draft" -- discards structured overrides, keeps personal notes.
    /// Returns whether the write succeeded.
    @discardableResult
    func resetMeetingNoteDraft(meetingId: Int64, nowUnixMs: Int64) -> Bool {
        whimbrel_memory_reset_meeting_note_draft(handle, meetingId, nowUnixMs)
    }

    /// Records that the user has reconciled with the generation produced at
    /// `regeneratedUnixMs`. Returns whether the write succeeded.
    @discardableResult
    func markMeetingRegenerationSeen(meetingId: Int64, regeneratedUnixMs: Int64) -> Bool {
        whimbrel_memory_mark_meeting_regeneration_seen(handle, meetingId, regeneratedUnixMs)
    }

    /// All action items for a meeting, ordered for display.
    func listMeetingActionItems(meetingId: Int64) -> [CoreMeetingActionItem] {
        guard let json = whimbrel_memory_list_meeting_action_items(handle, meetingId) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Seeds generated action items from a fresh summary. Idempotent. Returns whether
    /// the write succeeded.
    @discardableResult
    func seedMeetingActionItems(meetingId: Int64, texts: [String], nowUnixMs: Int64) -> Bool {
        guard let json = try? JSONEncoder().encode(texts), let jsonString = String(data: json, encoding: .utf8) else { return false }
        return jsonString.withCString { whimbrel_memory_seed_meeting_action_items(handle, meetingId, $0, nowUnixMs) }
    }

    /// Adds a user-authored action item. Returns the new row's id, or nil on failure.
    func insertMeetingActionItem(meetingId: Int64, text: String, orderIndex: Int64, nowUnixMs: Int64) -> Int64? {
        guard let resultJSON = text.withCString({ whimbrel_memory_insert_meeting_action_item(handle, meetingId, $0, orderIndex, nowUnixMs) }) else { return nil }
        defer { whimbrel_core_free_string(resultJSON) }
        struct IdResult: Decodable { let id: Int64 }
        return decode(resultJSON).map { (result: IdResult) in result.id }
    }

    @discardableResult
    func updateMeetingActionItemText(id: Int64, text: String, nowUnixMs: Int64) -> Bool {
        text.withCString { whimbrel_memory_update_meeting_action_item_text(handle, id, $0, nowUnixMs) }
    }

    @discardableResult
    func setMeetingActionItemCompleted(id: Int64, completed: Bool, nowUnixMs: Int64) -> Bool {
        whimbrel_memory_set_meeting_action_item_completed(handle, id, completed, nowUnixMs)
    }

    @discardableResult
    func deleteMeetingActionItem(id: Int64) -> Bool {
        whimbrel_memory_delete_meeting_action_item(handle, id)
    }

    /// Applies a new display order. `orderedIds` must contain exactly the meeting's
    /// current item ids, in their new order.
    @discardableResult
    func reorderMeetingActionItems(meetingId: Int64, orderedIds: [Int64], nowUnixMs: Int64) -> Bool {
        guard let json = try? JSONEncoder().encode(orderedIds), let jsonString = String(data: json, encoding: .utf8) else { return false }
        return jsonString.withCString { whimbrel_memory_reorder_meeting_action_items(handle, meetingId, $0, nowUnixMs) }
    }

    /// "Replace editable draft" for action items -- drops stale generated items, keeps
    /// user-added ones, appends fresh generated items. Returns whether the write succeeded.
    @discardableResult
    func replaceMeetingActionItemsFromGenerated(meetingId: Int64, texts: [String], nowUnixMs: Int64) -> Bool {
        guard let json = try? JSONEncoder().encode(texts), let jsonString = String(data: json, encoding: .utf8) else { return false }
        return jsonString.withCString { whimbrel_memory_replace_meeting_action_items_from_generated(handle, meetingId, $0, nowUnixMs) }
    }

    /// FR-CHAT-1 follow-on: inserts a batch of transcript segments for one meeting.
    /// Returns whether the insert succeeded.
    @discardableResult
    func insertTranscriptSegments(meetingId: Int64, segments: [NewTranscriptSegmentInput]) -> Bool {
        guard let segmentsJSON = try? JSONEncoder().encode(segments),
              let segmentsString = String(data: segmentsJSON, encoding: .utf8) else { return false }
        let ok = segmentsString.withCString { whimbrel_memory_insert_transcript_segments(handle, meetingId, $0) }
        if ok { Self.afterLocalWrite?() }
        return ok
    }

    /// docs/superpowers/specs/2026-08-07-items-schema-migration-design.md: upserts
    /// calendar-event items, keyed on (source, external_id) so repeated polling doesn't
    /// duplicate rows. Returns whether the upsert succeeded.
    @discardableResult
    func upsertCalendarEventItems(_ items: [NewCalendarEventItemInput]) -> Bool {
        guard !items.isEmpty else { return true }
        guard let itemsJSON = try? JSONEncoder().encode(items),
              let itemsString = String(data: itemsJSON, encoding: .utf8) else { return false }
        let ok = itemsString.withCString { whimbrel_memory_upsert_calendar_event_items(handle, $0) }
        if ok { Self.afterLocalWrite?() }
        return ok
    }

    /// Tells core everything `source`/`account` shows in [windowStart, windowEnd): what is listed
    /// is present, the rest of this device's future rows in that window are marked removed.
    /// Call on `accessQueue`. Nil on error.
    @discardableResult
    func calendarPresenceReplace(source: String, account: String, windowStart: Date, windowEnd: Date, present: [PresentEvent]) -> CalendarMarkOutcome? {
        guard let data = try? JSONEncoder().encode(present) else { return nil }
        let presentJSON = String(decoding: data, as: UTF8.self)
        let startMs = Int64(windowStart.timeIntervalSince1970 * 1000), endMs = Int64(windowEnd.timeIntervalSince1970 * 1000)
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        guard let out = source.withCString({ s in account.withCString { a in presentJSON.withCString { p in
            whimbrel_calendar_presence_replace(handle, s, a, startMs, endMs, p, nowMs)
        } } }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CalendarMarkOutcome.self, from: Data(String(cString: out).utf8))
    }

    /// The account was disconnected: everything it reported is now absent. Call on `accessQueue`.
    @discardableResult
    func calendarForgetAccount(source: String, account: String) -> CalendarMarkOutcome? {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        guard let out = source.withCString({ s in account.withCString { a in
            whimbrel_calendar_forget_account(handle, s, a, nowMs)
        } }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CalendarMarkOutcome.self, from: Data(String(cString: out).utf8))
    }

    /// Deletes what was imported from one Google Calendar account: events only it reports, its
    /// presence entries and sync token. `soleAccount`: no other Google Calendar account stays
    /// connected. Recorded meetings are never touched. Call on `accessQueue`.
    @discardableResult
    func calendarDeleteAccountData(source: String, account: String, soleAccount: Bool) -> CalendarDeleteOutcome? {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        guard let out = source.withCString({ s in account.withCString { a in
            whimbrel_calendar_delete_account_data(handle, s, a, soleAccount, nowMs)
        } }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CalendarDeleteOutcome.self, from: Data(String(cString: out).utf8))
    }

    /// Deletes everything stored from one Gmail account (messages, threads, summaries,
    /// Reply Priorities, history id). Returns the number of messages removed; nil on error.
    /// Call on `accessQueue`.
    @discardableResult
    func gmailDeleteAccountData(account: String) -> Int? {
        guard let out = account.withCString({ whimbrel_gmail_delete_account_data(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Removed: Decodable { let removed: Int }
        return (try? JSONDecoder().decode(Removed.self, from: Data(String(cString: out).utf8)))?.removed
    }

    /// FR-MTG-5: generates a meeting summary by blending `notes` with `transcript`,
    /// through the same governance pipeline as `askQuestion`/`dailyDigest`. On success
    /// this also updates the meeting row's summary fields on the Rust side — this
    /// return value is for immediately reflecting the result in the UI without a
    /// separate re-fetch. Returns `nil` only on genuinely invalid usage (null handle,
    /// malformed args) — otherwise (LB0-5) a `Result` distinguishing success from
    /// `.spendCap`/`.providerFailure` (a cap rejection can happen either before the
    /// first provider is tried or mid-operation on a later chunk).
    func summarizeMeeting(meetingId: Int64, notes: String, transcript: String, slides: String, model: String, routing: CoreRoutingConfig, customInstructions: String, wantSources: Bool = false) -> Result<CoreMeetingSummary, CoreLLMError>? {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = notes.withCString({ n in
            transcript.withCString { t in
                slides.withCString { sl in
                    model.withCString { m in
                        routingString.withCString { r in
                            customInstructions.withCString { ci in
                                wantSources
                                    ? whimbrel_llm_summarize_meeting_sourced(handle, meetingId, n, t, sl, m, r, ci, true)
                                    : whimbrel_llm_summarize_meeting(handle, meetingId, n, t, sl, m, r, ci)
                            }
                        }
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeLLMResult(json)
    }

    /// "Re-summarize with Whimbrel": `summarizeMeeting` with no fallback to another model. `routing`
    /// must name Whimbrel as the preferred provider. A failure also carries core's `fallback_reason`
    /// code (see `CoreSummaryFallback`) when it had one. `nil` only on invalid usage.
    func summarizeMeetingPreferred(meetingId: Int64, notes: String, transcript: String, slides: String, model: String, routing: CoreRoutingConfig, customInstructions: String, wantSources: Bool = false) -> (result: Result<CoreMeetingSummary, CoreLLMError>, reason: String?)? {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return nil }
        guard let json = notes.withCString({ n in
            transcript.withCString { t in
                slides.withCString { sl in
                    model.withCString { m in
                        routingString.withCString { r in
                            customInstructions.withCString { ci in
                                wantSources
                                    ? whimbrel_llm_summarize_meeting_preferred_sourced(handle, meetingId, n, t, sl, m, r, ci, true)
                                    : whimbrel_llm_summarize_meeting_preferred(handle, meetingId, n, t, sl, m, r, ci)
                            }
                        }
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let reason = Self.fallbackReason(inEnvelope: Data(String(cString: json).utf8))
        return (decodeLLMResult(json), reason)
    }

    /// The `error.fallback_reason` of a failed forced summary's envelope; nil on success or without one.
    static func fallbackReason(inEnvelope data: Data) -> String? {
        struct Envelope: Decodable {
            struct Failure: Decodable {
                let reason: String?
                enum CodingKeys: String, CodingKey { case reason = "fallback_reason" }
            }
            let error: Failure?
        }
        return (try? JSONDecoder().decode(Envelope.self, from: data))?.error?.reason
    }

    /// The notice behind the meeting's stored summary (see `CoreSummaryFallback`), or nil when
    /// there is none, the summary has since been replaced by another provider's, or on a failed read.
    func summaryFallback(meetingId: Int64) -> CoreSummaryFallback? {
        guard let json = whimbrel_meeting_summary_fallback(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return Self.summaryFallback(inEnvelope: Data(String(cString: json).utf8))
    }

    /// Whether a summary of this meeting would be refused now: it involves a client excluded from
    /// hosted models and no local model is available. Recomputed by core on each call, so it is
    /// false again once a local model is on. Reads only; nothing is sent.
    func summaryRefusedForExclusion(meetingId: Int64, model: String, routing: CoreRoutingConfig) -> Bool {
        guard let routingJSON = try? JSONEncoder().encode(routing),
              let routingString = String(data: routingJSON, encoding: .utf8) else { return false }
        return model.withCString { m in
            routingString.withCString { r in
                whimbrel_meeting_summary_refused_for_exclusion(handle, meetingId, m, r) == 1
            }
        }
    }

    static func summaryFallback(inEnvelope data: Data) -> CoreSummaryFallback? {
        struct Envelope: Decodable { let data: CoreSummaryFallback? }
        return (try? JSONDecoder().decode(Envelope.self, from: data))?.data
    }

    /// Speaker names: the `{"ok","data"}` envelope's data, nil (logged) on a store error or NULL.
    private func speakerNamesResult<T: Decodable>(_ json: UnsafeMutablePointer<CChar>?) -> T? {
        guard let json else { return nil }
        defer { whimbrel_core_free_string(json) }
        switch CoreLLMEnvelope<T>.result(json) {
        case .success(let value): return value
        case .failure(let error):
            Self.log.error("speaker names: \(String(describing: error), privacy: .public)")
            return nil
        }
    }

    /// The meeting's invitees with their emails, for naming its speakers.
    @discardableResult
    func setMeetingAttendeeDetails(meetingId: Int64, attendees: [CoreAttendee]) -> Bool {
        guard let data = try? JSONEncoder().encode(attendees), let json = String(data: data, encoding: .utf8),
              let out = json.withCString({ whimbrel_set_meeting_attendee_details(handle, meetingId, $0) }) else { return false }
        defer { whimbrel_core_free_string(out) }
        let ok = String(cString: out).hasPrefix(#"{"ok":true"#)
        if !ok { Self.log.error("meeting \(meetingId): attendee details not stored") }
        return ok
    }

    /// Limited Use: states which calendar a calendar-started meeting came from, "google" or
    /// "other". Without it core infers the source from the synced events (an unknown one
    /// counts as Google), so a failure here only costs exactness, never leaks.
    @discardableResult
    func setMeetingCalendarSource(meetingId: Int64, source: String) -> Bool {
        source.withCString { whimbrel_memory_set_meeting_calendar_source(handle, meetingId, $0) }
    }

    /// Names the meeting's unnamed speakers from `voices`; nil on failure (the summary goes on).
    /// Holds the store across a model call: slow lane only.
    func assignMeetingSpeakers(meetingId: Int64, voices: [CoreVoice], model: String, routing: CoreRoutingConfig, remember: Bool) -> [CoreMeetingSpeaker]? {
        guard let voicesData = try? JSONEncoder().encode(voices), let voicesJSON = String(data: voicesData, encoding: .utf8),
              let routingData = try? JSONEncoder().encode(routing), let routingJSON = String(data: routingData, encoding: .utf8) else { return nil }
        defer { Self.afterGovernedCall?() }
        return speakerNamesResult(voicesJSON.withCString { v in
            model.withCString { m in
                routingJSON.withCString { r in whimbrel_assign_meeting_speakers(handle, meetingId, v, m, r, remember) }
            }
        })
    }

    func meetingSpeakers(meetingId: Int64) -> [CoreMeetingSpeaker]? {
        speakerNamesResult(whimbrel_meeting_speakers(handle, meetingId))
    }

    /// Mike names a speaker (confirmed). Returns the meeting's speakers.
    func setMeetingSpeaker(meetingId: Int64, speakerId: Int, name: String, email: String?) -> [CoreMeetingSpeaker]? {
        let out = name.withCString { n in
            email.map { $0.withCString { e in whimbrel_set_meeting_speaker(handle, meetingId, Int32(speakerId), n, e) } }
                ?? whimbrel_set_meeting_speaker(handle, meetingId, Int32(speakerId), n, nil)
        }
        return speakerNamesResult(out)
    }

    /// Confirms a guessed speaker as the person it was shown as (never re-resolved by name).
    func confirmMeetingSpeaker(meetingId: Int64, speakerId: Int, personKey: String) -> [CoreMeetingSpeaker]? {
        personKey.withCString { speakerNamesResult(whimbrel_confirm_meeting_speaker(handle, meetingId, Int32(speakerId), $0)) }
    }

    /// Confirms every guessed speaker of the meeting as the person it was shown as.
    func confirmAllMeetingGuesses(meetingId: Int64) -> [CoreMeetingSpeaker]? {
        speakerNamesResult(whimbrel_confirm_all_meeting_guesses(handle, meetingId))
    }

    /// The meeting's invitees with their emails (names only when none were stored).
    func meetingAttendeeDetails(meetingId: Int64) -> [CoreAttendee]? {
        speakerNamesResult(whimbrel_meeting_attendee_details(handle, meetingId))
    }

    // MARK: - Meeting recap (core renders; the page only shows and sends)

    /// Who the meeting's recap can go to: invitees with a usable address, minus `selfEmails`.
    func recapRecipients(meetingId: Int64, selfEmails: [String]) -> [CoreAttendee]? {
        guard let data = try? JSONEncoder().encode(selfEmails), let json = String(data: data, encoding: .utf8) else { return nil }
        return json.withCString { speakerNamesResult(whimbrel_meeting_recap_recipients(handle, meetingId, $0)) }
    }

    /// Records a recap send (device-local, no addresses).
    @discardableResult
    func recordRecapSent(meetingId: Int64, recipientCount: Int, nowUnixMs: Int64) -> Bool {
        let ok: Bool? = speakerNamesResult(whimbrel_meeting_record_recap_sent(handle, meetingId, Int64(recipientCount), nowUnixMs))
        return ok ?? false
    }

    /// The meeting's last recap send, or nil.
    func recapSent(meetingId: Int64) -> CoreRecapSent? {
        guard let json = whimbrel_meeting_recap_sent(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        if case .success(let value) = CoreLLMEnvelope<CoreRecapSent>.result(json) { return value }
        return nil
    }

    /// Stores a thumbs answer ("up" or "down") about the meeting's summary, with the model, provider, prompt version,
    /// meeting length and language the core reads from the meeting (device-local, no note or transcript text), and
    /// returns the text of the optional email about it. Nil when the meeting does not exist or the core fails.
    func recordSummaryFeedback(meetingId: Int64, rating: String, nowUnixMs: Int64, app: String) -> CoreSummaryFeedbackEmail? {
        let stored: CoreSummaryFeedbackRow? = rating.withCString { speakerNamesResult(whimbrel_summary_feedback_record(handle, meetingId, $0, nowUnixMs)) }
        guard let stored else { return nil }
        return app.withCString { speakerNamesResult(whimbrel_summary_feedback_email(handle, stored.id, $0)) }
    }

    /// The recap text in `format` ("plain", "markdown", "slack" or "email"); nil on a bad argument.
    static func recapRender(_ summary: CoreRecapSummary, labels: CoreRecapLabels, format: String) -> String? {
        guard let s = try? JSONEncoder().encode(summary), let sJSON = String(data: s, encoding: .utf8),
              let l = try? JSONEncoder().encode(labels), let lJSON = String(data: l, encoding: .utf8) else { return nil }
        let out = sJSON.withCString { sc in lJSON.withCString { lc in format.withCString { fc in whimbrel_recap_render(sc, lc, fc) } } }
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        if case .success(let text) = CoreLLMEnvelope<String>.result(out) { return text }
        return nil
    }

    /// The mail-app draft for `to`; nil on a bad argument.
    static func recapMailto(to: [String], subject: String, body: String, pasteHint: String) -> CoreMailtoDraft? {
        guard let t = try? JSONEncoder().encode(to), let tJSON = String(data: t, encoding: .utf8) else { return nil }
        let out = tJSON.withCString { tc in
            subject.withCString { sc in body.withCString { bc in pasteHint.withCString { hc in whimbrel_recap_mailto(tc, sc, bc, hc) } } }
        }
        guard let out else { return nil }
        defer { whimbrel_core_free_string(out) }
        if case .success(let draft) = CoreLLMEnvelope<CoreMailtoDraft>.result(out) { return draft }
        return nil
    }

    /// Raw transcript labels as shown, in the same order.
    func displayLabels(meetingId: Int64, labels: [String]) -> [CoreDisplayLabel]? {
        guard let data = try? JSONEncoder().encode(labels), let json = String(data: data, encoding: .utf8) else { return nil }
        return json.withCString { speakerNamesResult(whimbrel_display_labels(handle, meetingId, $0)) }
    }

    func voicePeople() -> [CoreVoicePerson]? {
        speakerNamesResult(whimbrel_voice_people(handle))
    }

    /// Forgets one person's voice; returns who is left.
    func forgetVoice(personKey: String) -> [CoreVoicePerson]? {
        personKey.withCString { speakerNamesResult(whimbrel_forget_voice(handle, $0)) }
    }

    /// Most recent meetings, newest first.
    /// `recentMeetings` for display: copies of one call collapse into one entry whose
    /// `alsoRecorded` lists the others.
    func recentMeetingsGrouped(limit: Int = 20) -> [CoreMeeting] {
        guard let json = whimbrel_meetings_recent_grouped(handle, limit) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Meetings after grouping copies, over every meeting (no list cap); nil on failure.
    func groupedMeetingCount() -> Int? {
        let n = whimbrel_meetings_grouped_count(handle)
        return n < 0 ? nil : Int(n)
    }

    func recentMeetings(limit: Int = 20) -> [CoreMeeting] {
        guard let json = whimbrel_memory_recent_meetings(handle, limit) else {
            Self.log.log("recentMeetings: FFI call returned nil")
            return []
        }
        defer { whimbrel_core_free_string(json) }
        let result: [CoreMeeting]? = decode(json)
        if result == nil {
            let raw = String(cString: json)
            Self.log.log("recentMeetings: decode FAILED, raw json prefix: \(String(raw.prefix(500)), privacy: .private)")
        } else {
            Self.log.log("recentMeetings: decoded \(result?.count ?? -1, privacy: .public) meetings")
        }
        return result ?? []
    }

    /// Captures per device over `[start, end)`, busiest first. Empty on any failure.
    func captureActivityByDevice(startUnixMs: Int64, endUnixMs: Int64) -> [CoreDeviceActivity] {
        guard let json = whimbrel_memory_capture_activity_by_device(handle, startUnixMs, endUnixMs) else { return [] }
        defer { whimbrel_core_free_string(json) }
        let result: [CoreDeviceActivity]? = decode(json)
        return result ?? []
    }

    /// Fetches one meeting by id, fresh from the store — used by the per-meeting
    /// detail window instead of relying on a value passed in at window-open time.
    /// Returns nil if the meeting doesn't exist or on any DB error (indistinguishable,
    /// matching this file's existing null-on-any-failure convention).
    func getMeeting(id: Int64) -> CoreMeeting? {
        guard let json = whimbrel_memory_get_meeting(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Fetches one capture item by id, fresh from the store — used by the per-item
    /// detail window instead of relying on a value passed in at window-open time
    /// (matches `getMeeting`'s exact rationale/pattern). Returns nil if the item
    /// doesn't exist or on any DB error.
    func getCaptureItem(id: Int64) -> CoreCaptureItem? {
        guard let json = whimbrel_memory_get_capture_item(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// One transcript segment by id (a `transcript` citation), with its meeting's id and title.
    func getTranscriptSegment(id: Int64) -> CoreMeetingTranscriptSegment? {
        guard let json = whimbrel_memory_get_transcript_segment(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// A page of a meeting's transcript, ordered by start time — the source of truth for
    /// transcript display on any device. `transcript_segment` rows sync independently of
    /// a meeting's own `transcriptPath` (a local file path that never transfers between
    /// devices), so a device that only ever pulled this meeting via sync still has real
    /// transcript content available here even with no local file. Returns nil on a
    /// null/invalid handle or a DB error.
    func getTranscriptSegmentsPage(meetingId: Int64, offset: Int, limit: Int) -> CoreTranscriptSegmentsPage? {
        guard let json = whimbrel_memory_get_transcript_segments_page(handle, meetingId, offset, limit) else {
            return nil
        }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Screen captures older than `cutoffUnixMs` (what retention at that cutoff deletes), and
    /// the bytes of text they hold. Call on `accessQueue`.
    func capturesOlderThan(cutoffUnixMs: Int64) -> (count: Int64, textBytes: Int64)? {
        guard let out = whimbrel_captures_older_than_json(handle, cutoffUnixMs) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Reply: Decodable { let count: Int64; let text_bytes: Int64 }
        guard let r = try? JSONDecoder().decode(Reply.self, from: Data(String(cString: out).utf8)) else { return nil }
        return (r.count, r.text_bytes)
    }

    /// The database file's size and the space deletes left free inside it.
    func dbSpace() -> CoreDbSpace? {
        guard let out = whimbrel_store_space_json(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CoreDbSpace.self, from: Data(String(cString: out).utf8))
    }

    /// Whether core would find a compaction worth it now (two pragmas, no rewrite). Call on `accessQueue`.
    func worthCompacting() -> Bool {
        whimbrel_store_worth_compacting(handle)
    }

    /// Compacts the database when core says it's worth it (or `forced`) and the volume can hold
    /// the rewrite. Holds the store for the whole rewrite: call on `accessQueue`, never on main.
    func compact(volumeFreeBytes: Int64, forced: Bool) -> CoreCompactResult? {
        guard let out = whimbrel_store_compact(handle, volumeFreeBytes, forced) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CoreCompactResult.self, from: Data(String(cString: out).utf8))
    }

    /// FR-MEM-4: per-data-class retention sweep plus file cleanup (core/api::retention,
    /// M3.0 Task 2). `nil` for a day count means "keep that class forever." After the
    /// rows are deleted, each deleted meeting's audio (both mic/system siblings inside
    /// `recordingsDir`) and transcript files are removed best-effort. Returns nil on a
    /// DB error.
    /// `mediaDir` (default: the media folder in Settings) holds audio media retention moved.
    func applyRetention(captureItemDays: Int?, meetingDays: Int?, conversationDays: Int?, nowUnixMs: Int64, recordingsDir: URL,
                        mediaDir: URL = MediaSettings.currentFolderURL()) -> CoreRetentionResult? {
        // Skipped while a client delete runs (not a failure); the next run sweeps.
        guard whimbrel_client_job_begin() else {
            return CoreRetentionResult(captureItemsDeleted: 0, meetingsDeleted: 0, deletedMeetingFiles: [], conversationsDeleted: 0, skippedForClientDelete: true)
        }
        defer { whimbrel_client_job_end() }
        guard let json = recordingsDir.path.withCString({ dir in
            mediaDir.path.withCString { media in
                whimbrel_retention_apply(
                    handle, Int64(captureItemDays ?? -1), Int64(meetingDays ?? -1), Int64(conversationDays ?? -1), nowUnixMs, dir, media
                )
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Finds recording files in `recordingsDir` and, when non-nil, `mediaAudioDir` (the
    /// media folder's `Audio`) that no meeting row claims, directly or via the mic/system
    /// sibling rule (core/api::retention::scan_orphans_in). `liveWriteURLs`
    /// are the files a currently-active recording is writing right now, snapshotted by
    /// the caller on the main actor before hopping to `accessQueue`. Deletes nothing:
    /// pass `orphaned` to `deleteOrphanedRecordings` after any confirmation. Returns
    /// nil on a DB error.
    func scanOrphanedRecordings(recordingsDir: URL, mediaAudioDir: URL?, excluding liveWriteURLs: Set<URL>) -> CoreOrphanScan? {
        guard let excludedData = try? JSONEncoder().encode(liveWriteURLs.map(\.path)),
              let json = recordingsDir.path.withCString({ dir in
                  Self.withOptionalCString(mediaAudioDir?.path) { media in
                      String(decoding: excludedData, as: UTF8.self).withCString { excluded in
                          whimbrel_retention_scan_orphans(handle, dir, media, excluded)
                      }
                  }
              }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Permanently deletes `paths` (normally a `CoreOrphanScan.orphaned` array). Returns
    /// how many files were actually removed.
    static func deleteOrphanedRecordings(_ paths: [String]) -> Int {
        guard let data = try? JSONEncoder().encode(paths) else { return 0 }
        for path in paths { RecordingPausedSpans.remove(forAudioPath: path) }
        return Int(String(decoding: data, as: UTF8.self).withCString { whimbrel_retention_delete_orphans($0) })
    }

    /// Best-effort deletion of one meeting's on-disk files after its row is gone: the
    /// audio's mic/system siblings, the transcript and, when `snapshotsDir` is non-nil, the
    /// marked snapshot folder. Only Whimbrel-named files inside `recordingsDir` or `mediaDir`
    /// (default: the media folder in Settings) go, never through a symlink.
    /// A missing file is never an error (it may already be gone, or never existed for a
    /// mic-only degraded session, FR-MTG-10).
    static func deleteMeetingFiles(audioPath: String?, transcriptPath: String?, snapshotsDir: String?, recordingsDir: URL,
                                   mediaDir: URL = MediaSettings.currentFolderURL()) {
        // The paused-stretches file goes with the audio it describes.
        if let audioPath { RecordingPausedSpans.remove(forAudioPath: audioPath, root: recordingsDir) }
        recordingsDir.path.withCString { dir in
            withOptionalCString(audioPath) { audio in
                withOptionalCString(transcriptPath) { transcript in
                    withOptionalCString(snapshotsDir) { snaps in
                        mediaDir.path.withCString { whimbrel_retention_delete_meeting_files(audio, transcript, snaps, dir, $0) }
                    }
                }
            }
        }
    }

    /// Best-effort deletion of every part's on-disk files (audio siblings, transcripts) and the
    /// guarded snapshot folder, from `deleteMeetingReturningFiles`. Only files inside
    /// `recordingsDir` or `mediaDir` (default: the media folder in Settings) go, never through a symlink.
    static func deleteAllMeetingFiles(_ files: CoreDeletedMeetingFiles, recordingsDir: URL,
                                      mediaDir: URL = MediaSettings.currentFolderURL()) {
        guard let data = try? JSONEncoder().encode(files) else { return }
        for path in files.audioPaths + [files.audioPath].compactMap({ $0 }) { RecordingPausedSpans.remove(forAudioPath: path, root: recordingsDir) }
        String(decoding: data, as: UTF8.self).withCString { json in
            recordingsDir.path.withCString { rec in
                mediaDir.path.withCString { whimbrel_retention_delete_all_meeting_files(json, rec, $0) }
            }
        }
    }

    private static func withOptionalCString<R>(_ value: String?, _ body: (UnsafePointer<CChar>?) -> R) -> R {
        guard let value else { return body(nil) }
        return value.withCString { body($0) }
    }

    /// Mirrors Rust's `DuplicateMeetingGroup` — JSON keys are exact Rust field names
    /// (this file's `decode` uses a plain `JSONDecoder()`, no snake_case conversion).
    struct DuplicateMeetingGroup: Decodable {
        let deviceId: String
        let title: String
        let startUnixMs: Int64
        let endUnixMs: Int64?
        /// Sorted ascending by id — the last entry is the one to KEEP.
        let meetingIds: [Int64]

        enum CodingKeys: String, CodingKey {
            case deviceId = "device_id"
            case title
            case startUnixMs = "start_unix_ms"
            case endUnixMs = "end_unix_ms"
            case meetingIds = "meeting_ids"
        }
    }

    /// Peer-sourced meeting rows still duplicated from before the sync fix in
    /// docs/superpowers/specs/2026-08-05-sync-meeting-duplication-fix-design.md.
    /// `ownDeviceId` excludes this device's own meetings, which cannot self-duplicate.
    /// Returns nil on a DB error.
    func findDuplicateMeetingGroups(ownDeviceId: String) -> [DuplicateMeetingGroup]? {
        guard let json = ownDeviceId.withCString({ whimbrel_memory_find_duplicate_meeting_groups(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// One meeting with no recorded audio at all (id, title, start time) — for the
    /// Settings "Clean Up Meetings Without Audio" scan/confirm flow.
    struct MeetingWithoutAudioSummary: Decodable, Identifiable {
        let id: Int64
        let title: String
        let startUnixMs: Int64

        enum CodingKeys: String, CodingKey {
            case id, title
            case startUnixMs = "start_unix_ms"
        }
    }

    /// This device's own meetings with no recorded audio at all — excludes meetings still
    /// actively recording (their audio_path legitimately hasn't been stamped yet) and
    /// meetings synced from other devices (they never have local audio). Returns nil on a
    /// DB error.
    func findMeetingsWithoutAudio(ownDeviceId: String) -> [MeetingWithoutAudioSummary]? {
        guard let json = ownDeviceId.withCString({ whimbrel_memory_find_meetings_without_audio(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    struct ConversationSummary: Decodable, Identifiable {
        let id: Int64
        let title: String
        let starred: Bool
        let updatedAtUnixMs: Int64

        enum CodingKeys: String, CodingKey {
            case id, title, starred
            case updatedAtUnixMs = "updated_at_unix_ms"
        }
    }

    struct ConversationExchangeRow: Decodable, Identifiable {
        let id: Int64
        let query: String
        let answer: String
        let citationsJson: String
        let createdAtUnixMs: Int64
        let model: String?

        enum CodingKeys: String, CodingKey {
            case id, query, answer, model
            case citationsJson = "citations_json"
            case createdAtUnixMs = "created_at_unix_ms"
        }
    }

    struct ConversationDetail: Decodable {
        let id: Int64
        let title: String
        let starred: Bool
        let createdAtUnixMs: Int64
        let updatedAtUnixMs: Int64
        let exchanges: [ConversationExchangeRow]

        enum CodingKeys: String, CodingKey {
            case id, title, starred, exchanges
            case createdAtUnixMs = "created_at_unix_ms"
            case updatedAtUnixMs = "updated_at_unix_ms"
        }
    }

    /// FR-CHAT-6: creates a new conversation, returning its id, or nil on a null
    /// handle/DB error. `{"id": ...}` is decoded via a private helper struct rather than
    /// a full model type, since this is the only place that specific shape is needed.
    /// A Find conversation is made with its kept filters (`findFilter`) in the same write.
    func createConversation(firstQuery: String, findFilter: CoreSavedFindFilter? = nil) -> Int64? {
        let made: UnsafeMutablePointer<CChar>?
        if let findFilter, let data = try? JSONEncoder().encode(findFilter) {
            made = firstQuery.withCString { q in
                String(decoding: data, as: UTF8.self).withCString { f in whimbrel_conversations_create_with_find_filter(handle, q, f) }
            }
        } else {
            made = firstQuery.withCString { whimbrel_conversations_create(handle, $0) }
        }
        guard let json = made else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct IdResponse: Decodable { let id: Int64 }
        let response: IdResponse? = decode(json)
        return response?.id
    }

    func appendConversationExchange(conversationId: Int64, query: String, answer: String, citationsJson: String, model: String?) -> Bool {
        query.withCString { q in
            answer.withCString { a in
                citationsJson.withCString { c in
                    guard let model else { return whimbrel_conversations_append_exchange(handle, conversationId, q, a, c, nil) }
                    return model.withCString { m in whimbrel_conversations_append_exchange(handle, conversationId, q, a, c, m) }
                }
            }
        }
    }

    func listConversations() -> [ConversationSummary]? {
        guard let json = whimbrel_conversations_list(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    func getConversation(id: Int64) -> ConversationDetail? {
        guard let json = whimbrel_conversations_get(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    func renameConversation(id: Int64, newTitle: String) -> Bool {
        newTitle.withCString { whimbrel_conversations_rename(handle, id, $0) }
    }

    func setConversationTitleIfPlaceholder(id: Int64, generatedTitle: String) -> Bool {
        generatedTitle.withCString { whimbrel_conversations_set_title_if_placeholder(handle, id, $0) }
    }

    func setConversationStarred(id: Int64, starred: Bool) -> Bool {
        whimbrel_conversations_set_starred(handle, id, starred)
    }

    func deleteConversation(id: Int64) -> Bool {
        whimbrel_conversations_delete(handle, id)
    }

    /// The Find filters an everything conversation was asked under; nil when it has none, is scoped to a topic or meeting, or on failure.
    func conversationFindFilter(_ conversationId: Int64) -> CoreSavedFindFilter? {
        guard let json = whimbrel_conversation_find_filter(handle, conversationId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Sets what a conversation's Ask answers from. False on a DB error.
    func setConversationScope(_ conversationId: Int64, scope: CoreConversationScope) -> Bool {
        guard let data = try? JSONEncoder().encode(scope) else { return false }
        return String(decoding: data, as: UTF8.self).withCString { whimbrel_conversation_set_scope(handle, conversationId, $0) }
    }

    /// A conversation's scope; `.everything` for an unknown conversation, an older row, or on failure.
    func conversationScope(_ conversationId: Int64) -> CoreConversationScope {
        guard let json = whimbrel_conversation_scope(handle, conversationId) else { return .everything }
        defer { whimbrel_core_free_string(json) }
        let scope: CoreConversationScope? = decode(json)
        return scope ?? .everything
    }

    /// The scope a conversation's next question is asked with: a merged topic followed to the topic it became, and
    /// a topic or meeting that no longer exists read as `.everything`. Nil on failure (callers keep the stored
    /// scope: a failed read never widens it).
    func conversationResolvedScope(_ conversationId: Int64) -> CoreConversationScope? {
        guard let json = whimbrel_conversation_resolved_scope(handle, conversationId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Links a conversation to a topic, or clears the link when `topicId` is nil. `byUser` records
    /// that the user chose it, so the automatic link never changes it again.
    func setConversationTopic(_ conversationId: Int64, topicId: Int64?, byUser: Bool) -> Bool {
        whimbrel_conversation_set_topic(handle, conversationId, topicId ?? -1, byUser)
    }

    /// A conversation's topic link; no topic, not set by the user, on failure.
    func conversationTopic(_ conversationId: Int64) -> CoreConversationTopic {
        topicJSON(whimbrel_conversation_topic(handle, conversationId)) ?? CoreConversationTopic(topic: nil, setByUser: false)
    }

    /// Attaches a conversation to the topic most of its cited items belong to, unless the user already
    /// chose one. The linked topic, or nil when there is none (or on failure).
    func autoTopic(conversationId: Int64) -> TopicRef? {
        let linked: TopicRef?? = topicJSON(whimbrel_conversation_auto_topic(handle, conversationId))
        return linked ?? nil
    }

    /// Whether a saved exchange touches an excluded client's material (its question, answer, scope or a cited row), so
    /// its generated title must stay on this Mac. Core's rule (`exchange_touches_excluded_client`), which fails closed:
    /// true when anything cannot be read or encoded. Call on `CoreMemoryStore.accessQueue`.
    func exchangeTouchesExcludedClient(
        scope: CoreConversationScope, query: String, answer: String, citedSources: [CoreCitedSource]
    ) -> Bool {
        guard let scopeData = try? JSONEncoder().encode(scope), let citedData = try? JSONEncoder().encode(citedSources) else { return true }
        return String(decoding: scopeData, as: UTF8.self).withCString { scopeJson in
            query.withCString { q in
                answer.withCString { a in
                    String(decoding: citedData, as: UTF8.self).withCString { cited in
                        whimbrel_conversation_exchange_touches_excluded_client(handle, scopeJson, q, a, cited)
                    }
                }
            }
        }
    }

    /// The ids of a conversation's exchanges answered on this Mac from an excluded client's material (stored
    /// `local_only`); empty on failure.
    func localOnlyExchangeIds(conversationId: Int64) -> Set<Int64> {
        guard let json = whimbrel_conversation_local_only_exchanges(handle, conversationId) else { return [] }
        defer { whimbrel_core_free_string(json) }
        let ids: [Int64]? = decode(json)
        return Set(ids ?? [])
    }

    /// The live topics a conversation's stored citations belong to, each once in first-cited order; empty on
    /// failure.
    func conversationCitedTopics(_ conversationId: Int64) -> [TopicRef] {
        topicJSON(whimbrel_conversation_cited_topics(handle, conversationId)) ?? []
    }

    /// Every conversation as a Conversations list row, starred first then most recently updated, with its topic
    /// and the first line of its latest answer, in one call. Nil on failure.
    func conversationRows() -> [CoreConversationRow]? {
        guard let json = whimbrel_conversation_rows(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? CoreConversationRow.decodeList(Data(String(cString: json).utf8))
    }

    /// The conversations linked to a topic; empty on failure.
    func topicConversations(topicId: Int64) -> [ConversationSummary] {
        guard let json = whimbrel_topic_conversations(handle, topicId) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return decode(json) ?? []
    }

    /// Returns the generated title on success, or nil on any failure (provider
    /// failure, spend cap, malformed response) — the caller's job is to leave the
    /// existing placeholder title untouched on nil, never retry.
    func generateConversationTitle(model: String, query: String, answer: String, routing: CoreRoutingConfig) -> String? {
        guard let routingJson = try? JSONEncoder().encode(routing), let routingJsonString = String(data: routingJson, encoding: .utf8) else { return nil }
        guard let json = whimbrel_llm_generate_conversation_title(handle, model, query, answer, routingJsonString) else { return nil }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        struct Envelope: Decodable { let ok: Bool; let data: TitleData?; struct TitleData: Decodable { let title: String } }
        guard let envelope: Envelope = decode(json), envelope.ok, let title = envelope.data?.title else { return nil }
        return title
    }

    static var coreVersion: String {
        guard let ptr = whimbrel_core_version() else { return "unknown" }
        let version = String(cString: ptr)
        whimbrel_core_free_string(UnsafeMutablePointer(mutating: ptr))
        return version
    }

    /// Encrypts already-serialized payload bytes under the group key. `aad`
    /// (e.g. "account_id||device_id||sequence_number") is authenticated but
    /// not encrypted, and must be supplied unchanged to
    /// `decryptSyncPayload` for this same ciphertext. Returns the ciphertext's
    /// base64 encoding, or nil on malformed input.
    static func encryptSyncPayload(groupKeyBase64: String, plaintextBase64: String, aad: String) -> String? {
        guard let json = groupKeyBase64.withCString({ key in
            plaintextBase64.withCString { plaintext in
                aad.withCString { aad in
                    whimbrel_sync_encrypt_payload(key, plaintext, aad)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Response: Decodable {
            let ciphertextBase64: String
            enum CodingKeys: String, CodingKey { case ciphertextBase64 = "ciphertext_base64" }
        }
        let data = Data(String(cString: json).utf8)
        let response: Response? = try? JSONDecoder().decode(Response.self, from: data)
        return response?.ciphertextBase64
    }

    /// Decrypts a blob produced by `encryptSyncPayload`. `aad` must exactly
    /// match what was passed to `encryptSyncPayload` for this blob. Returns
    /// the plaintext's base64 encoding, or nil on malformed input or a
    /// decrypt failure.
    static func decryptSyncPayload(groupKeyBase64: String, ciphertextBase64: String, aad: String) -> String? {
        guard let json = groupKeyBase64.withCString({ key in
            ciphertextBase64.withCString { ciphertext in
                aad.withCString { aad in
                    whimbrel_sync_decrypt_payload(key, ciphertext, aad)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Response: Decodable {
            let plaintextBase64: String
            enum CodingKeys: String, CodingKey { case plaintextBase64 = "plaintext_base64" }
        }
        let data = Data(String(cString: json).utf8)
        let response: Response? = try? JSONDecoder().decode(Response.self, from: data)
        return response?.plaintextBase64
    }

    /// One field of a settings-sync push/pull payload — mirrors
    /// `core/sync-engine::SettingsField`'s JSON shape exactly (snake_case
    /// on the wire via `CodingKeys`, camelCase in Swift).
    struct SyncSettingsField: Codable {
        let value: String
        let updatedAtUnixMs: Int64
        let isDeleted: Bool

        enum CodingKeys: String, CodingKey {
            case value
            case updatedAtUnixMs = "updated_at_unix_ms"
            case isDeleted = "is_deleted"
        }
    }

    /// One local setting with its "last locally modified" timestamp, as gathered for
    /// `syncSettingsIteration` (`api::sync_ops::coordinators::LocalField`).
    struct SyncLocalField: Codable {
        let value: String
        let updatedAtUnixMs: Int64

        enum CodingKeys: String, CodingKey {
            case value
            case updatedAtUnixMs = "updated_at_unix_ms"
        }
    }

    /// One provider API key as this device sees it. `key` is only consulted while
    /// `syncEnabled` is true; the core decides what (if anything) to push and with
    /// which timestamp — see `whimbrel_sync_settings_iteration` in whimbrel_core.h.
    struct SyncApiKeyState: Codable {
        let fieldKey: String
        let syncEnabled: Bool
        let key: String?
        let keyUpdatedAtUnixMs: Int64
        let toggleUpdatedAtUnixMs: Int64

        enum CodingKeys: String, CodingKey {
            case fieldKey = "field_key"
            case syncEnabled = "sync_enabled"
            case key
            case keyUpdatedAtUnixMs = "key_updated_at_unix_ms"
            case toggleUpdatedAtUnixMs = "toggle_updated_at_unix_ms"
        }
    }

    /// Everything the shell gathers for one settings-sync iteration.
    struct SyncLocalSettings: Codable {
        var fields: [String: SyncLocalField] = [:]
        var apiKeys: [SyncApiKeyState] = []
        var hiddenEpisodeMarks: [String: SyncSettingsField] = [:]

        enum CodingKeys: String, CodingKey {
            case fields
            case apiKeys = "api_keys"
            case hiddenEpisodeMarks = "hidden_episode_marks"
        }
    }

    struct SyncSettingsIteration: Codable {
        let pushedCount: Int
        let pulled: [String: SyncSettingsField]

        enum CodingKeys: String, CodingKey {
            case pushedCount = "pushed_count"
            case pulled
        }
    }

    /// One pulled field the shell should apply (`whimbrel_sync_settings_apply_plan`).
    struct SyncPulledField: Codable {
        let fieldKey: String
        let value: String
        let updatedAtUnixMs: Int64
        let isDeleted: Bool

        enum CodingKeys: String, CodingKey {
            case fieldKey = "field_key"
            case value
            case updatedAtUnixMs = "updated_at_unix_ms"
            case isDeleted = "is_deleted"
        }
    }

    struct SyncSettingsApplyPlan: Codable {
        let fields: [SyncPulledField]
        let hiddenEpisodeMarks: [String: SyncSettingsField]

        enum CodingKeys: String, CodingKey {
            case fields
            case hiddenEpisodeMarks = "hidden_episode_marks"
        }
    }

    /// One settings-sync iteration: the core plans the push from `local` (including
    /// the API-key tombstone timestamp rule), runs the round trip against the
    /// account's Turso data-plane database and returns the pulled delta. Blocking
    /// network call — run it off the main actor. Returns nil on malformed input or a
    /// sync failure (network error, wrong group key, etc. — no detail, matching the
    /// Rust side).
    static func syncSettingsIteration(
        tursoURL: String,
        tursoToken: String,
        groupKeyBase64: String,
        local: SyncLocalSettings
    ) -> SyncSettingsIteration? {
        guard let localData = try? JSONEncoder().encode(local),
              let localJSON = String(data: localData, encoding: .utf8) else {
            return nil
        }
        guard let json = tursoURL.withCString({ url in
            tursoToken.withCString { token in
                groupKeyBase64.withCString { key in
                    localJSON.withCString { local in
                        whimbrel_sync_settings_iteration(url, token, key, local)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(SyncSettingsIteration.self, from: Data(String(cString: json).utf8))
    }

    /// Pure: filters a pulled delta down to what should be applied, given this
    /// device's per-field timestamps read AFTER the round trip and its API-key sync
    /// toggles. Returns nil on malformed input.
    static func syncSettingsApplyPlan(
        pulled: [String: SyncSettingsField],
        localTimestamps: [String: Int64],
        apiKeySyncEnabled: [String: Bool]
    ) -> SyncSettingsApplyPlan? {
        guard let pulledData = try? JSONEncoder().encode(pulled),
              let pulledJSON = String(data: pulledData, encoding: .utf8),
              let timestampsData = try? JSONEncoder().encode(localTimestamps),
              let timestampsJSON = String(data: timestampsData, encoding: .utf8),
              let togglesData = try? JSONEncoder().encode(apiKeySyncEnabled),
              let togglesJSON = String(data: togglesData, encoding: .utf8) else {
            return nil
        }
        guard let json = pulledJSON.withCString({ pulled in
            timestampsJSON.withCString { timestamps in
                togglesJSON.withCString { toggles in
                    whimbrel_sync_settings_apply_plan(pulled, timestamps, toggles)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(SyncSettingsApplyPlan.self, from: Data(String(cString: json).utf8))
    }

    /// Runs one content-sync round trip against the account's Turso data-plane
    /// database: pushes this device's unpushed capture_item/meeting/transcript_segment
    /// rows, then pulls and applies any peer devices' new rows directly into this
    /// local store. Unlike `syncSettingsIteration`, there is no delta to apply afterward —
    /// everything happens inside the Rust call. Returns `false` on any sync failure
    /// (network error, wrong group key, etc. — no detail, matching `syncSettingsIteration`).
    func syncContent(tursoURL: String, tursoToken: String, groupKeyBase64: String, deviceId: String) -> Bool {
        tursoURL.withCString { url in
            tursoToken.withCString { token in
                groupKeyBase64.withCString { key in
                    deviceId.withCString { device in
                        whimbrel_sync_content(handle, url, token, key, device)
                    }
                }
            }
        }
    }

    /// After a fresh start: every local row (and skin) goes up again to the new, empty sync
    /// database. Call on `accessQueue`.
    @discardableResult
    func resetSyncPushCursor() -> Bool {
        whimbrel_sync_reset_push_cursor(handle)
    }

    /// Start fresh with this library, first step (`backup::start_fresh`): the push cursor goes to 0, the scan offers every
    /// author's rows and the topic backfills run again. Call on `accessQueue`.
    @discardableResult
    func beginStartFreshRepush() -> Bool { whimbrel_backup_begin_start_fresh(handle) }

    /// Start fresh, second step: queues every row this computer made for the new sync copy. The number queued, or nil on
    /// a failed write. Call on `accessQueue`.
    func republishOwnRows() -> Int? {
        let n = whimbrel_backup_republish_own_rows(handle)
        return n < 0 ? nil : Int(n)
    }

    /// After a sync round, on the round's own queue: ends the Start fresh re-push once everything has gone up. True when it
    /// ended or none was running.
    @discardableResult
    func endStartFreshIfPushed() -> Bool { whimbrel_backup_end_start_fresh_if_pushed(handle) }

    /// A computer that joins a new sync copy made by another computer's Start fresh: every peer is pulled again from the
    /// start. Deletes nothing. Call on `accessQueue`.
    @discardableResult
    func resetSyncPullCursors() -> Bool { whimbrel_sync_reset_pull_cursors(handle) }

    /// Skins Task 16: queues the user skin as `skinsRoot` now holds it (a missing folder sends a deletion).
    /// Call on `accessQueue` with `UserSkinStore.writing` held; see `SkinSync`.
    @discardableResult
    func skinSyncEnqueue(skinsRoot: URL, skinId: String) -> Bool {
        skinsRoot.path.withCString { root in skinId.withCString { whimbrel_skin_sync_enqueue(handle, root, $0) } }
    }

    /// Queues every skin in `skinsRoot` again (`SkinReconcileReport.pushAll`). As `skinSyncEnqueue`.
    @discardableResult
    func skinSyncEnqueueAll(skinsRoot: URL) -> Bool {
        skinsRoot.path.withCString { whimbrel_skin_sync_enqueue_all(handle, $0) }
    }

    /// Writes the skins pulled from other devices into `skinsRoot` and takes the first-run and re-push
    /// flags; nil on a malformed reply. As `skinSyncEnqueue`.
    func skinSyncReconcile(skinsRoot: URL) -> SkinReconcileReport? {
        guard let json = skinsRoot.path.withCString({ whimbrel_skin_sync_reconcile(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? CoreLLMEnvelope<SkinReconcileReport>.result(json).get()
    }

    /// Files of the meetings other devices forgot, deleted here by the last `syncContent`
    /// (taken once, even after a failed round). Delete each with `deleteAllMeetingFiles`.
    static func takeForgottenMeetingFiles() -> [CoreDeletedMeetingFiles] {
        guard let json = whimbrel_sync_take_forgotten_meeting_files() else { return [] }
        defer { whimbrel_core_free_string(json) }
        do {
            return try JSONDecoder().decode([CoreDeletedMeetingFiles].self, from: Data(String(cString: json).utf8))
        } catch {
            // Their rows are gone already; the files stay on disk until the orphan sweep.
            Logger(subsystem: "com.mpointer.kestrel", category: "sync")
                .error("couldn't read the files of meetings forgotten elsewhere (\(strlen(json), privacy: .public) bytes); they stay on disk")
            return []
        }
    }

    /// Why the most recent `syncContent` failed and in which phase; nil if it succeeded.
    static var syncContentHasMoreToPull: Bool { whimbrel_sync_content_more_to_pull() }

    /// What waits in the outbox to be sent (`whimbrel_sync_outbox_backlog`); nil on a store error.
    func outboxBacklog() -> CoreOutboxBacklog? {
        guard let json = whimbrel_sync_outbox_backlog(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreOutboxBacklog.self, from: Data(String(cString: json).utf8))
    }

    /// How far the one-time history indexing (the `kind_tag` backfill) has got, 0 to 99, for "Indexing history: N%".
    /// nil when nothing should show: it has not run, it finished, or there is nothing to count.
    func kindBackfillPercent() -> Int? {
        let percent = whimbrel_sync_kind_backfill_percent(handle)
        return percent >= 0 ? Int(percent) : nil
    }

    static func lastSyncContentError() -> String? {
        guard let msg = whimbrel_sync_content_last_error() else { return nil }
        defer { whimbrel_core_free_string(msg) }
        return String(cString: msg)
    }

    /// FR-MTG-4: on-device transcription via whisper.cpp. Stateless — not tied to a
    /// store handle, so this is a static function rather than an instance method.
    /// `wavPath` must already be 16kHz PCM (see AudioConversion.swift). Returns nil on
    /// a missing/bad model, non-16kHz WAV, or any other whisper.cpp failure.
    /// `transcribeWav` in `language` (a whisper code; nil detects), with the language used.
    static func transcribeWavLang(modelPath: URL, wavPath: URL, language: String?) -> (segments: [CoreTranscriptSegment], language: String?)? {
        struct Result: Decodable { let segments: [CoreTranscriptSegment]; let language: String? }
        guard let json = modelPath.path.withCString({ model in
            wavPath.path.withCString { wav in
                withOptionalCString(language) { whimbrel_transcribe_wav_lang(model, wav, $0) }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        guard let r = try? JSONDecoder().decode(Result.self, from: Data(String(cString: json).utf8)) else { return nil }
        return (r.segments, r.language)
    }

    static func transcribeWav(modelPath: URL, wavPath: URL) -> [CoreTranscriptSegment]? {
        guard let json = modelPath.path.withCString({ model in
            wavPath.path.withCString { wav in
                whimbrel_transcribe_wav(model, wav)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        return try? JSONDecoder().decode([CoreTranscriptSegment].self, from: data)
    }

    /// FR-MTG-4 follow-on: runs speaker diarization on a WAV file alone (no transcript
    /// needed) — call this concurrently with `transcribeWav` on the same file, not
    /// sequentially after it, then combine both results via `labelSpeakers` once both
    /// finish. `expectedSpeakerCount`, when non-nil and positive, forces clustering to
    /// produce exactly that many speakers (e.g. a calendar meeting's known attendee
    /// count) — pass `nil` when no reliable count is known, falling back to
    /// threshold-based auto-clustering. Returns nil on any failure (missing/corrupt
    /// models, sample-rate mismatch, processing failure) — callers must degrade to
    /// their pre-diarization behavior on nil, never lose the transcript over this.
    static func diarizeWavVoices(segmentationModelPath: URL, embeddingModelPath: URL, wavPath: URL, expectedSpeakerCount: Int?) -> CoreDiarization? {
        guard let json = segmentationModelPath.path.withCString({ seg in
            embeddingModelPath.path.withCString { emb in
                wavPath.path.withCString { wav in
                    whimbrel_diarize_wav_voices(seg, emb, wav, Int32(expectedSpeakerCount ?? -1))
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreDiarization.self, from: Data(String(cString: json).utf8))
    }

    /// `diarizeWavVoices` on audio already decoded once by `CoreAudio`, so diarization and whisper
    /// share one buffer instead of each decoding the whole track.
    static func diarizeAudioVoices(segmentationModelPath: URL, embeddingModelPath: URL, audio: CoreAudio, expectedSpeakerCount: Int?) -> CoreDiarization? {
        guard let json = segmentationModelPath.path.withCString({ seg in
            embeddingModelPath.path.withCString { emb in
                whimbrel_diarize_audio_voices(seg, emb, audio.handle, Int32(expectedSpeakerCount ?? -1))
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreDiarization.self, from: Data(String(cString: json).utf8))
    }

    /// Merges transcript segments with speaker segments (from `transcribeWav`/
    /// `diarizeWav`, run concurrently) into one labeled list. Pure/cheap — call only
    /// after both of the above have completed. `transcriptSegmentsJSON`/
    /// `speakerSegmentsJSON` are raw JSON strings (encode the arrays yourself via
    /// `JSONEncoder` before calling this).
    static func labelSpeakers(transcriptSegmentsJSON: String, speakerSegmentsJSON: String) -> [CoreLabeledSegment]? {
        guard let json = transcriptSegmentsJSON.withCString({ t in
            speakerSegmentsJSON.withCString { s in
                whimbrel_label_speakers(t, s)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        return try? JSONDecoder().decode([CoreLabeledSegment].self, from: data)
    }

    /// M3.0 Task 1: the write-time transcript pipeline (core/transcribe::postprocess).
    /// Drops "Me" lines that are bleed-through of a system-audio line, interleaves both
    /// channels chronologically, merges adjacent same-speaker lines. Pass an empty
    /// `systemLines` for a mic-only session (then this is just the same-speaker merge).
    /// Pure, stateless. Returns the merged lines plus how many mic lines survived the
    /// bleed filter (for the caller's diagnostics log); nil only if JSON round-tripping
    /// fails, which would be a bug on either side of the bridge.
    static func postprocessTranscript(micLines: [TranscriptionService.Line], systemLines: [TranscriptionService.Line]) -> (lines: [TranscriptionService.Line], micLinesKept: Int)? {
        guard let micJSON = try? JSONEncoder().encode(micLines),
              let systemJSON = try? JSONEncoder().encode(systemLines),
              let json = String(decoding: micJSON, as: UTF8.self).withCString({ m in
                  String(decoding: systemJSON, as: UTF8.self).withCString { s in
                      whimbrel_transcript_postprocess(m, s)
                  }
              }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        guard let result = try? JSONDecoder().decode(CoreTranscriptPostprocessResult.self, from: data) else { return nil }
        return (lines: result.lines, micLinesKept: result.micLinesKept)
    }

    /// FR-MTG-2: which meeting service a browser address-bar value is on (core's
    /// exact-host check, shared with Windows). Nil when it isn't a meeting URL.
    static func meetingURLProvider(_ address: String) -> MeetingProvider? {
        guard let out = address.withCString({ whimbrel_meeting_url_provider($0) }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return MeetingProvider(rawValue: String(cString: out))
    }

    /// FR-MTG-5: one poll of core's meeting end rules (api::meetings::end_rule), so the
    /// Mac and Windows end meetings by the same rules. Pure, stateless: the caller
    /// carries `state` between polls. Nil only if JSON round-tripping fails, which
    /// would be a bug on either side of the bridge.
    static func evaluateMeetingEnd(_ signals: CoreMeetingEndSignals, state: CoreMeetingEndState) -> (reason: String?, state: CoreMeetingEndState)? {
        guard let signalsJSON = try? JSONEncoder().encode(signals),
              let stateJSON = try? JSONEncoder().encode(state),
              let json = String(decoding: signalsJSON, as: UTF8.self).withCString({ sig in
                  String(decoding: stateJSON, as: UTF8.self).withCString { st in
                      whimbrel_meeting_end_evaluate(sig, st)
                  }
              }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Result: Decodable { let reason: String?; let state: CoreMeetingEndState }
        guard let result = try? JSONDecoder().decode(Result.self, from: Data(String(cString: json).utf8)) else { return nil }
        return (result.reason, result.state)
    }

    /// Parses a flat `"[HH:mm:ss] Speaker: text"`-per-line transcript into display
    /// turns (core/transcribe::postprocess::parse_turns). A line that doesn't match the
    /// expected shape is skipped, not fatal; the caller falls back to rendering `raw`
    /// unparsed when this returns an empty array.
    static func parseTranscriptTurns(from raw: String) -> [TranscriptTurn] {
        guard let json = raw.withCString({ whimbrel_transcript_parse_turns($0) }) else { return [] }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        return (try? JSONDecoder().decode([TranscriptTurn].self, from: data)) ?? []
    }

    /// M3.0 Task 3: starts downloading whichever of the three model files are missing
    /// (core/api::models). Returns the job id to poll, or nil if the bridge rejected the
    /// request. The work runs on the core's own thread; poll from a `Task`, never from
    /// `accessQueue`.
    static func startModelDownload(whisperModelPath: URL, segmentationModelPath: URL, embeddingModelPath: URL, multilingualModelPath: URL? = nil) -> String? {
        var destinations: [String: String] = [
            "whisper_model_path": whisperModelPath.path,
            "segmentation_model_path": segmentationModelPath.path,
            "embedding_model_path": embeddingModelPath.path,
        ]
        destinations["whisper_multilingual_path"] = multilingualModelPath?.path
        guard let data = try? JSONEncoder().encode(destinations),
              let json = String(decoding: data, as: UTF8.self).withCString({ whimbrel_models_download_start($0) })
        else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Started: Decodable { let jobId: String; enum CodingKeys: String, CodingKey { case jobId = "job_id" } }
        return (try? JSONDecoder().decode(Started.self, from: Data(String(cString: json).utf8)))?.jobId
    }

    /// Starts downloading the embedding model into its folder under `modelsDir`; the job id to
    /// poll with `pollModelDownload`, or nil if the bridge rejected the request.
    static func startTurboDownload(destination: URL) -> String? {
        guard let json = destination.path.withCString({ whimbrel_turbo_download_start($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Started: Decodable { let jobId: String; enum CodingKeys: String, CodingKey { case jobId = "job_id" } }
        return (try? JSONDecoder().decode(Started.self, from: Data(String(cString: json).utf8)))?.jobId
    }

    static func startLocalModelDownload(destination: URL) -> String? {
        guard let json = destination.path.withCString({ whimbrel_local_model_download_start($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Started: Decodable { let jobId: String; enum CodingKeys: String, CodingKey { case jobId = "job_id" } }
        return (try? JSONDecoder().decode(Started.self, from: Data(String(cString: json).utf8)))?.jobId
    }

    /// A nil helper takes the local model out of every chain and stops it.
    static func configureLocalModel(helper: URL?, model: URL) {
        guard let helper else { return whimbrel_local_model_configure(nil, nil) }
        helper.path.withCString { h in model.path.withCString { m in whimbrel_local_model_configure(h, m) } }
    }

    static func ensureLocalModelRunning() -> Bool { whimbrel_local_model_ensure_running() }

    static func stopLocalModel() { whimbrel_local_model_stop() }

    static func chooseEngine(_ inputs: CoreEngineInputs) -> CoreEngineChoice? {
        guard let data = try? JSONEncoder().encode(inputs), let text = String(data: data, encoding: .utf8),
              let json = text.withCString({ whimbrel_choose_engine($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreEngineChoice.self, from: Data(String(cString: json).utf8))
    }

    static func estimatedTurboSpeed(smallModelSpeed: Double, smallModelIsBase: Bool) -> Double {
        whimbrel_estimated_turbo_speed(smallModelSpeed, smallModelIsBase)
    }

    static func startEmbeddingDownload(modelsDir: URL) -> String? {
        guard let json = modelsDir.path.withCString({ whimbrel_embedding_download_start($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Started: Decodable { let jobId: String; enum CodingKeys: String, CodingKey { case jobId = "job_id" } }
        return (try? JSONDecoder().decode(Started.self, from: Data(String(cString: json).utf8)))?.jobId
    }

    /// The folder the current embedding model lives in under `modelsDir`.
    static func embeddingModelDir(modelsDir: URL) -> URL? {
        guard let s = modelsDir.path.withCString({ whimbrel_embedding_model_dir($0) }) else { return nil }
        defer { whimbrel_core_free_string(s) }
        return URL(fileURLWithPath: String(cString: s), isDirectory: true)
    }

    /// Latest progress for a model-download job, or nil if the job is unknown.
    static func pollModelDownload(jobId: String) -> CoreModelDownloadProgress? {
        guard let json = jobId.withCString({ whimbrel_models_download_poll($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreModelDownloadProgress.self, from: Data(String(cString: json).utf8))
    }

    /// Requests cancellation; `cancelled` then arrives through `pollModelDownload`.
    @discardableResult
    static func cancelModelDownload(jobId: String) -> Bool {
        jobId.withCString { whimbrel_models_download_cancel($0) }
    }

    /// Frees the job's registry entry. Safe to call twice.
    static func releaseModelDownload(jobId: String) {
        jobId.withCString { whimbrel_models_download_release($0) }
    }

    /// M3.0 Task 4: decodes a version manifest and compares it against
    /// `currentVersion` (core/api::update). Nil if the manifest is not valid JSON or
    /// lacks `version`/`url`; a malformed `currentVersion` yields `newer == false`.
    static func checkUpdateManifest(json: Data, currentVersion: String) -> CoreUpdateManifestCheck? {
        guard let manifestJSON = String(data: json, encoding: .utf8),
              let out = manifestJSON.withCString({ m in
                  currentVersion.withCString { v in whimbrel_update_check_manifest(m, v) }
              }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return try? JSONDecoder().decode(CoreUpdateManifestCheck.self, from: Data(String(cString: out).utf8))
    }

    /// True if the file at `path` hashes to `expectedSha256` (SHA-256, streamed,
    /// case-insensitive). A nil `expectedSha256` is the legacy no-hash manifest and
    /// passes. Blocking (the update zip is ~260 MB): call off the main actor.
    static func verifyUpdateSha256(path: URL, expectedSha256: String?) -> Bool {
        path.path.withCString { p in
            withOptionalCString(expectedSha256) { e in whimbrel_update_verify_sha256(p, e) }
        }
    }

    /// M3.0 Task 5: the built-in Ask starter prompts (core/api::prompts).
    static func starterPrompts(lang: String = SkinVoice.currentLang) -> [LibraryPrompt] {
        guard let json = whimbrel_prompts_starters(lang) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([LibraryPrompt].self, from: Data(String(cString: json).utf8))) ?? []
    }

    /// Whether an Ask-mode question needs a fast response rather than tolerating a
    /// slower local model (core/api::prompts::is_time_critical).
    static func isTimeCritical(_ query: String) -> Bool {
        query.withCString { whimbrel_ask_is_time_critical($0) }
    }

    /// The installed Ollama model standing in for `configured`, or nil to keep it
    /// (core/api::hosted_models::installed_ollama_choice). Pure, safe on the main actor.
    static func installedOllamaChoice(configured: String, userChose: Bool, installed: [String]) -> String? {
        guard let data = try? JSONEncoder().encode(installed), let installedJSON = String(data: data, encoding: .utf8) else { return nil }
        guard let pick = configured.withCString({ c in
            installedJSON.withCString { whimbrel_installed_ollama_choice(c, userChose, $0) }
        }) else { return nil }
        defer { whimbrel_core_free_string(pick) }
        return String(cString: pick)
    }

    /// Fetches the sorted model ids for `provider` ("anthropic", "openai", "google",
    /// "ollama") from that provider's own listing endpoint (core/api::hosted_models).
    /// Blocking, up to 30 s: call off the main actor. `baseURLOverride` is only for
    /// Ollama's configurable host.
    static func fetchHostedModels(provider: String, apiKey: String?, baseURLOverride: String? = nil) -> Result<[String], HostedModelsService.FetchError> {
        struct Reply: Decodable { let models: [String]?; let error: String? }
        guard let json = provider.withCString({ p in
            withOptionalCString(apiKey) { k in
                withOptionalCString(baseURLOverride) { b in whimbrel_hosted_models_fetch(p, k, b) }
            }
        }) else { return .failure(HostedModelsService.FetchError(message: String(localized: "Unknown model provider \(provider)."))) }
        defer { whimbrel_core_free_string(json) }
        guard let reply = try? JSONDecoder().decode(Reply.self, from: Data(String(cString: json).utf8)) else {
            return .failure(HostedModelsService.FetchError(message: String(localized: "Model list response could not be decoded.")))
        }
        if let models = reply.models { return .success(models) }
        return .failure(HostedModelsService.FetchError(message: reply.error ?? String(localized: "Model list request failed.")))
    }

    /// Validates a pasted key against the provider's model list (core/api::hosted_models::
    /// validate_key). Blocking, up to 30 s: call off the main actor. Nil only on an
    /// unknown provider or a decode failure.
    static func keyCheck(provider: String, apiKey: String, baseURLOverride: String? = nil) -> CoreKeyCheck? {
        guard let json = provider.withCString({ p in
            apiKey.withCString { k in
                withOptionalCString(baseURLOverride) { b in whimbrel_key_check(p, k, b) }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreKeyCheck.self, from: Data(String(cString: json).utf8))
    }

    /// The key on-ramp's provider table (core/api::providers::PROVIDERS), in core's order.
    static func providers() -> [CoreProviderInfo] {
        guard let json = whimbrel_providers() else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([CoreProviderInfo].self, from: Data(String(cString: json).utf8))) ?? []
    }

    /// The one-line warning when `key` does not look like `provider`'s
    /// (core/api::providers::format_hint); nil when it does.
    static func keyFormatHint(provider: String, key: String) -> String? {
        guard let hint = provider.withCString({ p in key.withCString { k in whimbrel_key_format_hint(p, k) } }) else { return nil }
        defer { whimbrel_core_free_string(hint) }
        return String(cString: hint)
    }

    /// M3.0 Task 6: the Before/During/After/Cancelled decision for one meeting
    /// (core/api::meeting_workspace::derive_state). Pure, no store: the caller passes the
    /// rows it already holds and the in-process signals. Nil only on a JSON round-trip
    /// failure, which would be a bug on either side of the bridge.
    static func meetingWorkspaceState(
        meeting: CoreMeeting, draft: CoreMeetingNoteDraft?, actionItems: [CoreMeetingActionItem],
        activeMeetingId: Int64?, processingMeetingId: Int64?, processingStage: String?, nowUnixMs: Int64
    ) -> MeetingWorkspaceState? {
        struct Signals: Encodable {
            let activeMeetingId: Int64?
            let processingMeetingId: Int64?
            let processingStage: String?
            let nowUnixMs: Int64
            enum CodingKeys: String, CodingKey {
                case activeMeetingId = "active_meeting_id"
                case processingMeetingId = "processing_meeting_id"
                case processingStage = "processing_stage"
                case nowUnixMs = "now_unix_ms"
            }
        }
        let encoder = JSONEncoder()
        guard let meetingData = try? encoder.encode(meeting),
              let draftData = try? encoder.encode(draft),
              let itemsData = try? encoder.encode(actionItems),
              let signalsData = try? encoder.encode(Signals(activeMeetingId: activeMeetingId, processingMeetingId: processingMeetingId, processingStage: processingStage, nowUnixMs: nowUnixMs))
        else { return nil }
        guard let json = String(decoding: meetingData, as: UTF8.self).withCString({ m in
            String(decoding: draftData, as: UTF8.self).withCString { d in
                String(decoding: itemsData, as: UTF8.self).withCString { a in
                    String(decoding: signalsData, as: UTF8.self).withCString { s in
                        whimbrel_meeting_workspace_state(m, d, a, s)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(MeetingWorkspaceState.self, from: Data(String(cString: json).utf8))
    }

    // MARK: - Connector sync (core/api::connectors, M3.0 Task 8)

    /// Phase 1 of one account's Google Calendar sync: the `sync_events` call carrying
    /// the account's stored sync token (or none for a baseline). Nil on a DB error.
    /// Discards one account's stored sync token, so the next request is a full sync.
    @discardableResult
    func clearCalendarSyncToken(accountEmail: String) -> Bool {
        accountEmail.withCString { whimbrel_memory_clear_calendar_sync_token(handle, $0) }
    }

    func calendarSyncRequest(accountEmail: String) -> CoreConnectorToolCall? {
        guard let json = accountEmail.withCString({ whimbrel_connector_calendar_request(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Phase 2: applies one `sync_events` result (cancelled events deleted from items,
    /// token advanced only after that succeeds) and folds it into `existing`, the
    /// account's known meetings (`existingSchedule`: every event it holds). `needsFullResync` means the token was cleared and the
    /// caller should re-request once. Nil on a DB error.
    func applyCalendarSync(accountEmail: String, resultJSON: String, existing: [QualifyingMeeting], existingSchedule: [CoreScheduleEvent] = [], nowUnixMs: Int64) -> CoreCalendarApplyOutcome? {
        guard let existingData = try? JSONEncoder().encode(existing), let scheduleData = try? JSONEncoder().encode(existingSchedule) else { return nil }
        guard let json = accountEmail.withCString({ e in
            resultJSON.withCString { r in
                String(decoding: existingData, as: UTF8.self).withCString { x in
                    String(decoding: scheduleData, as: UTF8.self).withCString { sched in
                        whimbrel_connector_calendar_apply(handle, e, r, x, sched, nowUnixMs)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Phase 1 of one account's Gmail sync: the `sync_messages` call carrying the
    /// stored historyId (or none for a baseline). Nil on a DB error.
    func gmailSyncRequest(accountEmail: String) -> CoreConnectorToolCall? {
        guard let json = accountEmail.withCString({ whimbrel_connector_gmail_request(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Phase 2: applies one `sync_messages` result (deletions, upserts stamped with
    /// `deviceId`, historyId advanced only if both succeeded). Nil on a DB error.
    func applyGmailSync(accountEmail: String, deviceId: String, resultJSON: String) -> CoreGmailApplyOutcome? {
        guard let json = accountEmail.withCString({ e in
            deviceId.withCString { d in
                resultJSON.withCString { r in whimbrel_connector_gmail_apply(handle, e, d, r) }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Merges EventKit's meetings with the OAuth connector's, deduping by exact start
    /// time + case-insensitive title (the OAuth copy wins); sorted by start time.
    static func mergeMeetings(eventKit: [QualifyingMeeting], oauth: [QualifyingMeeting]) -> [QualifyingMeeting] {
        guard let ekData = try? JSONEncoder().encode(eventKit), let oauthData = try? JSONEncoder().encode(oauth),
              let json = String(decoding: ekData, as: UTF8.self).withCString({ e in
                  String(decoding: oauthData, as: UTF8.self).withCString { o in whimbrel_calendar_merge_meetings(e, o) }
              }) else { return oauth + eventKit }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([QualifyingMeeting].self, from: Data(String(cString: json).utf8))) ?? (oauth + eventKit)
    }

    /// Calendar events other devices sent through sync that `local` (this Mac's own meetings,
    /// unfiltered) does not already show, from `from` up to `until`: one row per meeting, this
    /// device's own rows (`excludeDeviceId`) and removed ones left out. The item carries no end
    /// time, RSVP or link (the end is start + 30 min). Display and prep only, never the trigger.
    /// Nil on a DB error.
    func syncedMeetings(excludeDeviceId: String, from: Date, until: Date, local: [QualifyingMeeting]) -> [QualifyingMeeting]? {
        guard let localData = try? JSONEncoder().encode(local) else { return nil }
        let fromMs = Int64(from.timeIntervalSince1970 * 1000), untilMs = Int64(until.timeIntervalSince1970 * 1000)
        guard let json = excludeDeviceId.withCString({ d in
            String(decoding: localData, as: UTF8.self).withCString { l in
                whimbrel_calendar_synced_meetings(handle, d, fromMs, untilMs, l)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// The items-table calendar-event upsert input for a calendar-sourced meeting; nil
    /// for a detected meeting (no calendar entry).
    static func calendarEventItem(for meeting: QualifyingMeeting, deviceId: String) -> NewCalendarEventItemInput? {
        guard let data = try? JSONEncoder().encode(meeting),
              let json = String(decoding: data, as: UTF8.self).withCString({ m in
                  deviceId.withCString { d in whimbrel_calendar_event_item(m, d) }
              }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(NewCalendarEventItemInput?.self, from: Data(String(cString: json).utf8)) ?? nil
    }

    /// The first recognized conferencing link in `text` (Zoom, Google Meet, Teams,
    /// Webex), or nil.
    static func detectConferenceLink(in text: String) -> DetectedConferenceLink? {
        guard let json = text.withCString({ whimbrel_meeting_link_detect($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(DetectedConferenceLink?.self, from: Data(String(cString: json).utf8)) ?? nil
    }

    /// The Calendar access problem in a connector error message (`McpHost.lastError`),
    /// or nil for any other failure (including a code this build doesn't know).
    static func classifyCalendarError(_ message: String) -> CoreCalendarAccessIssue? {
        guard let json = message.withCString({ whimbrel_connector_classify_calendar_error($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode(CoreCalendarAccessIssue?.self, from: Data(String(cString: json).utf8))) ?? nil
    }

    // MARK: - Connector account registry (core/api::connectors::accounts, M3.0 Task 9)

    /// The connected accounts for `connector` ("calendar", "gmail", "outlook365") in
    /// connection order, plus the default. Nil on a DB error.
    func connectorAccounts(connector: String) -> CoreConnectorAccounts? {
        guard let json = connector.withCString({ whimbrel_connector_accounts_list(handle, $0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// 1 if added (default automatically if first), 0 if already connected, -1 on error.
    func addConnectorAccount(connector: String, email: String, nowUnixMs: Int64) -> Int32 {
        connector.withCString { c in email.withCString { e in whimbrel_connector_accounts_add(handle, c, e, nowUnixMs) } }
    }

    /// Removes `email`, promoting the next remaining account if it was the default.
    func removeConnectorAccount(connector: String, email: String) -> Bool {
        connector.withCString { c in email.withCString { e in whimbrel_connector_accounts_remove(handle, c, e) } }
    }

    /// Makes `email` the default; a no-op if it isn't connected.
    func setDefaultConnectorAccount(connector: String, email: String) -> Bool {
        connector.withCString { c in email.withCString { e in whimbrel_connector_accounts_set_default(handle, c, e) } }
    }

    // MARK: - OAuth (core/api::oauth, M3.0 Task 10)

    /// Binds the loopback listener (127.0.0.1 only) and builds the consent URL. Nil on
    /// an unknown provider or a bind failure.
    static func oauthBegin(config: CoreOAuthConfig) -> CoreOAuthSession? {
        guard let data = try? JSONEncoder().encode(config),
              let json = String(decoding: data, as: UTF8.self).withCString({ whimbrel_oauth_begin($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return try? JSONDecoder().decode(CoreOAuthSession.self, from: Data(String(cString: json).utf8))
    }

    private struct OAuthOutcome: Decodable {
        let tokens: OAuthStoredTokens?
        let error: String?
        let reason: String?
    }

    private static func decodeOAuthOutcome(_ json: UnsafeMutablePointer<CChar>) -> Result<OAuthStoredTokens, CoreOAuthError> {
        defer { whimbrel_core_free_string(json) }
        guard let outcome = try? JSONDecoder().decode(OAuthOutcome.self, from: Data(String(cString: json).utf8)) else {
            return .failure(.listenerFailed)
        }
        if let tokens = outcome.tokens { return .success(tokens) }
        return .failure(CoreOAuthError(code: outcome.error ?? "", reason: outcome.reason))
    }

    /// BLOCKING (up to `timeoutMs`): waits for the provider's redirect, checks `state`,
    /// exchanges the code. Consumes the session. Call off the main actor and never on
    /// `accessQueue`.
    static func oauthWait(sessionId: String, timeoutMs: UInt64, nowUnixMs: Int64) -> Result<OAuthStoredTokens, CoreOAuthError> {
        guard let json = sessionId.withCString({ whimbrel_oauth_wait($0, timeoutMs, nowUnixMs) }) else {
            return .failure(.listenerFailed)
        }
        return decodeOAuthOutcome(json)
    }

    /// Asks a pending `oauthWait` to return `.cancelled` (the auth window was closed).
    @discardableResult
    static func oauthCancel(sessionId: String) -> Bool {
        sessionId.withCString { whimbrel_oauth_cancel($0) }
    }

    /// BLOCKING: the refresh grant, returning the merged Keychain blob.
    static func oauthRefresh(config: CoreOAuthConfig, stored: OAuthStoredTokens, nowUnixMs: Int64) -> Result<OAuthStoredTokens, CoreOAuthError> {
        guard let configData = try? JSONEncoder().encode(config), let storedData = try? JSONEncoder().encode(stored),
              let json = String(decoding: configData, as: UTF8.self).withCString({ c in
                  String(decoding: storedData, as: UTF8.self).withCString { s in whimbrel_oauth_refresh(c, s, nowUnixMs) }
              }) else { return .failure(.tokenRefreshFailed) }
        return decodeOAuthOutcome(json)
    }

    /// BLOCKING (up to 30 s): revokes a Google token with Google, the token in the POST body.
    /// Returns only the outcome's reason code ("revoked", "already_invalid", "rejected",
    /// "unreachable", "nothing_to_revoke"), safe to log; nil on an unusable argument.
    static func oauthRevokeGoogleToken(_ token: String) -> String? {
        guard let out = token.withCString({ whimbrel_oauth_revoke_google_token($0) }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        return String(cString: out)
    }

    /// Whether `granted` (nil: unknown, never sufficient) covers every scope in `required`.
    static func oauthScopeSatisfies(granted: String?, required: String) -> Bool {
        required.withCString { r in
            withOptionalCString(granted) { g in whimbrel_oauth_scope_satisfies(g, r) }
        }
    }

    /// The unverified payload claims of a JWT, or nil if it isn't one.
    static func oauthJwtClaims(_ jwt: String) -> [String: Any]? {
        guard let json = jwt.withCString({ whimbrel_oauth_jwt_claims($0) }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONSerialization.jsonObject(with: Data(String(cString: json).utf8))) as? [String: Any]
    }

    /// Decodes one of the three LB0-5-enveloped LLM call results. `json` is assumed
    /// non-null already (the caller's own `guard let json = ... else { return nil }`
    /// handles genuinely-invalid-usage before this is reached) — a malformed envelope
    /// at this point would mean the Rust side produced invalid JSON, which shouldn't
    /// happen in practice; falls back to `.providerFailure` defensively rather than
    /// crashing.
    /// Every caller is a governed AI call, so this also runs `afterGovernedCall`.
    private func decodeLLMResult<T: Decodable>(_ json: UnsafeMutablePointer<CChar>) -> Result<T, CoreLLMError> {
        Self.afterGovernedCall?()
        return CoreLLMEnvelope<T>.result(json)
    }

    /// `decodeLLMResult` for the sourced Ask calls: a refusal of a kind of its own is `.searchNotRun`.
    fileprivate func decodeSourcedLLMResult<T: Decodable>(_ json: UnsafeMutablePointer<CChar>) -> Result<T, CoreLLMError> {
        Self.afterGovernedCall?()
        return CoreLLMEnvelope<T>.sourcedResult(json)
    }

    private func decode<T: Decodable>(_ json: UnsafeMutablePointer<CChar>) -> T? {
        let data = Data(String(cString: json).utf8)
        return try? JSONDecoder().decode(T.self, from: data)
    }
}

/// Task 6's Settings-facing wrappers around Task 5's client-token FFI
/// (`whimbrel_mcp_generate_client_token`/`_list_client_tokens`/`_revoke_client_token`).
extension CoreMemoryStore {
    /// Returns the one-time plaintext token string ("kmcp_<id>.<secret>") to show
    /// the user — never retrievable again after this call returns.
    /// `writeConfirmed` must be true when `scopes` holds "write" (the user confirmed the
    /// Write dialog); core refuses a write token without it.
    func generateMcpClientToken(name: String, scopes: [String], writeConfirmed: Bool = false) -> (id: Int64, token: String)? {
        guard let scopesJson = try? JSONEncoder().encode(scopes),
              let scopesJsonString = String(data: scopesJson, encoding: .utf8) else { return nil }
        guard let json = name.withCString({ namePtr in
            scopesJsonString.withCString { scopesPtr in
                whimbrel_mcp_generate_client_token(handle, namePtr, scopesPtr, writeConfirmed)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Result: Decodable { let id: Int64; let token: String }
        guard let result: Result = decode(json) else { return nil }
        return (result.id, result.token)
    }

    func listMcpClientTokens() -> [CoreMcpClientTokenInfo]? {
        guard let json = whimbrel_mcp_list_client_tokens(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// The cloud apps approved through the relay and not revoked. Revoke them with `revokeMcpClientToken(id:)`.
    func listRemoteMcpClients() -> [CoreRemoteMcpClient]? {
        guard let json = whimbrel_mcp_list_remote_clients(handle) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    /// Revokes a client and, with `deleteItems`, deletes everything it added, in one
    /// transaction (all or nothing). Phase 3's revoke dialog passes the user's choice.
    @discardableResult
    func revokeMcpClientToken(id: Int64, deleteItems: Bool = false) -> Bool {
        whimbrel_mcp_revoke_client_token_with_items(handle, id, deleteItems) >= 0
    }
}

/// Wraps one `McpHostHandle` — a registry of live MCP connectors. Owns the
/// handle's lifetime: closes it in `deinit`, mirroring `CoreMemoryStore`'s
/// own handle-ownership pattern.
final class McpHost {
    private let handle: OpaquePointer
    /// The last `callTool` failure's message (e.g. a Google API 403), or nil.
    private(set) var lastError: String?

    init?() {
        guard let handle = whimbrel_mcp_open() else { return nil }
        self.handle = handle
    }

    deinit {
        whimbrel_mcp_close(handle)
    }

    /// Spawns `command` with `args`/`env` and performs the MCP handshake.
    /// Returns the connector id, or nil on any failure.
    func connect(command: String, args: [String], env: [(String, String)]) -> Int64? {
        guard let argsJSON = try? JSONEncoder().encode(args),
              let argsString = String(data: argsJSON, encoding: .utf8) else { return nil }
        let envPairs = env.map { [$0.0, $0.1] }
        guard let envJSON = try? JSONEncoder().encode(envPairs),
              let envString = String(data: envJSON, encoding: .utf8) else { return nil }

        let connectorId = command.withCString { c in
            argsString.withCString { a in
                envString.withCString { e in
                    whimbrel_mcp_connect(handle, c, a, e)
                }
            }
        }
        return connectorId >= 0 ? connectorId : nil
    }

    struct ToolInfo: Decodable {
        let name: String
        let description: String?
    }

    /// Lists the tools the connector at `connectorId` exposes. Returns nil
    /// on any failure.
    func listTools(connectorId: Int64) -> [ToolInfo]? {
        guard let json = whimbrel_mcp_list_tools(handle, connectorId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        return try? JSONDecoder().decode([ToolInfo].self, from: data)
    }

    /// Calls `toolName` on the connector at `connectorId` with
    /// `argumentsJSON` (a JSON object string). Returns the tool's raw text
    /// result, or nil on any failure. When the tool call itself (or the MCP
    /// protocol) failed, `lastError` holds the connector's message.
    func callTool(connectorId: Int64, toolName: String, argumentsJSON: String) -> String? {
        lastError = nil
        guard let json = toolName.withCString({ t in
            argumentsJSON.withCString { a in
                whimbrel_mcp_call_tool(handle, connectorId, t, a)
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        let data = Data(String(cString: json).utf8)
        if let result = try? JSONDecoder().decode(String.self, from: data) { return result }
        lastError = (try? JSONDecoder().decode([String: String].self, from: data))?["error"]
        return nil
    }

    /// Disconnects the connector at `connectorId`. Returns whether it
    /// succeeded.
    @discardableResult
    func disconnect(connectorId: Int64) -> Bool {
        whimbrel_mcp_disconnect(handle, connectorId)
    }
}

/// Mirrors `api::meetings::end_rule::EndSignals`. `captureSessionActive` is nil unless
/// a detected native meeting app's own audio use is known (#84).
struct CoreMeetingEndSignals: Encodable {
    let nowUnixMs: Int64
    let recordingStartedUnixMs: Int64
    let appRunning: Bool
    let onMeetingTab: Bool?
    let scheduledEndUnixMs: Int64?
    let audioActive: Bool
    let captureSessionActive: Bool?

    enum CodingKeys: String, CodingKey {
        case nowUnixMs = "now_unix_ms"
        case recordingStartedUnixMs = "recording_started_unix_ms"
        case appRunning = "app_running"
        case onMeetingTab = "on_meeting_tab"
        case scheduledEndUnixMs = "scheduled_end_unix_ms"
        case audioActive = "audio_active"
        case captureSessionActive = "capture_session_active"
    }
}

/// Mirrors `api::meetings::end_rule::EndState`: the clocks carried between polls.
struct CoreMeetingEndState: Codable, Equatable {
    var silenceStartedUnixMs: Int64?
    var browserTabGoneStartedUnixMs: Int64?
    var captureReleasedStartedUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case silenceStartedUnixMs = "silence_started_unix_ms"
        case browserTabGoneStartedUnixMs = "browser_tab_gone_started_unix_ms"
        case captureReleasedStartedUnixMs = "capture_released_started_unix_ms"
    }
}

/// How long work waits on `CoreMemoryStore.accessQueue` before it runs. Every call into
/// the store shares that one serial queue, and some (meeting summaries, routine runs,
/// episode and thread summaries, title generation) hold it while waiting on an AI
/// provider. Every 5 seconds this enqueues an empty job and records how long it waited;
/// once a minute it logs `[queue-wait] jobs= p50_ms= p95_ms= max_ms=`, the same shape as
/// Windows' `store queue wait` line. That data decides whether the Mac needs a second
/// store connection for slow calls, as Windows added in #164. A probe still waiting
/// isn't re-enqueued, so a long hold shows up as one large wait, not a pile of probes.
enum AccessQueueWaitProbe {
    private static let log = Logger(subsystem: "com.mpointer.kestrel", category: "core-bridge")
    private static let queue = DispatchQueue(label: "com.mpointer.kestrel.queue-wait-probe", qos: .utility)
    private static var timer: DispatchSourceTimer?
    private static var waitsMs: [Double] = []
    private static var inFlight = false
    private static var lastLog = Date()
    static let probeInterval: Double = 5

    static func start() {
        queue.async {
            guard timer == nil else { return }
            let source = DispatchSource.makeTimerSource(queue: queue)
            // Every 5 s with leeway, not every second: a minute still gives about 12 samples, and a
            // long hold still shows as one large wait (perf review item 7).
            source.schedule(deadline: .now() + probeInterval, repeating: probeInterval, leeway: .seconds(1))
            source.setEventHandler(handler: tick)
            source.resume()
            timer = source
        }
    }

    private static func tick() {
        if !inFlight {
            inFlight = true
            let enqueued = DispatchTime.now()
            CoreMemoryStore.accessQueue.async {
                let waited = Double(DispatchTime.now().uptimeNanoseconds - enqueued.uptimeNanoseconds) / 1_000_000
                queue.async {
                    waitsMs.append(waited)
                    inFlight = false
                }
            }
        }
        guard Date().timeIntervalSince(lastLog) >= 60 else { return }
        lastLog = Date()
        if let s = summarize(waitsMs) {
            log.notice("[queue-wait] jobs=\(s.jobs, privacy: .public) p50_ms=\(s.p50, privacy: .public) p95_ms=\(s.p95, privacy: .public) max_ms=\(s.max, privacy: .public)")
        }
        waitsMs.removeAll()
    }

    /// Nearest-rank percentiles, in whole milliseconds. Nil for no samples.
    static func summarize(_ waitsMs: [Double]) -> (jobs: Int, p50: Int, p95: Int, max: Int)? {
        guard !waitsMs.isEmpty else { return nil }
        let sorted = waitsMs.sorted()
        func rank(_ p: Double) -> Int { Int(sorted[min(sorted.count - 1, Int((p * Double(sorted.count)).rounded(.up)) - 1)].rounded()) }
        return (sorted.count, rank(0.5), rank(0.95), Int(sorted.last!.rounded()))
    }
}

// MARK: - Live transcription (docs/superpowers/specs/2026-10-06-live-transcription-design.md)

/// A provisional transcript row written during a recording (`whimbrel_live_list_segments`).
struct CoreLiveSegment: Decodable, Identifiable {
    let id: Int64
    let meetingId: Int64
    let channel: String
    let chunkIndex: Int64
    let startCs: Int64
    let endCs: Int64
    let speakerLabel: String
    let text: String

    enum CodingKeys: String, CodingKey {
        case id, channel, text
        case meetingId = "meeting_id"
        case chunkIndex = "chunk_index"
        case startCs = "start_cs"
        case endCs = "end_cs"
        case speakerLabel = "speaker_label"
    }
}

/// One recording decoded once to 16 kHz mono f32 (a 16 kHz WAV or the app's own 16-bit CAF),
/// shared read-only by whisper and diarization. Freed with the object.
final class CoreAudio: @unchecked Sendable {
    let handle: OpaquePointer

    init?(path: URL) {
        guard let h = path.path.withCString({ whimbrel_audio_load($0) }) else { return nil }
        handle = h
    }

    deinit { whimbrel_audio_free(handle) }
}

/// A whisper model kept loaded for the length of a meeting.
final class CoreLiveTranscriber {
    private let handle: OpaquePointer

    init?(modelPath: String) {
        guard let h = modelPath.withCString({ whimbrel_live_transcriber_new($0) }) else { return nil }
        handle = h
    }

    deinit { whimbrel_live_transcriber_free(handle) }

    /// A whisper code forces the language; nil detects it from the next chunk with speech.
    func setLanguage(_ code: String?) {
        if let code { code.withCString { whimbrel_live_transcriber_set_language(handle, $0) } }
        else { whimbrel_live_transcriber_set_language(handle, nil) }
    }

    /// The locked language, or nil while it's still detecting.
    var language: String? {
        guard let code = whimbrel_live_transcriber_language(handle) else { return nil }
        defer { whimbrel_core_free_string(code) }
        return String(cString: code)
    }

    /// A whole 16 kHz mono WAV in `language` (nil detects) on this already-loaded model. Does not
    /// use or change the language `setLanguage` holds.
    func transcribeWav(wavPath: URL, language: String?) -> (segments: [CoreTranscriptSegment], language: String?)? {
        struct Result: Decodable { let segments: [CoreTranscriptSegment]; let language: String? }
        guard let json = wavPath.path.withCString({ wav in
            (language.map { $0.withCString { whimbrel_transcriber_transcribe_wav_lang(handle, wav, $0) } }
                ?? whimbrel_transcriber_transcribe_wav_lang(handle, wav, nil))
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        guard let r = try? JSONDecoder().decode(Result.self, from: Data(String(cString: json).utf8)) else { return nil }
        return (r.segments, r.language)
    }

    /// `transcribeWav` on audio already decoded by `CoreAudio`.
    func transcribe(audio: CoreAudio, language: String?) -> (segments: [CoreTranscriptSegment], language: String?)? {
        struct Result: Decodable { let segments: [CoreTranscriptSegment]; let language: String? }
        guard let json = (language.map { $0.withCString { whimbrel_transcriber_transcribe_audio_lang(handle, audio.handle, $0) } }
                ?? whimbrel_transcriber_transcribe_audio_lang(handle, audio.handle, nil)) else { return nil }
        defer { whimbrel_core_free_string(json) }
        guard let r = try? JSONDecoder().decode(Result.self, from: Data(String(cString: json).utf8)) else { return nil }
        return (r.segments, r.language)
    }

    /// The segments JSON (timestamps offset by `startOffsetCs`), or nil on failure.
    func transcribe(samples: [Float], startOffsetCs: Int64, threads: Int32) -> String? {
        guard !samples.isEmpty else { return "[]" }
        guard let json = samples.withUnsafeBufferPointer({ buf in
            whimbrel_live_transcribe_chunk(handle, buf.baseAddress, buf.count, startOffsetCs, threads)
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return String(cString: json)
    }
}

extension CoreMemoryStore {
    /// Where to cut a growing 16 kHz mono buffer, or nil while it is too early.
    static func liveNextCut(samples: [Float], sampleRate: UInt32) -> (at: Int, overlap: Int)? {
        guard !samples.isEmpty else { return nil }
        guard let json = samples.withUnsafeBufferPointer({ buf in
            whimbrel_live_next_cut(buf.baseAddress, buf.count, sampleRate)
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        struct Cut: Decodable { let at: Int; let overlap: Int }
        guard let cut = try? JSONDecoder().decode(Cut.self, from: Data(String(cString: json).utf8)) else { return nil }
        return (cut.at, cut.overlap)
    }

    /// Stores one transcribed chunk as provisional live rows (local only).
    func insertLiveSegments(meetingId: Int64, channel: String, chunkIndex: Int64, segmentsJSON: String, speakerLabel: String) -> Bool {
        channel.withCString { c in
            segmentsJSON.withCString { s in
                speakerLabel.withCString { l in
                    whimbrel_live_insert_segments(handle, meetingId, c, chunkIndex, s, l)
                }
            }
        }
    }

    /// This device's id for a peer's meeting (`sync_meeting_map`); nil when it hasn't synced here.
    func resolveSyncMeeting(peerDeviceId: String, sourceMeetingId: Int64) -> Int64? {
        let id = peerDeviceId.withCString { whimbrel_resolve_sync_meeting(handle, $0, sourceMeetingId) }
        return id >= 0 ? id : nil
    }

    func listLiveSegments(meetingId: Int64) -> [CoreLiveSegment] {
        guard let json = whimbrel_live_list_segments(handle, meetingId) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([CoreLiveSegment].self, from: Data(String(cString: json).utf8))) ?? []
    }

    @discardableResult
    func clearLiveSegments(meetingId: Int64) -> Int {
        Int(whimbrel_live_clear_segments(handle, meetingId))
    }

    @discardableResult
    func purgeStaleLiveSegments(nowUnixMs: Int64) -> Int {
        Int(whimbrel_live_purge_stale(handle, nowUnixMs))
    }
}

// MARK: - Live question alerts (docs/superpowers/specs/2026-11-02-live-question-alerts-design.md)

/// One transcript line as core's live question rules see it (`llm::live_question::LiveLine`).
struct CoreLiveLine: Codable, Equatable {
    let id: Int64
    let channel: String
    let startCs: Int64
    let text: String

    enum CodingKeys: String, CodingKey {
        case id, channel, text
        case startCs = "start_cs"
    }

    init(id: Int64, channel: String, startCs: Int64, text: String) {
        self.id = id
        self.channel = channel
        self.startCs = startCs
        self.text = text
    }

    init(_ segment: CoreLiveSegment) {
        self.init(id: segment.id, channel: segment.channel, startCs: segment.startCs, text: segment.text)
    }
}

/// Detect's verdict (`llm::live_question::LiveQuestionVerdict`); sent back as draft's `verdict_json`.
struct CoreLiveQuestionVerdict: Codable, Equatable {
    let isForUser: Bool
    let confidence: String
    let quote: String
    let asker: String?
    let restatement: String

    enum CodingKeys: String, CodingKey {
        case confidence, quote, asker, restatement
        case isForUser = "is_for_user"
    }
}

/// `memory::live_alert::NewLiveAlert`.
struct CoreNewLiveAlert: Encodable, Equatable {
    let meetingId: Int64
    let meetingTitle: String
    let quote: String
    let restatement: String
    let asker: String?
    let atCs: Int64
    let createdAtUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case quote, restatement, asker
        case meetingId = "meeting_id"
        case meetingTitle = "meeting_title"
        case atCs = "at_cs"
        case createdAtUnixMs = "created_at_unix_ms"
    }
}

/// `memory::live_alert::LiveAlert`. `originDeviceId` is nil for this device's alerts.
struct CoreLiveAlert: Decodable, Equatable, Identifiable {
    let id: Int64
    let meetingId: Int64?
    let originDeviceId: String?
    let sourceId: Int64
    let sourceMeetingId: Int64
    let meetingTitle: String
    let quote: String
    let restatement: String
    let asker: String?
    let atCs: Int64
    let createdAtUnixMs: Int64
    let draftJson: String?
    let emailStatus: String?
    let notifiedAtUnixMs: Int64?

    enum CodingKeys: String, CodingKey {
        case id, quote, restatement, asker
        case meetingId = "meeting_id"
        case originDeviceId = "origin_device_id"
        case sourceId = "source_id"
        case sourceMeetingId = "source_meeting_id"
        case meetingTitle = "meeting_title"
        case atCs = "at_cs"
        case createdAtUnixMs = "created_at_unix_ms"
        case draftJson = "draft_json"
        case emailStatus = "email_status"
        case notifiedAtUnixMs = "notified_at_unix_ms"
    }
}

/// Core's pure live question rules; no store needed.
enum CoreLiveQuestion {
    fileprivate static func json<T: Encodable>(_ value: T) -> String? {
        (try? JSONEncoder().encode(value)).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// Indices into `lines` worth sending to the model; empty on bad input. `roomAudio`: the
    /// recording is known to be room audio, so the mic counts before a minute has passed.
    static func candidates(lines: [CoreLiveLine], names: [String], roomAudio: Bool = false) -> [Int] {
        guard let l = json(lines), let n = json(names),
              let out = l.withCString({ lc in n.withCString { whimbrel_live_question_candidates(lc, $0, roomAudio) } })
        else { return [] }
        defer { whimbrel_core_free_string(out) }
        return (try? JSONDecoder().decode([Int].self, from: Data(String(cString: out).utf8))) ?? []
    }

    /// True when `restatement` nearly repeats one in `earlier` (restatement, unix ms) within five minutes.
    static func isDuplicate(_ restatement: String, earlier: [(String, Int64)], nowMs: Int64) -> Bool {
        guard let data = try? JSONSerialization.data(withJSONObject: earlier.map { [$0.0, $0.1] as [Any] }),
              let e = String(data: data, encoding: .utf8) else { return false }
        return restatement.withCString { r in e.withCString { whimbrel_live_question_is_duplicate(r, $0, nowMs) } }
    }

    /// Detect's envelope: `data` null is a success meaning "not a question for the user".
    static func detectResult(_ json: String) -> Result<CoreLiveQuestionVerdict?, CoreLLMError> {
        struct Envelope: Decodable {
            let ok: Bool
            let data: CoreLiveQuestionVerdict?
            let error: CoreLLMError?
        }
        guard let envelope = try? JSONDecoder().decode(Envelope.self, from: Data(json.utf8)) else {
            return .failure(.providerFailure)
        }
        return envelope.ok ? .success(envelope.data) : .failure(envelope.error ?? .providerFailure)
    }
}

extension CoreMemoryStore {
    /// Whether `lines[index]` is a question for the user (governed; holds the store across a
    /// model call, so call on the slow lane). Nil only on invalid arguments.
    /// `meetingId` is the live meeting, so core keeps the judgement local when it is an excluded client's.
    func detectLiveQuestion(lines: [CoreLiveLine], index: Int, names: [String], model: String, routing: CoreRoutingConfig, meetingId: Int64)
        -> Result<CoreLiveQuestionVerdict?, CoreLLMError>? {
        guard let l = CoreLiveQuestion.json(lines), let n = CoreLiveQuestion.json(names), let r = CoreLiveQuestion.json(routing),
              let out = l.withCString({ lc in
                  n.withCString { nc in model.withCString { mc in r.withCString { whimbrel_live_question_detect(handle, lc, index, nc, mc, $0, meetingId) } } }
              })
        else { return nil }
        defer { whimbrel_core_free_string(out) }
        Self.afterGovernedCall?()
        return CoreLiveQuestion.detectResult(String(cString: out))
    }

    /// The user's drafted reply to `verdict`, grounded in memory (governed; slow lane).
    func draftLiveAnswer(verdict: CoreLiveQuestionVerdict, recent: [CoreLiveLine], model: String, routing: CoreRoutingConfig, meetingId: Int64)
        -> Result<CoreChatAnswer, CoreLLMError>? {
        guard let v = CoreLiveQuestion.json(verdict), let l = CoreLiveQuestion.json(recent), let r = CoreLiveQuestion.json(routing),
              let out = v.withCString({ vc in
                  l.withCString { lc in model.withCString { mc in r.withCString { whimbrel_live_question_draft(handle, vc, lc, mc, $0, meetingId) } } }
              })
        else { return nil }
        defer { whimbrel_core_free_string(out) }
        return decodeLLMResult(out)
    }

    /// Stores this device's alert and queues its sync; nil on failure.
    func insertLiveAlert(_ alert: CoreNewLiveAlert) -> Int64? {
        guard let j = CoreLiveQuestion.json(alert) else { return nil }
        let id = j.withCString { whimbrel_live_alert_insert(handle, $0) }
        return id < 0 ? nil : id
    }

    @discardableResult
    func setLiveAlertDraft(id: Int64, draft: CoreChatAnswer) -> Bool {
        guard let j = CoreLiveQuestion.json(draft) else { return false }
        return j.withCString { whimbrel_live_alert_set_draft(handle, id, $0) }
    }

    /// "sent", "failed:<reason>", "off", "local_only" (Local-only mode was on) or "present" (not emailed: the user was at the Mac); local to this device.
    @discardableResult
    func setLiveAlertEmailStatus(id: Int64, status: String) -> Bool {
        status.withCString { whimbrel_live_alert_set_email_status(handle, id, $0) }
    }

    func listLiveAlerts(meetingId: Int64) -> [CoreLiveAlert] {
        decodeLiveAlerts(whimbrel_live_alert_list(handle, meetingId))
    }

    /// Other devices' alerts no older than `maxAgeMs` not yet notified here; marks them notified.
    func takeUnnotifiedPeerAlerts(nowUnixMs: Int64, maxAgeMs: Int64) -> [CoreLiveAlert] {
        decodeLiveAlerts(whimbrel_live_alert_take_unnotified_peer(handle, nowUnixMs, maxAgeMs))
    }

    private func decodeLiveAlerts(_ json: UnsafeMutablePointer<CChar>?) -> [CoreLiveAlert] {
        guard let json else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([CoreLiveAlert].self, from: Data(String(cString: json).utf8))) ?? []
    }
}

// MARK: - Profile suggestions

/// A fact Whimbrel proposes for the user's Profile, from a day's meeting summaries. Pending until
/// the user adds or dismisses it. See docs/superpowers/specs/2026-10-06-profile-design.md.
struct CoreProfileSuggestion: Decodable, Identifiable, Equatable {
    let id: Int64
    let text: String
    let sourceMeetingId: Int64?

    enum CodingKeys: String, CodingKey {
        case id, text, sourceMeetingId = "source_meeting_id"
    }
}

extension CoreMemoryStore {
    func listProfileSuggestions() -> [CoreProfileSuggestion] {
        guard let json = whimbrel_profile_list_suggestions(handle) else { return [] }
        defer { whimbrel_core_free_string(json) }
        return (try? JSONDecoder().decode([CoreProfileSuggestion].self, from: Data(String(cString: json).utf8))) ?? []
    }

    @discardableResult
    func dismissProfileSuggestion(id: Int64) -> Bool { whimbrel_profile_dismiss_suggestion(handle, id) }

    @discardableResult
    func deleteProfileSuggestion(id: Int64) -> Bool { whimbrel_profile_delete_suggestion(handle, id) }

    /// Runs the once-a-day suggestion job (core owns the day gate and every failure rule).
    /// Returns how many suggestions were added, or nil when the call failed.
    func profileSuggestRun(nowUnixMs: Int64, ollamaModel: String, routing: CoreRoutingConfig, facts: [String], gate: RoutineGate) -> Int? {
        guard let routingJSON = try? JSONEncoder().encode(routing), let routingString = String(data: routingJSON, encoding: .utf8),
              let factsJSON = try? JSONEncoder().encode(facts), let factsString = String(data: factsJSON, encoding: .utf8)
        else { return nil }
        // Paused while a client delete runs: nothing added this time.
        guard whimbrel_client_job_begin() else { return 0 }
        defer { whimbrel_client_job_end() }
        guard let out = ollamaModel.withCString({ m in
            routingString.withCString { r in
                factsString.withCString { f in
                    whimbrel_profile_suggest_run(handle, nowUnixMs, m, r, f, gate.rawValue)
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(out) }
        Self.afterGovernedCall?()
        struct Reply: Decodable { let added: Int }
        return (try? JSONDecoder().decode(Reply.self, from: Data(String(cString: out).utf8)))?.added
    }
}

/// Skins Release 2 (core/ffi `whimbrel_skin_*`). Each call opens its own store at `dbPath` (except
/// the fetch) and blocks on the network, so call them off the main thread. `routing` carries the
/// spend caps (R6). A bare-NULL return (malformed arguments) and an undecodable envelope are both
/// `.providerFailure`; image bytes arrive base64-encoded and are decoded here.
enum CoreSkinMaker {
    private static func call<T: Decodable>(_ json: UnsafeMutablePointer<CChar>?) -> Result<T, CoreLLMError> {
        CoreMemoryStore.afterGovernedCall?()
        guard let json else { return .failure(.providerFailure) }
        defer { whimbrel_core_free_string(json) }
        return CoreLLMEnvelope<T>.result(json)
    }

    private static func bytes(_ result: Result<String, CoreLLMError>) -> Result<Data, CoreLLMError> {
        result.flatMap { Data(base64Encoded: $0).map { .success($0) } ?? .failure(.providerFailure) }
    }

    private static func json(_ routing: CoreRoutingConfig) -> String {
        (try? JSONEncoder().encode(routing)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    /// `deviceId` is this device's sync id, so the call's spend counts and syncs as its own.
    /// `dbKey`: the database key when the store is encrypted (each skin call opens its own
    /// connection to `dbPath`).
    static func turn(dbPath: String, dbKey: Data? = CoreMemoryStore.databaseKey, deviceId: String, provider: String,
                     model: String, apiKey: String?, input: Data,
                     routing: CoreRoutingConfig) -> Result<SkinTurnReplyDTO, CoreLLMError> {
        let inputString = String(decoding: input, as: UTF8.self)
        let out: UnsafeMutablePointer<CChar>? = dbPath.withCString { db in
            CoreMemoryStore.withKeyBytes(dbKey) { dk, dn in
                deviceId.withCString { d in
                    provider.withCString { p in
                        model.withCString { m in
                            inputString.withCString { i in
                                json(routing).withCString { r in
                                    if let apiKey { return apiKey.withCString { k in whimbrel_skin_turn(db, dk, dn, d, p, m, k, i, r) } }
                                    return whimbrel_skin_turn(db, dk, dn, d, p, m, nil, i, r)
                                }
                            }
                        }
                    }
                }
            }
        }
        return call(out)
    }

    static func searchImages(dbPath: String, dbKey: Data? = CoreMemoryStore.databaseKey, apiKey: String, query: String,
                             routing: CoreRoutingConfig) -> Result<[ImageCandidateDTO], CoreLLMError> {
        call(dbPath.withCString { db in
            CoreMemoryStore.withKeyBytes(dbKey) { dk, dn in
                apiKey.withCString { k in query.withCString { q in json(routing).withCString { r in whimbrel_skin_image_search(db, dk, dn, k, q, r) } } }
            }
        })
    }

    static func generateImage(dbPath: String, dbKey: Data? = CoreMemoryStore.databaseKey, deviceId: String, provider: String,
                              apiKey: String, prompt: String,
                              routing: CoreRoutingConfig) -> Result<Data, CoreLLMError> {
        bytes(call(dbPath.withCString { db in
            CoreMemoryStore.withKeyBytes(dbKey) { dk, dn in
                deviceId.withCString { d in
                    provider.withCString { p in
                        apiKey.withCString { k in prompt.withCString { q in json(routing).withCString { r in whimbrel_skin_image_generate(db, dk, dn, d, p, k, q, r) } } }
                    }
                }
            }
        }))
    }

    /// `data` at most 1600 px on its long side, same format (unchanged when it fits); nil when core
    /// can't decode it. CPU-bound: call off the main thread.
    static func downscale(_ data: Data) -> Data? {
        try? bytes(call(data.base64EncodedString().withCString { whimbrel_skin_downscale($0) })).get()
    }

    /// The guarded download (https:443, public addresses only, image bytes only); no charge.
    static func fetchImage(_ url: String) -> Result<Data, CoreLLMError> {
        bytes(call(url.withCString { whimbrel_skin_image_fetch($0) }))
    }
}

/// What `whimbrel_skin_sync_reconcile` changed in the skins folder, and whether every skin should be sent again.
struct SkinReconcileReport: Decodable, Equatable {
    var changed: [String] = []
    var deleted: [String] = []
    var pushAll = false
    /// Why the reconcile failed (the flags were still taken); nil when it worked.
    var error: String?

    enum CodingKeys: String, CodingKey { case changed, deleted, pushAll = "push_all", error }
}

// MARK: - Topic page (decoded with `.convertFromSnakeCase`)

struct TopicRef: Codable, Hashable {
    let topicId: Int64
    let key: String
    let name: String
}

struct TopicListEntry: Codable, Identifiable {
    let topic: TopicRef
    let kind: String?
    let nextMeetingUnixMs: Int64?
    let openMine: Int64
    var id: Int64 { topic.topicId }
}

/// Where a link opens: a `WindowGroup` id and its `Int64` value.
struct TopicOpenTarget: Codable, Hashable {
    let window: String
    let id: Int64
}

struct StepView: Codable, Identifiable {
    let key: String
    let text: String
    /// "mine" or "theirs".
    let direction: String
    let sourceKind: String
    let sourceTitle: String
    let fromScreen: Bool
    let open: TopicOpenTarget?
    let askedAtUnixMs: Int64
    /// "YYYY-MM-DD".
    let dueDate: String?
    let status: String
    let confirmed: Bool
    let note: String?
    let closedBy: String?
    /// Counts on Home. An open step of an active topic that does not is "To review" (issue 1403).
    let counted: Bool
    /// "overdue", "due_soon", "later", "check" (a date read from the screen that nobody confirmed) or "none".
    let dueState: String
    var id: String { key }

    /// A date read from the screen that nobody confirmed or edited: shown, but never as overdue.
    var isCheckDate: Bool { dueState == "check" }
}

/// The client threads switch (issue 1403), as the core decides it: on since 0.9.103.
/// Everything the feature shows on the Mac asks here.
enum ClientThreadsSwitch {
    static var enabled: Bool { whimbrel_client_threads_enabled() == 1 }
}

/// A topic page's open steps as the page lists them (issue 1403). With the switch off they are the core's two lists, as
/// before. With it on, "You owe" and "Owed to you" hold the steps that count on Home and the rest sit under "To review".
struct TopicOpenSteps {
    let youOwe: [StepView]
    let owedToYou: [StepView]
    /// Empty with the switch off.
    let toReview: [StepView]

    init(page: TopicPage, enabled: Bool) {
        guard enabled else {
            youOwe = page.youOwe
            owedToYou = page.owedToYou
            toReview = []
            return
        }
        youOwe = page.youOwe.filter(\.counted)
        owedToYou = page.owedToYou.filter(\.counted)
        toReview = (page.youOwe + page.owedToYou).filter { !$0.counted }
    }
}

/// Core's `SummaryLead`: `kind` "date" (label, date) or "step" (text, due_date).
struct TopicSummaryLead: Codable {
    let kind: String
    let label: String?
    let date: String?
    let text: String?
    let dueDate: String?
}

struct TopicNextMeeting: Codable {
    /// One (email domain, count) pair; core sends it as a two-element array.
    struct Org: Codable, Hashable {
        let domain: String
        let count: Int64
        init(from decoder: Decoder) throws {
            var c = try decoder.unkeyedContainer()
            domain = try c.decode(String.self)
            count = try c.decode(Int64.self)
        }
        func encode(to encoder: Encoder) throws {
            var c = encoder.unkeyedContainer()
            try c.encode(domain)
            try c.encode(count)
        }
    }
    let title: String
    let startUnixMs: Int64
    /// Attendees other than Mike.
    let attendeesByOrg: [Org]
    /// Attendees whose address is exactly one of Mike's.
    let me: Int64
}

struct TopicRole: Codable {
    let text: String
    let edited: Bool
}

struct TopicMember: Codable, Identifiable {
    let sourceId: Int64
    let kind: String
    let refId: Int64?
    let tsUnixMs: Int64
    let title: String
    let stub: Bool
    let open: TopicOpenTarget?
    var id: String { "\(sourceId)-\(kind)-\(refId ?? 0)-\(tsUnixMs)" }
}

struct TopicPage: Codable {
    let topic: TopicRef
    let kind: String?
    let role: TopicRole
    let lead: TopicSummaryLead?
    let nextMeeting: TopicNextMeeting?
    let youOwe: [StepView]
    let owedToYou: [StepView]
    let done: [StepView]
    let older: [StepView]
    let recent: [TopicMember]
    let recentTotal: Int64
}

/// Core's `StepAction`, encoded as `{"action": ..}` plus its fields.
enum TopicStepAction: Encodable {
    case done, reopen, confirm
    case dismiss(reason: String)
    case note(String)
    case edit(text: String, dueDate: String?)

    private enum Keys: String, CodingKey { case action, reason, confirmed, text, dueDate = "due_date" }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: Keys.self)
        switch self {
        case .done: try c.encode("done", forKey: .action)
        case .reopen: try c.encode("reopen", forKey: .action)
        case .confirm:
            try c.encode("confirm", forKey: .action)
            try c.encode(true, forKey: .confirmed)
        case .dismiss(let reason):
            try c.encode("dismiss", forKey: .action)
            try c.encode(reason, forKey: .reason)
        case .note(let text):
            try c.encode("note", forKey: .action)
            try c.encode(text, forKey: .text)
        case .edit(let text, let dueDate):
            try c.encode("edit", forKey: .action)
            try c.encode(text, forKey: .text)
            try c.encode(dueDate, forKey: .dueDate)
        }
    }
}

/// A run's summary in the user's language. Core writes summaries in English; Meeting Prep's two
/// ("Prep ready for <title>", "Prep failed for <title>: <reason>") are rebuilt here from the
/// title in the run's output JSON. The reason stays as core wrote it. A custom routine's email
/// draft lines (core/agent `create_gmail_draft`, core/api `write_action`) are rebuilt from the
/// subject and address in them. Any other summary is shown as written.
enum RoutineRunText {
    static func summary(_ summary: String, outputJson: String) -> String {
        if let draft = draftLine(summary) { return draft }
        guard let object = try? JSONSerialization.jsonObject(with: Data(outputJson.utf8)) as? [String: Any],
              let title = object["title"] as? String else { return summary }
        if summary == "Prep ready for \(title)" {
            return String(localized: "Prep ready for \(title)")
        }
        let failedPrefix = "Prep failed for \(title): "
        if summary.hasPrefix(failedPrefix) {
            let reason = String(summary.dropFirst(failedPrefix.count))
            return String(localized: "Prep failed for \(title): \(reason)")
        }
        return summary
    }

    /// `<prefix>"<subject>" to <to><suffix>`, split on the last `" to ` so a subject with quotes still parses.
    private static func subjectAndTo(_ text: String, prefix: String, suffix: String) -> (String, String)? {
        guard text.hasPrefix(prefix), text.hasSuffix(suffix), text.count > prefix.count + suffix.count else { return nil }
        let middle = String(text.dropFirst(prefix.count).dropLast(suffix.count))
        guard let split = middle.range(of: "\" to ", options: .backwards) else { return nil }
        return (String(middle[..<split.lowerBound]), String(middle[split.upperBound...]))
    }

    static func draftLine(_ summary: String) -> String? {
        if let (subject, to) = subjectAndTo(summary, prefix: "Drafted an email \"", suffix: ". Open it in Gmail to send it yourself.") {
            return String(localized: "Drafted an email \"\(subject)\" to \(to). Open it in Gmail to send it yourself.", comment: "A custom routine's proposed email draft, waiting in Pending Approvals. The placeholders are the draft's subject and address.")
        }
        if let (subject, to) = subjectAndTo(summary, prefix: "Opened the draft \"", suffix: " in Gmail. Whimbrel did not send it.") {
            return String(localized: "Opened the draft \"\(subject)\" to \(to) in Gmail. Whimbrel did not send it.", comment: "A custom routine's email draft after the person opened it in Gmail. The placeholders are the draft's subject and address.")
        }
        if summary == "A custom routine may only propose an email draft. Nothing was done." {
            return String(localized: "A custom routine may only propose an email draft. Nothing was done.", comment: "A custom routine's run that proposed something other than an email draft.")
        }
        return nil
    }
}

extension CoreRoutineRun {
    var displaySummary: String { RoutineRunText.summary(outputSummary, outputJson: outputJson) }
}

extension CoreRoutineRunWithName {
    var displaySummary: String { RoutineRunText.summary(outputSummary, outputJson: outputJson) }
}

// MARK: - Hosted model defaults (core/api::model_defaults)

/// A chosen model its provider said it doesn't have, and the default answering meanwhile.
struct ModelUnavailableNote: Decodable, Equatable {
    let provider: String
    let model: String
    let using: String
}

extension CoreMemoryStore {
    /// Puts the store's cached defaults file (or core's built-in table) in force for
    /// `HostedModelDefaults.resolve` and the chain builders. Store queue only.
    @discardableResult
    func loadModelDefaults() -> Bool {
        guard let out = whimbrel_model_defaults_json(handle) else { return false }
        whimbrel_core_free_string(out)
        return true
    }

    /// Fetches defaults.json and caches it when usable; one HTTPS request of up to about
    /// 20 s, so call it on a store of its own, never on `accessQueue`'s.
    func refreshModelDefaults() -> Bool {
        whimbrel_model_defaults_refresh(handle)
    }

    /// Chosen models a provider said it doesn't have; empty when none or on failure.
    func modelUnavailableNotes() -> [ModelUnavailableNote] {
        guard let out = whimbrel_model_unavailable_json(handle) else { return [] }
        defer { whimbrel_core_free_string(out) }
        return (try? JSONDecoder().decode([ModelUnavailableNote].self, from: Data(String(cString: out).utf8))) ?? []
    }

    /// A streamed run asked `requested` and `answered` replied (from its "streaming" state
    /// event): a different model records `requested` as unavailable, the same clears it.
    @discardableResult
    func noteModelAnswer(provider: String, requested: String, answered: String?) -> Bool {
        let nowMs = Int64(Date().timeIntervalSince1970 * 1000)
        return provider.withCString { p in
            requested.withCString { r in
                guard let answered else { return whimbrel_model_note_answer(handle, p, r, nil, nowMs) }
                return answered.withCString { whimbrel_model_note_answer(handle, p, r, $0, nowMs) }
            }
        }
    }

    /// Drops `provider`'s "isn't available" note, e.g. when the user picks another model.
    @discardableResult
    func clearModelUnavailable(provider: String) -> Bool {
        provider.withCString { whimbrel_model_unavailable_clear(handle, $0) }
    }
}

// MARK: - Client controls (X6 Task 9; core/ffi/src/client_controls_ffi.rs)

/// Why a client-control call did not run (core `ClientOpError`). Never names a client.
enum ClientOpError: String, Error, Decodable, Equatable {
    /// Not a live client (unknown, deleted, or merged into another).
    case notFound = "not_found"
    /// A delete was refused before it started: this device has no sync id (or only the legacy fallback). Not
    /// retryable until it has one.
    case noDeviceId = "no_device_id"
    /// The request could not be read (a programming error on this side).
    case invalidInput = "invalid_input"
    /// A ticked item is no longer in the client's inventory. Nothing was touched: reload the review screen.
    case selectionChanged = "selection_changed"
    /// The user cancelled while the delete waited for background work. Nothing was touched.
    case cancelled
    /// Background work did not finish in time. Nothing was touched: try again in a moment.
    case busy
    /// An export may not go to a network share (`\\server\share`). Nothing was written.
    case folderNotAllowed = "folder_not_allowed"
    /// The database or a folder could not be read or written; running it again may help.
    case failed

    private enum CodingKeys: String, CodingKey { case kind }

    init(from decoder: Decoder) throws {
        let kind = try decoder.container(keyedBy: CodingKeys.self).decode(String.self, forKey: .kind)
        self = ClientOpError(rawValue: kind) ?? .failed
    }
}

enum ClientItemKind: String, Codable, Equatable, Hashable {
    case meeting, email, thread, capture, episode, conversation, step
    case calendarEvent = "calendar_event"
    case vaultNote = "vault_note"
    case exportFolder = "export_folder"
    /// An item a local MCP client (such as Claude) added.
    case mcpItem = "mcp_item"
    /// A note the person wrote.
    case note
}

/// An item as the review screen sends it back: kind and id only (core matches it against a fresh inventory).
struct ClientItemRef: Codable, Equatable, Hashable {
    let kind: ClientItemKind
    let id: String
}

/// One piece of a client's material. A capture's id may be `i:<n>`.
struct ClientItem: Decodable, Equatable, Hashable {
    let kind: ClientItemKind
    let id: String
    /// Another client that also holds this item (display only).
    let alsoClient: String?
    let dateUnixMs: Int64
    /// A calendar event marked removed: still stored, still deleted ("removed events").
    let removed: Bool
    /// The row's short name (a title, a subject, a step's text) for this screen only. Client text: never in a
    /// receipt, a saved receipt or a log line. Nil: the row shows its kind and date.
    var label: String? = nil
    /// Why it matched: the line of the item's text that names the client, trimmed around the name. Client text,
    /// this screen only, like `label`. Nil: the item has no text naming the client (or core is older).
    var excerpt: String? = nil
    /// A screen capture's app (bundle id), so captures from one app can be grouped. Not client text.
    var app: String? = nil

    var ref: ClientItemRef { ClientItemRef(kind: kind, id: id) }

    private enum CodingKeys: String, CodingKey {
        case kind, id, removed, label, excerpt, app
        case alsoClient = "also_client", dateUnixMs = "date_unix_ms"
    }
}

/// One `[kind, n]` pair of a count list.
struct ClientKindCount: Decodable, Equatable {
    let kind: ClientItemKind
    let count: Int

    init(kind: ClientItemKind, count: Int) {
        self.kind = kind
        self.count = count
    }

    init(from decoder: Decoder) throws {
        var c = try decoder.unkeyedContainer()
        kind = try c.decode(ClientItemKind.self)
        count = try c.decode(Int.self)
    }
}

/// Places Whimbrel cannot clear for the user (core `LeftForYou`).
enum ClientLeftForYou: Decodable, Equatable {
    case mediaFolder(String)
    case vaultFolder(String)
    case exportFolders([String])
    case mailboxOriginals
    case backupsAndCloud
    case relayCopiesBeforeThisRelease
    case filesNotRemoved([String])
    case copiesOnOtherDevices
    /// This many items were removed earlier by keep-for-N-months on this computer only.
    case expiredHereOnly(Int)
    /// The Obsidian vault integration is off on this Mac: the vault was not touched.
    case vaultSyncOff
    /// A kind a newer core added.
    case other

    private enum Keys: String, CodingKey {
        case mediaFolder = "media_folder", vaultFolder = "vault_folder", exportFolders = "export_folders"
        case filesNotRemoved = "files_not_removed", expiredHereOnly = "expired_here_only"
    }

    init(from decoder: Decoder) throws {
        if let unit = try? decoder.singleValueContainer().decode(String.self) {
            switch unit {
            case "mailbox_originals": self = .mailboxOriginals
            case "backups_and_cloud": self = .backupsAndCloud
            case "relay_copies_before_this_release": self = .relayCopiesBeforeThisRelease
            case "copies_on_other_devices": self = .copiesOnOtherDevices
            case "vault_sync_off": self = .vaultSyncOff
            default: self = .other
            }
            return
        }
        let c = try decoder.container(keyedBy: Keys.self)
        if let p = try c.decodeIfPresent(String.self, forKey: .mediaFolder) { self = .mediaFolder(p) }
        else if let p = try c.decodeIfPresent(String.self, forKey: .vaultFolder) { self = .vaultFolder(p) }
        else if let p = try c.decodeIfPresent([String].self, forKey: .exportFolders) { self = .exportFolders(p) }
        else if let p = try c.decodeIfPresent([String].self, forKey: .filesNotRemoved) { self = .filesNotRemoved(p) }
        else if let n = try c.decodeIfPresent(Int.self, forKey: .expiredHereOnly) { self = .expiredHereOnly(n) }
        else { self = .other }
    }
}

struct ClientInventory: Decodable, Equatable {
    let linked: [ClientItem]
    /// Name matches, offered unticked; never deleted unless ticked.
    let possible: [ClientItem]
    let possibleTruncated: Bool
    let counts: [ClientKindCount]
    let leftForYou: [ClientLeftForYou]

    private enum CodingKeys: String, CodingKey {
        case linked, possible, counts
        case possibleTruncated = "possible_truncated"
        case leftForYou = "left_for_you"
    }
}

enum ClientRecordState: String, Decodable, Equatable {
    case removed
    case removedHereOnly = "removed_here_only"
    case stillPresent = "still_present"
}

enum ClientDeleteStage: String, Decodable, Equatable {
    case derivedText = "derived_text"
    case clientRecord = "client_record"
    case cleanup, files
    /// Not retryable: the device needs its sync id first.
    case noDeviceId = "no_device_id"
}

/// What a client delete did (no names, no text).
struct ClientDeleteReceipt: Decodable, Equatable {
    let dateUnixMs: Int64
    let counts: [ClientKindCount]
    /// Of `counts`: not sent to other devices.
    let notSent: [ClientKindCount]
    /// Of `counts`: only ever on this computer.
    let localOnly: [ClientKindCount]
    let client: ClientRecordState
    let leftForYou: [ClientLeftForYou]
    /// Devices that still need to update; nil = not known yet (never show it as 0).
    let pendingDevices: Int?
    let failed: [ClientItemKind]
    let failedStages: [ClientDeleteStage]
    let complete: Bool
    /// "Try again" can finish it (false when only a missing device id is in the way).
    let retryHelps: Bool
    /// The encryption upgrade's unencrypted rollback copy was there and this delete removed it
    /// (X4 design 3.5 step 8). nil from a core that does not send it.
    var rollbackCopyRemoved: Bool? = nil

    private enum CodingKeys: String, CodingKey {
        case counts, client, failed, complete
        case dateUnixMs = "date_unix_ms", notSent = "not_sent", localOnly = "local_only", leftForYou = "left_for_you"
        case pendingDevices = "pending_devices", failedStages = "failed_stages", retryHelps = "retry_helps"
        case rollbackCopyRemoved = "rollback_copy_removed"
    }
}

struct ClientControl: Codable, Equatable {
    var excludeHosted: Bool
    /// nil (or 0): no keep period.
    var keepMonths: Int?

    private enum CodingKeys: String, CodingKey {
        case excludeHosted = "exclude_hosted", keepMonths = "keep_months"
    }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        try c.encode(excludeHosted, forKey: .excludeHosted)
        try c.encode(keepMonths, forKey: .keepMonths)
    }
}

/// What turning exclusion on offers: meetings a hosted model summarised (summarise again with
/// `summarizeMeeting`, which keeps an excluded client's meeting on this Mac) and core's sentence.
struct ClientResummaryOffer: Decodable, Equatable {
    let meetings: [Int64]
    let alreadyLeftNote: String

    private enum CodingKeys: String, CodingKey { case meetings, alreadyLeftNote = "already_left_note" }
}

struct ClientDue: Decodable, Equatable {
    let key: String
    let items: [ClientItem]
}

enum ClientRetentionDecision: Encodable, Equatable {
    case keep
    case snooze(untilMs: Int64)

    private enum CodingKeys: String, CodingKey { case decision, untilMs = "until_ms" }

    func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .keep: try c.encode("keep", forKey: .decision)
        case .snooze(let until):
            try c.encode("snooze", forKey: .decision)
            try c.encode(until, forKey: .untilMs)
        }
    }
}

struct ClientReviewFlag: Decodable, Equatable {
    let clients: Int
    let items: Int
    let raisedAtUnixMs: Int64

    private enum CodingKeys: String, CodingKey { case clients, items, raisedAtUnixMs = "raised_at_unix_ms" }
}

/// What a keep-for-N-months expiry did on this Mac.
struct ClientExpiryReceipt: Decodable, Equatable {
    let dateUnixMs: Int64
    let counts: [ClientKindCount]
    /// Confirmed but no longer due: left.
    let notDue: [ClientKindCount]
    /// Not sent to other devices yet: left, offered again later.
    let waitingToSync: [ClientKindCount]
    /// Stopped at its time budget: call again.
    let more: Bool
    let failed: [ClientItemKind]
    let failedStages: [ClientDeleteStage]
    let leftForYou: [ClientLeftForYou]
    let complete: Bool

    private enum CodingKeys: String, CodingKey {
        case counts, more, failed, complete
        case dateUnixMs = "date_unix_ms", notDue = "not_due", waitingToSync = "waiting_to_sync"
        case failedStages = "failed_stages", leftForYou = "left_for_you"
    }
}

struct ClientExportWritten: Decodable, Equatable {
    let folder: String
    /// Pass to `CoreMemoryStore.clientExportCopyMedia`; nil when there is no media to copy.
    let mediaToken: UInt64?

    private enum CodingKeys: String, CodingKey { case folder, mediaToken = "media_token" }
}

struct ClientExportDone: Decodable, Equatable {
    struct Media: Decodable, Equatable { let files: Int; let skipped: Int; let failed: Int }
    let folder: String
    let media: Media
    /// The text is complete, but some media was not copied.
    let partial: Bool
}

/// Decodes a client-control envelope (`{"ok":true,"data":..}` / `{"ok":false,"error":{"kind":..}}`).
enum ClientResult<T: Decodable> {
    private struct Envelope: Decodable { let ok: Bool; let data: T?; let error: ClientOpError? }

    static func decode(_ json: String) -> Result<T, ClientOpError> {
        guard let e = try? JSONDecoder().decode(Envelope.self, from: Data(json.utf8)) else { return .failure(.failed) }
        if e.ok, let data = e.data { return .success(data) }
        return .failure(e.error ?? .failed)
    }

    static func take(_ out: UnsafeMutablePointer<CChar>?) -> Result<T, ClientOpError> {
        guard let out else { return .failure(.invalidInput) }
        defer { whimbrel_core_free_string(out) }
        return decode(String(cString: out))
    }
}

/// For client-control calls whose data is null: success when ok.
private struct ClientOkOnly: Decodable { let ok: Bool; let error: ClientOpError? }

private func clientTakeNothing(_ out: UnsafeMutablePointer<CChar>?) -> Result<Void, ClientOpError> {
    guard let out else { return .failure(.invalidInput) }
    defer { whimbrel_core_free_string(out) }
    guard let e = try? JSONDecoder().decode(ClientOkOnly.self, from: Data(String(cString: out).utf8)) else { return .failure(.failed) }
    return e.ok ? .success(()) : .failure(e.error ?? .failed)
}

extension CoreMemoryStore {
    /// Runs one job-loop tick unless a client delete or expiry is running, when it returns `idle` and the loop
    /// tries again on its next tick.
    static func jobTick<T>(idle: T, _ body: () -> T) -> T {
        guard whimbrel_client_job_begin() else { return idle }
        defer { whimbrel_client_job_end() }
        return body()
    }

    private static func json<E: Encodable>(_ value: E) -> String? {
        guard let data = try? JSONEncoder().encode(value) else { return nil }
        return String(decoding: data, as: UTF8.self)
    }

    private struct FolderArgs: Encodable {
        let mediaRoots: [String]
        let vault: String?
        let vaultSyncOff: Bool
        enum CodingKeys: String, CodingKey { case mediaRoots = "media_roots", vault, vaultSyncOff = "vault_sync_off" }
        func encode(to encoder: Encoder) throws {
            var c = encoder.container(keyedBy: CodingKeys.self)
            try c.encode(mediaRoots, forKey: .mediaRoots)
            try c.encode(vault, forKey: .vault)
            try c.encode(vaultSyncOff, forKey: .vaultSyncOff)
        }
    }

    /// Everything about client `key`. `mediaRoots[0]` is the media folder named under "left for you".
    /// `vaultSyncOff`: the vault integration is off here (pass no vault); "left for you" says so.
    func clientInventory(key: String, mediaRoots: [URL], vault: URL?, vaultSyncOff: Bool = false) -> Result<ClientInventory, ClientOpError> {
        guard let folders = Self.json(FolderArgs(mediaRoots: mediaRoots.map(\.path), vault: vault?.path, vaultSyncOff: vaultSyncOff)) else {
            return .failure(.invalidInput)
        }
        return ClientResult.take(key.withCString { k in folders.withCString { whimbrel_client_inventory_json(handle, k, $0) } })
    }

    /// Deletes everything about client `key`: its linked material and the ticked possible matches a fresh
    /// inventory still lists. Slow: call on `slowLaneQueue` (with the slow-lane store), never `accessQueue`.
    /// `deviceId` is set on this store first; `groupKeyBase64` nil when sync is not set up. The job loops pause
    /// while it runs.
    func clientDeleteHeld(
        key: String, includePossible: [ClientItemRef], reviewedLinked: [ClientItemRef], deleteExports: Bool, mediaRoots: [URL], vault: URL?,
        vaultSyncOff: Bool = false, deviceId: String, groupKeyBase64: String?, token: UInt64
    ) -> Result<ClientDeleteReceipt, ClientOpError> {
        dispatchPrecondition(condition: .onQueue(Self.slowLaneQueue))
        struct Request: Encodable {
            let key: String; let include_possible: [ClientItemRef]; let reviewed_linked: [ClientItemRef]; let delete_exports: Bool
            let media_roots: [String]; let vault: String?; let vault_sync_off: Bool
        }
        let request = Request(key: key, include_possible: includePossible, reviewed_linked: reviewedLinked, delete_exports: deleteExports,
                              media_roots: mediaRoots.map(\.path), vault: vault?.path, vault_sync_off: vaultSyncOff)
        guard let body = Self.json(request) else {
            // Step 2 cannot run: give back the pause, or every background loop stays stopped until relaunch.
            whimbrel_client_release_pause(token)
            return .failure(.invalidInput)
        }
        return ClientResult.take(body.withCString { r in
            deviceId.withCString { d in
                Self.withOptionalCString(groupKeyBase64) { whimbrel_client_delete_held_json(handle, r, d, $0, token) }
            }
        })
    }

    /// Background ticks running now (what a waiting delete waits for). Cheap; any thread.
    nonisolated static func clientJobsRunning() -> Int { Int(whimbrel_client_jobs_running()) }

    /// Step 1 of a delete: pauses the job loops and blocks until the running ticks are gone, keeping the pause held
    /// under `token`. Needs no store: call it on a plain queue, never the slow lane. False: cancelled.
    nonisolated static func clientPauseWait(token: UInt64) -> Bool { whimbrel_client_pause_wait(token) == 0 }

    /// Cancels the delete with `token` before it starts. False: too late, it has started. Any thread.
    nonisolated static func clientCancelWait(token: UInt64) -> Bool { whimbrel_client_cancel_wait(token) }

    /// Drops the pause held under `token` (the delete could not go on).
    nonisolated static func clientReleasePause(token: UInt64) { whimbrel_client_release_pause(token) }

    /// Devices that still need to update before they apply client deletes; nil when not known yet.
    func clientPendingDevices() -> Int? {
        guard let out = whimbrel_client_pending_devices_json(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Reply: Decodable { let pending_devices: Int? }
        return (try? JSONDecoder().decode(Reply.self, from: Data(String(cString: out).utf8)))?.pending_devices
    }

    /// Devices on the relay without the topics marker: while any is there, every client's settings row (an
    /// exclusion too) is held on this Mac and reaches no other device. Removed devices still count. Nil when not
    /// measured yet or unreadable: never shown as 0.
    func clientTopicRowsHeldDevices() -> Int? {
        guard let out = whimbrel_client_pending_devices_json(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Reply: Decodable { let topic_rows_held_devices: Int? }
        return (try? JSONDecoder().decode(Reply.self, from: Data(String(cString: out).utf8)))?.topic_rows_held_devices
    }

    /// The sync device ids (public keys) of the devices `clientPendingDevices` counts; nil when not known yet.
    func clientPendingDeviceIds() -> [String]? {
        guard let out = whimbrel_client_pending_device_ids_json(handle) else { return nil }
        defer { whimbrel_core_free_string(out) }
        struct Reply: Decodable { let devices: [String]? }
        return (try? JSONDecoder().decode(Reply.self, from: Data(String(cString: out).utf8)))?.devices
    }

    /// "Remove this device": stops counting `deviceId` (one of `clientPendingDeviceIds`) in the devices still to
    /// update, on every device after this Mac's next sync round. Releases nothing. The count after it.
    func clientRetireDevice(_ deviceId: String) -> Result<Int?, ClientOpError> {
        struct Reply: Decodable { let pending_devices: Int? }
        let r: Result<Reply, ClientOpError> = ClientResult.take(deviceId.withCString { whimbrel_client_retire_device_json(handle, $0) })
        return r.map(\.pending_devices)
    }

    func clientControl(key: String) -> Result<ClientControl, ClientOpError> {
        ClientResult.take(key.withCString { whimbrel_client_control_get_json(handle, $0) })
    }

    /// Saves the client's settings (they sync) and republishes the hosted-model gate.
    func setClientControl(key: String, _ control: ClientControl) -> Result<ClientControl, ClientOpError> {
        guard let body = Self.json(control) else { return .failure(.invalidInput) }
        return ClientResult.take(key.withCString { k in body.withCString { whimbrel_client_control_set_json(handle, k, $0) } })
    }

    func clientResummaryOffer(key: String) -> Result<ClientResummaryOffer, ClientOpError> {
        ClientResult.take(key.withCString { whimbrel_client_resummary_offer_json(handle, $0) })
    }

    /// Every client's items past its keep period. Read only.
    func clientDueItems() -> Result<[ClientDue], ClientOpError> {
        ClientResult.take(whimbrel_client_due_items_json(handle))
    }

    func clientDueItems(key: String) -> Result<[ClientItem], ClientOpError> {
        ClientResult.take(key.withCString { whimbrel_client_due_items_for_json(handle, $0) })
    }

    /// "Keep these" or "Snooze" for one item, on this Mac only.
    func clientRetentionDecide(key: String, item: ClientItemRef, decision: ClientRetentionDecision) -> Result<Void, ClientOpError> {
        guard let i = Self.json(item), let d = Self.json(decision) else { return .failure(.invalidInput) }
        return clientTakeNothing(key.withCString { k in
            i.withCString { ip in d.withCString { whimbrel_client_retention_decide_json(handle, k, ip, $0) } }
        })
    }

    /// The weekly "items ready to review" flag; `.success(nil)` when it is not up.
    func clientReviewFlag() -> Result<ClientReviewFlag?, ClientOpError> {
        guard let out = whimbrel_client_review_flag_json(handle) else { return .failure(.invalidInput) }
        defer { whimbrel_core_free_string(out) }
        struct Envelope: Decodable { let ok: Bool; let data: ClientReviewFlag?; let error: ClientOpError? }
        guard let e = try? JSONDecoder().decode(Envelope.self, from: Data(String(cString: out).utf8)) else { return .failure(.failed) }
        return e.ok ? .success(e.data) : .failure(e.error ?? .failed)
    }

    /// "Later": puts the review prompt off for a week.
    func clientReviewFlagDismiss() -> Result<Void, ClientOpError> {
        clientTakeNothing(whimbrel_client_review_flag_dismiss_json(handle))
    }

    /// Deletes confirmed due items on this Mac only. Slow: `slowLaneQueue`. Call again while `more`.
    func clientExpire(key: String, items: [ClientItemRef], mediaRoots: [URL], vault: URL?, vaultSyncOff: Bool = false,
                      syncOn: Bool, budgetMs: UInt64) -> Result<ClientExpiryReceipt, ClientOpError> {
        dispatchPrecondition(condition: .onQueue(Self.slowLaneQueue))
        struct Request: Encodable {
            let key: String; let items: [ClientItemRef]; let media_roots: [String]; let vault: String?; let vault_sync_off: Bool
        }
        let request = Request(key: key, items: items, media_roots: mediaRoots.map(\.path), vault: vault?.path, vault_sync_off: vaultSyncOff)
        guard let body = Self.json(request) else {
            return .failure(.invalidInput)
        }
        return ClientResult.take(body.withCString { whimbrel_client_expire_json(handle, $0, syncOn, budgetMs) })
    }

    /// Writes a client export's text into a new folder inside `destParent` (needs the store: slow lane). Copy
    /// the media next with `clientExportCopyMedia(token:)` on a background queue, with the store released.
    func clientExportWrite(key: String, destParent: URL, includePossible: [ClientItemRef], includeMedia: Bool, mediaRoots: [URL]) -> Result<ClientExportWritten, ClientOpError> {
        dispatchPrecondition(condition: .onQueue(Self.slowLaneQueue))
        struct Request: Encodable {
            let key: String; let dest_parent: String; let include_possible: [ClientItemRef]
            let include_media: Bool; let media_roots: [String]
        }
        let request = Request(key: key, dest_parent: destParent.path, include_possible: includePossible,
                              include_media: includeMedia, media_roots: mediaRoots.map(\.path))
        guard let body = Self.json(request) else { return .failure(.invalidInput) }
        return ClientResult.take(body.withCString { whimbrel_client_export_write_json(handle, $0) })
    }

    /// Copies the media of an export `clientExportWrite` wrote. Needs no store.
    static func clientExportCopyMedia(token: UInt64) -> Result<ClientExportDone, ClientOpError> {
        ClientResult.take(whimbrel_client_export_copy_media_json(token))
    }
}

/// Counts the model requests the user is waiting on (an Ask question, a digest, a re-summarize, a
/// meeting question, a post-meeting summary). A background model job checks it before it starts a
/// request and tries again later while it is busy, because the local model serves one request at a
/// time: a question must not wait behind a prompt that started after it was typed. A request already
/// running is never cancelled. An entry older than `maxHold` is ignored, so a view that went away
/// mid-question cannot hold background work back for good.
final class UserModelGate: @unchecked Sendable {
    static let shared = UserModelGate()
    static let maxHold: TimeInterval = 15 * 60
    /// How long a background job waits before it asks again while the gate is busy.
    static let retryDelay: TimeInterval = 15

    private let lock = NSLock()
    private var entries: [UUID: Date] = [:]

    init() {}

    /// Call when the user's request is queued or started; pass the token to `leave` when it ends.
    @discardableResult
    func enter(now: Date = Date()) -> UUID {
        let token = UUID()
        lock.lock(); defer { lock.unlock() }
        entries[token] = now
        return token
    }

    /// Safe to call twice, or with nil.
    func leave(_ token: UUID?) {
        guard let token else { return }
        lock.lock(); defer { lock.unlock() }
        entries[token] = nil
    }

    /// Whether a user request is queued or running (entries past `maxHold` do not count).
    func isBusy(now: Date = Date()) -> Bool {
        lock.lock(); defer { lock.unlock() }
        entries = entries.filter { now.timeIntervalSince($0.value) < Self.maxHold }
        return !entries.isEmpty
    }

    /// Runs `body` on the slow lane as a user-initiated model call: counted from now (queued) until it returns.
    static func runOnSlowLane(_ body: @escaping () -> Void) {
        let token = shared.enter()
        CoreMemoryStore.slowLaneQueue.async {
            defer { shared.leave(token) }
            body()
        }
    }
}

/// Which connection and queue a background model job uses: its own lane when the extra connection
/// opened, else the slow lane as before.
enum BackgroundModelLane {
    case dedicated
    case slowFallback

    static func choose(dedicatedOpened: Bool) -> BackgroundModelLane { dedicatedOpened ? .dedicated : .slowFallback }

    var queue: DispatchQueue {
        switch self {
        case .dedicated: return CoreMemoryStore.backgroundModelQueue
        case .slowFallback: return CoreMemoryStore.slowLaneQueue
        }
    }

    /// What a background model job does at its start: run, or wait and ask again.
    enum Start: Equatable { case run, retryLater(seconds: TimeInterval) }

    /// Gated on either lane: the gate only defers (it never blocks), so a job on the slow fallback lane
    /// cannot wait for itself.
    static func start(userBusy: Bool) -> Start {
        userBusy ? .retryLater(seconds: UserModelGate.retryDelay) : .run
    }
}

/// Set once when a queued block starts running; read from another thread.
final class LaneStartFlag: @unchecked Sendable {
    private let lock = NSLock()
    private var started = false
    init() {}
    func set() { lock.lock(); started = true; lock.unlock() }
    var isSet: Bool { lock.lock(); defer { lock.unlock() }; return started }
}

// MARK: Marked moments (live meeting)

/// A moment the person marked during a meeting. `atCs` is centiseconds from the start of the recording on the
/// meeting-absolute clock (paused time included), the clock live alerts and transcript seek use. Local to this device.
struct CoreMeetingMarker: Decodable, Identifiable, Equatable {
    let id: Int64
    let meetingId: Int64
    let atCs: Int64
    let label: String?
    let createdUnixMs: Int64

    enum CodingKeys: String, CodingKey {
        case id, label
        case meetingId = "meeting_id"
        case atCs = "at_cs"
        case createdUnixMs = "created_unix_ms"
    }
}

extension CoreMemoryStore {
    /// Call on `CoreMemoryStore.accessQueue`.
    func addMeetingMarker(meetingId: Int64, atCs: Int64, label: String?, createdUnixMs: Int64) -> CoreMeetingMarker? {
        let json = Self.withOptionalCString(label) { whimbrel_meeting_marker_add(handle, meetingId, atCs, $0, createdUnixMs) }
        guard let json else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    func meetingMarkers(meetingId: Int64) -> [CoreMeetingMarker]? {
        guard let json = whimbrel_meeting_marker_list(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }

    @discardableResult
    func deleteMeetingMarker(id: Int64) -> Bool { whimbrel_meeting_marker_delete(handle, id) }

    @discardableResult
    func setMeetingMarkerLabel(id: Int64, label: String?) -> Bool {
        Self.withOptionalCString(label) { whimbrel_meeting_marker_set_label(handle, id, $0) }
    }
}

// MARK: Line sources (finished note)

/// The transcript line a summary line came from, as core returns it. `segmentId` is the id in the transcript page.
struct CoreLineSource: Decodable, Equatable {
    let segmentId: Int64
    let startCs: Int64
    let speakerLabel: String
    let text: String

    enum CodingKeys: String, CodingKey {
        case segmentId = "segment_id"
        case startCs = "start_cs"
        case speakerLabel = "speaker_label"
        case text
    }
}

struct CoreSourcedText: Decodable, Equatable {
    let text: String
    let source: CoreLineSource?
}

struct CoreSourcedActionItem: Decodable, Equatable {
    let itemId: Int64?
    let text: String
    let owner: String?
    let due: String?
    let source: CoreLineSource?

    enum CodingKeys: String, CodingKey {
        case itemId = "item_id"
        case text, owner, due, source
    }
}

/// `whimbrel_meeting_note_sources`: the current lines with the sources that still hold on this device.
struct CoreNoteSources: Decodable, Equatable {
    var decisions: [CoreSourcedText] = []
    var openQuestions: [CoreSourcedText] = []
    var actionItems: [CoreSourcedActionItem] = []

    enum CodingKeys: String, CodingKey {
        case decisions
        case openQuestions = "open_questions"
        case actionItems = "action_items"
    }

    init() {}

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        decisions = try c.decodeIfPresent([CoreSourcedText].self, forKey: .decisions) ?? []
        openQuestions = try c.decodeIfPresent([CoreSourcedText].self, forKey: .openQuestions) ?? []
        actionItems = try c.decodeIfPresent([CoreSourcedActionItem].self, forKey: .actionItems) ?? []
    }
}

extension CoreMemoryStore {
    /// Call on `CoreMemoryStore.accessQueue`. Nil on an error or a missing meeting.
    func meetingNoteSources(meetingId: Int64) -> CoreNoteSources? {
        guard let json = whimbrel_meeting_note_sources(handle, meetingId) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }
}

// MARK: Screen 5: memory search and Ask

extension CoreMemoryStore {
    private static func jsonString<T: Encodable>(_ value: T) -> String? {
        (try? JSONEncoder().encode(value)).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// One page of memory search (`whimbrel_memory_find`): keyword and meaning results merged, per-kind counts, mentions of a person
    /// apart. An empty query with a filter lists by time (Home's memory block Open). Reads the store: `accessQueue`. Nil on a bad call.
    func memoryFind(query: String, filter: CoreFindFilter?, order: String, offset: Int, limit: Int) -> CoreFindPage? {
        guard let json = query.withCString({ q in
            Self.withOptionalCString(filter?.json) { f in
                order.withCString { o in whimbrel_memory_find(handle, q, f, o, offset, limit) }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }


    /// `askQuestionDetailed`, bounded by the filter and the numbered sources it saw (`whimbrel_llm_answer_sourced`). Holds a store across a
    /// model call: the slow lane. `requireLocal` answers on this computer or fails.
    func askQuestionSourced(
        _ query: String, model: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig,
        filter: CoreFindFilter?, requireLocal: Bool
    ) -> Result<CoreSourcedAnswer, CoreLLMError>? {
        guard let historyString = Self.jsonString(history), let routingString = Self.jsonString(routing) else { return nil }
        guard let json = query.withCString({ q in
            model.withCString { m in
                historyString.withCString { h in
                    routingString.withCString { r in
                        Self.withOptionalCString(filter?.json) { f in
                            whimbrel_llm_answer_sourced(handle, q, m, contextLimit, h, r, f, requireLocal)
                        }
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeSourcedLLMResult(json)
    }

    /// `prepareAsk`, bounded and numbered (`whimbrel_llm_prepare_ask_sourced`). Finish with `finalizeAskSourced` or `discardAsk`.
    func prepareAskSourced(
        _ query: String, contextLimit: Int = 5, history: [CoreChatTurn] = [], routing: CoreRoutingConfig, filter: CoreFindFilter?, requireLocal: Bool
    ) -> Result<CorePrepareSourcedData, CoreLLMError>? {
        guard let historyString = Self.jsonString(history), let routingString = Self.jsonString(routing) else { return nil }
        guard let json = query.withCString({ q in
            historyString.withCString { h in
                routingString.withCString { r in
                    Self.withOptionalCString(filter?.json) { f in
                        whimbrel_llm_prepare_ask_sourced(handle, q, contextLimit, h, r, f, requireLocal)
                    }
                }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decodeSourcedLLMResult(json)
    }

    /// `finalizeAsk` with the cited numbers (`whimbrel_llm_finalize_ask_sourced`). Plain JSON, not an envelope.
    func finalizeAskSourced(prepareId: String, finalText: String, model: String, inputTokens: Int64, outputTokens: Int64) -> CoreFinalizeSourced? {
        guard let json = prepareId.withCString({ p in
            finalText.withCString { t in
                model.withCString { m in whimbrel_llm_finalize_ask_sourced(handle, p, t, m, inputTokens, outputTokens) }
            }
        }) else { return nil }
        defer { whimbrel_core_free_string(json) }
        Self.afterGovernedCall?()
        return decode(json)
    }

    /// Saves an answered exchange with only the ids of the sources it cited (`whimbrel_conversations_append_exchange_sourced`).
    func appendConversationExchangeSourced(
        conversationId: Int64, query: String, answer: String, citedSources: [CoreCitedSource], model: String?, provider: String?,
        answeredLocally: Bool, leftOut: Int
    ) -> Bool {
        guard let sources = Self.jsonString(citedSources) else { return false }
        return query.withCString { q in
            answer.withCString { a in
                sources.withCString { s in
                    Self.withOptionalCString(model) { m in
                        Self.withOptionalCString(provider) { p in
                            whimbrel_conversations_append_exchange_sourced(handle, conversationId, q, a, s, m, p, answeredLocally, Int64(leftOut))
                        }
                    }
                }
            }
        }
    }

    /// A conversation with its cited sources' cards re-read from the live rows (`whimbrel_conversations_get_sourced`).
    func getConversationSourced(id: Int64) -> CoreSourcedConversation? {
        guard let json = whimbrel_conversations_get_sourced(handle, id) else { return nil }
        defer { whimbrel_core_free_string(json) }
        return decode(json)
    }
}
