package com.mpointer.whimbrel.mobile.read

import kotlinx.serialization.decodeFromString
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.longOrNull

// What the phone reads from its replica. Same JSON keys as the Mac's CoreBridge shapes (and
// PhoneModels.swift); only the fields the screens use. Unknown keys are ignored and absent
// list fields decode as empty.

@Serializable
data class PhoneMeetingCopy(
    val id: Long,
    @SerialName("device_id") val deviceId: String,
    val title: String,
)

/**
 * A summary written as headings and bullets (Markdown), read as plain lines for a screen that draws one paragraph of
 * text. A heading is its own line with a blank line before it, a bullet starts with a bullet sign and nests two spaces a
 * level, and bold and code marks are dropped. A summary with none of these comes out as it went in.
 */
fun plainSummary(text: String): String {
    val out = mutableListOf<String>()
    fun marks(t: String) = t.replace("**", "").replace("__", "").replace("`", "")
    for (raw in text.replace("\r\n", "\n").split("\n")) {
        val expanded = raw.replace("\t", "  ")
        val indent = expanded.takeWhile { it == ' ' }.length
        val body = expanded.trim()
        if (body.isEmpty()) {
            if (out.isNotEmpty() && out.last().isNotEmpty()) out.add("")
            continue
        }
        val hashes = body.takeWhile { it == '#' }.length
        val afterHashes = body.drop(hashes)
        if (hashes in 1..6 && afterHashes.startsWith(" ") && afterHashes.isNotBlank()) {
            if (out.isNotEmpty() && out.last().isNotEmpty()) out.add("")
            out.add(marks(afterHashes.trim()))
        } else if (body.length > 2 && body[0] in "-*\u2022" && body[1] == ' ' && body.drop(2).isNotBlank()) {
            out.add("  ".repeat(minOf(indent / 2, 4)) + "\u2022 " + marks(body.drop(2).trim()))
        } else {
            out.add(marks(body))
        }
    }
    while (out.isNotEmpty() && out.last().isEmpty()) out.removeAt(out.size - 1)
    return out.joinToString("\n")
}

@Serializable
data class PhoneMeeting(
    val id: Long,
    @SerialName("device_id") val deviceId: String,
    @SerialName("start_unix_ms") val startUnixMs: Long,
    @SerialName("end_unix_ms") val endUnixMs: Long? = null,
    val title: String,
    val attendees: List<String> = emptyList(),
    val status: String = "",
    @SerialName("summary_tldr") val summaryTldr: String? = null,
    @SerialName("summary_decisions") val summaryDecisions: List<String> = emptyList(),
    @SerialName("summary_action_items") val summaryActionItems: List<String> = emptyList(),
    @SerialName("summary_open_questions") val summaryOpenQuestions: List<String> = emptyList(),
    /** Other recordings of the same call; only set by the grouped list. */
    @SerialName("also_recorded") val alsoRecorded: List<PhoneMeetingCopy>? = null,
)

/** The earlier recording a coming meeting links to as "Last time". */
@Serializable
data class PhoneLastRecording(
    @SerialName("meeting_id") val meetingId: Long,
    @SerialName("start_unix_ms") val startUnixMs: Long,
)

@Serializable
data class PhoneTranscriptSegment(
    val id: Long,
    @SerialName("start_cs") val startCs: Long,
    @SerialName("speaker_label") val speakerLabel: String,
    val text: String,
)

@Serializable
data class PhoneTranscriptPage(val segments: List<PhoneTranscriptSegment>, val total: Int)

@Serializable
data class PhoneActionItem(
    val id: Long,
    val text: String,
    val completed: Boolean,
    @SerialName("order_index") val orderIndex: Long,
)

@Serializable
data class PhoneRoutineRun(
    val id: Long,
    @SerialName("routine_name") val routineName: String,
    @SerialName("ran_at_unix_ms") val ranAtUnixMs: Long,
    val status: String,
    @SerialName("output_summary") val outputSummary: String,
    @SerialName("origin_device_id") val originDeviceId: String? = null,
) {
    val succeeded: Boolean get() = status == "success"
}

@Serializable
data class PhoneMeetingBrief(
    val summary: Claim,
    val attendees: List<AttendeeNote>,
    @SerialName("open_items") val openItems: List<Claim>,
    @SerialName("open_questions") val openQuestions: List<Claim>,
) {
    @Serializable data class Claim(val text: String)
    @Serializable data class AttendeeNote(val who: String, val note: String)
}

@Serializable
data class PhoneMeetingPrep(
    @SerialName("event_id") val eventId: String,
    val title: String,
    @SerialName("start_unix_ms") val startUnixMs: Long,
    @SerialName("brief_json") val briefJson: String,
) {
    /** The brief is itself a JSON string; null when it doesn't parse. */
    val brief: PhoneMeetingBrief? get() = runCatching { readJson.decodeFromString<PhoneMeetingBrief>(briefJson) }.getOrNull()
}

@Serializable
data class PhoneCalendarEvent(
    @SerialName("external_id") val externalId: String,
    val source: String,
    val title: String,
    @SerialName("start_unix_ms") val startUnixMs: Long,
    val attendees: List<String>,
    /** The local row id; the highest wins when two rows carry the same meeting. Absent from older cores. */
    @SerialName("row_id") val rowId: Long? = null,
)

/** The cross-device identity of a meeting: the device that recorded it and its id there. */
@Serializable
data class PhoneMeetingRef(
    @SerialName("device_id") val deviceId: String,
    @SerialName("source_meeting_id") val sourceMeetingId: Long,
)

/**
 * A topic page as the computer built it (core's `TopicPageSnapshot`): read-only on the phone. Reminders read
 * the name, the next meeting and what you owe; the Topics screens read the rest. The two shapes a newer core
 * could change under us (the lead's `kind`, the attendee pairs) are kept as raw JSON and read leniently, so an
 * unknown one loses that line and not the page.
 */
@Serializable
data class PhoneTopicSnapshot(
    @SerialName("topic_key") val topicKey: String,
    val name: String,
    @SerialName("next_meeting") val nextMeeting: NextMeeting? = null,
    @SerialName("you_owe") val youOwe: List<Step> = emptyList(),
    val kind: String? = null,
    @SerialName("lead") val leadJson: JsonElement? = null,
    val role: Role? = null,
    @SerialName("owed_to_you") val owedToYou: List<Step> = emptyList(),
    val done: List<Step> = emptyList(),
    val recent: List<Recent> = emptyList(),
    @SerialName("recent_total") val recentTotal: Long = 0,
    /** True when the computer dropped steps or recent items to fit the size cap. */
    val truncated: Boolean = false,
    @SerialName("built_at_unix_ms") val builtAtUnixMs: Long = 0,
    /** The name of the computer that built it. */
    @SerialName("built_by") val builtBy: String = "",
) {
    /** The page's one-line lead (core's `SummaryLead`, tagged by `kind`): a dated fact or a step. */
    sealed interface Lead {
        data class Dated(val label: String, val date: String) : Lead
        data class NextStep(val text: String, val dueDate: String?) : Lead
    }

    @Serializable data class Role(val text: String = "", val edited: Boolean = false)

    data class OrgCount(val domain: String, val count: Long)

    @Serializable
    data class NextMeeting(
        val title: String,
        @SerialName("start_unix_ms") val startUnixMs: Long,
        /** Core sends each as a two-element array: `["acme.com", 3]`. */
        @SerialName("attendees_by_org") val attendeesByOrgJson: JsonElement? = null,
        /** Attendees whose address is one of the user's. */
        val me: Long = 0,
    ) {
        /** Attendees other than the user, by email domain, largest first. A pair that does not parse is left out. */
        val attendeesByOrg: List<OrgCount>
            get() = (attendeesByOrgJson as? JsonArray).orEmpty().mapNotNull { pair ->
                val a = pair as? JsonArray ?: return@mapNotNull null
                val domain = (a.getOrNull(0) as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return@mapNotNull null
                val count = (a.getOrNull(1) as? JsonPrimitive)?.longOrNull ?: return@mapNotNull null
                OrgCount(domain, count)
            }
    }

    @Serializable
    data class Step(
        val text: String,
        @SerialName("due_date") val dueDate: String? = null,
        @SerialName("source_kind") val sourceKind: String = "",
        @SerialName("source_title") val sourceTitle: String? = null,
        @SerialName("asked_at_unix_ms") val askedAtUnixMs: Long? = null,
        val meeting: PhoneMeetingRef? = null,
    )

    @Serializable
    data class Recent(
        val kind: String = "",
        val title: String = "",
        /** An email's first sender, by display name. */
        val sender: String? = null,
        @SerialName("ts_unix_ms") val tsUnixMs: Long = 0,
        val meeting: PhoneMeetingRef? = null,
    )

    /** Null for no lead, and for a kind this build does not know. */
    val lead: Lead?
        get() {
            val o = leadJson as? JsonObject ?: return null
            fun text(key: String) = (o[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
            return when (text("kind")) {
                "date" -> Lead.Dated(text("label") ?: return null, text("date") ?: return null)
                "step" -> Lead.NextStep(text("text") ?: return null, text("due_date"))
                else -> null
            }
        }

    /**
     * The next meeting unless it has started by [nowMs]: the page is frozen when it was built, so a meeting that
     * has passed since is treated as no next meeting.
     */
    fun upcomingMeeting(nowMs: Long): NextMeeting? = nextMeeting?.takeIf { it.startUnixMs > nowMs }

    companion object {
        /** Only what reminders read. A page whose other fields no longer parse still reminds. */
        @Serializable
        private data class Core(
            @SerialName("topic_key") val topicKey: String,
            val name: String,
            @SerialName("next_meeting") val nextMeeting: CoreMeeting? = null,
            @SerialName("you_owe") val youOwe: List<CoreStep> = emptyList(),
        )
        @Serializable private data class CoreMeeting(val title: String, @SerialName("start_unix_ms") val startUnixMs: Long)
        @Serializable private data class CoreStep(val text: String, @SerialName("due_date") val dueDate: String? = null)

        /**
         * Every page in the core's reply, one at a time: a page that does not parse in full falls back to the
         * fields reminders read, and one that does not parse at all is left out. Null when the reply is not a list.
         */
        fun decodeList(json: String?): List<PhoneTopicSnapshot>? {
            val array = json?.let { runCatching { readJson.parseToJsonElement(it) }.getOrNull() } as? JsonArray ?: return null
            return array.mapNotNull { element ->
                runCatching { readJson.decodeFromJsonElement(serializer(), element) }.getOrNull()
                    ?: runCatching { readJson.decodeFromJsonElement(Core.serializer(), element) }.getOrNull()?.let { c ->
                        PhoneTopicSnapshot(
                            c.topicKey, c.name, c.nextMeeting?.let { NextMeeting(it.title, it.startUnixMs) },
                            c.youOwe.map { Step(it.text, it.dueDate) },
                        )
                    }
            }
        }
    }
}

/** A capture row as the phone shows it. */
@Serializable
data class PhoneCaptureItem(
    @SerialName("window_title") val windowTitle: String = "",
    @SerialName("app_bundle_id") val appBundleId: String = "",
    val url: String? = null,
    val text: String = "",
) {
    val title: String get() = windowTitle.ifEmpty { appBundleId }
}

internal val readJson = Json { ignoreUnknownKeys = true }

/**
 * One row of the phones' list from core (`whimbrel_client_threads_phone_json`), which works out [status] and the
 * order. A null [status] means the computer that sent the page has no summaries: only the name means anything.
 */
@Serializable
data class PhoneClientRow(
    @SerialName("topic_key") val topicKey: String,
    val name: String,
    val status: String? = null,
    val overdue: Long = 0,
    @SerialName("due_date") val dueDate: String? = null,
    @SerialName("quiet_days") val quietDays: Long? = null,
    @SerialName("quiet_here_only") val quietHereOnly: Boolean = false,
    @SerialName("you_owe") val youOwe: Long = 0,
    @SerialName("owed_to_you") val owedToYou: Long = 0,
    @SerialName("next_meeting") val nextMeeting: Meeting? = null,
) {
    @Serializable data class Meeting(val title: String, @SerialName("start_unix_ms") val startUnixMs: Long)

    @Serializable private data class Reply(val rows: List<PhoneClientRow>)

    companion object {
        /** In core's order; null when the reply is missing or does not parse. */
        fun decodeList(json: String?): List<PhoneClientRow>? =
            json?.let { runCatching { readJson.decodeFromString<Reply>(it).rows }.getOrNull() }
    }
}

// Notes (issue 1402). Phones only read them. `toString` leaves the text out, so it cannot reach a log.

/** A note as a list shows it (core's `NoteSummary`). */
@Serializable
data class PhoneNoteSummary(
    val id: String,
    val title: String,
    /** The text after the title, on one line, cut. */
    val preview: String = "",
    @SerialName("edited_ms") val editedMs: Long,
    /** Set on the other copy of a note that two computers edited at once. */
    @SerialName("conflict_of") val conflictOf: String? = null,
    /** The keys of its topics. None: the note is unfiled. */
    @SerialName("topic_keys") val topicKeys: List<String> = emptyList(),
) {
    override fun toString() = "PhoneNoteSummary($id)"
}

/** One note with its whole text. */
@Serializable
data class PhoneNote(
    val id: String,
    val body: String,
    @SerialName("edited_ms") val editedMs: Long,
    @SerialName("conflict_of") val conflictOf: String? = null,
) {
    override fun toString() = "PhoneNote($id)"
}

/** What reading one note answered. [Failed] is a read that did not work, not a note that is gone. */
sealed interface PhoneNoteRead {
    data class Found(val note: PhoneNote) : PhoneNoteRead
    data object Missing : PhoneNoteRead
    data object Failed : PhoneNoteRead

    companion object {
        @Serializable
        private data class Reply(val status: String, val note: PhoneNote? = null)

        private val json = Json { ignoreUnknownKeys = true }

        fun decode(reply: String?): PhoneNoteRead {
            val read = reply?.let { runCatching { json.decodeFromString<Reply>(it) }.getOrNull() } ?: return Failed
            return read.note?.let(::Found) ?: if (read.status == "missing") Missing else Failed
        }
    }
}
