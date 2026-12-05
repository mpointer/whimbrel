package com.mpointer.whimbrel.mobile.ask

import com.mpointer.whimbrel.mobile.read.PhoneCalendarEvent
import com.mpointer.whimbrel.mobile.read.PhoneReadStore
import java.time.Instant
import java.time.ZoneId
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.buildJsonArray
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put

/**
 * The calendar a phone's Ask carries, so the core answers "what meetings do I have tomorrow?" from it (the
 * `calendar` object of the routing JSON, core/api routing `parse_calendar`). The phone has no calendar of its own:
 * it holds the meetings its computers synced (up to 14 days ahead). Ask takes only part of that: the list covers
 * today and tomorrow, is meetings only (an appointment with nobody else on it may be missing), and says no calendar
 * is connected until a computer has synced one. Mirrors the iPhone's `PhoneAskCalendar`. Read on the store thread
 * when the question is prepared.
 */
object PhoneAskCalendar {
    /** A synced meeting has no end: it runs this long (core's `SYNCED_MEETING_DEFAULT_LEN_MS`). */
    const val ASSUMED_LENGTH_MS = 30L * 60 * 1000
    const val EVENT_LIMIT = 200

    /** The words for a phone with no calendar data, until the app sets its own (the resource). */
    const val DEFAULT_CONNECT_HINT = "Connect a calendar in Whimbrel on your computer. It shows up here after the next sync."

    /** The covered stretch in [zone]: the start of today to the end of tomorrow. */
    fun window(nowMs: Long, zone: ZoneId): Pair<Long, Long> {
        val today = Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate()
        return today.atStartOfDay(zone).toInstant().toEpochMilli() to today.plusDays(2).atStartOfDay(zone).toInstant().toEpochMilli()
    }

    /** The calendar object. [hasCalendarData] is whether the replica holds any calendar event at all; without one the answer says none is connected. */
    fun calendar(events: List<PhoneCalendarEvent>, hasCalendarData: Boolean, nowMs: Long, zone: ZoneId, connectHint: String): JsonObject {
        val (from, until) = window(nowMs, zone)
        // Core lists an event with the same start and title once; the store leaves out the rows a computer removed.
        val listed = events.filter { it.startUnixMs in from until until }
        return buildJsonObject {
            put("connected", hasCalendarData || listed.isNotEmpty())
            put("from_unix_ms", from)
            put("until_unix_ms", until)
            put("meetings_only", true)
            put("connect_hint", connectHint)
            put("events", buildJsonArray {
                for (e in listed) add(buildJsonObject {
                    put("id", e.externalId)
                    put("title", e.title)
                    put("start_unix_ms", e.startUnixMs)
                    put("end_unix_ms", e.startUnixMs + ASSUMED_LENGTH_MS)
                    put("all_day", false)
                    put("attendees", JsonArray(e.attendees.map(::JsonPrimitive)))
                    put("source", e.source)
                })
            })
        }
    }

    /** The calendar read from the replica. */
    fun calendar(store: PhoneReadStore, nowMs: Long, zone: ZoneId, connectHint: String): JsonObject {
        val (from, until) = window(nowMs, zone)
        val events = store.upcomingEvents(from, until, EVENT_LIMIT)
        val any = events.isNotEmpty() || store.upcomingEvents(0, Long.MAX_VALUE, 1).isNotEmpty()
        return calendar(events, any, nowMs, zone, connectHint)
    }

    /** [routingJson] with the calendar added; unchanged when it is not a JSON object or already has one. */
    fun routing(routingJson: String, calendar: JsonObject): String {
        val routing = runCatching { Json.parseToJsonElement(routingJson) as? JsonObject }.getOrNull() ?: return routingJson
        if ("calendar" in routing) return routingJson
        return JsonObject(routing + ("calendar" to calendar)).toString()
    }
}
