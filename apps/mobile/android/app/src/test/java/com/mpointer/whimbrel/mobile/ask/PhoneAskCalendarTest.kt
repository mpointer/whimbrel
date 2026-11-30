package com.mpointer.whimbrel.mobile.ask

import com.mpointer.whimbrel.mobile.read.PhoneCalendarEvent
import com.mpointer.whimbrel.mobile.read.ScriptedStore
import java.time.ZoneId
import java.time.ZonedDateTime
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.boolean
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive
import kotlinx.serialization.json.long
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneAskCalendarTest {
    private val zone = ZoneId.of("America/New_York")
    /** Sunday 2026-11-29, 10:00 in New York. */
    private val now = ZonedDateTime.of(2026, 11, 29, 10, 0, 0, 0, zone).toInstant().toEpochMilli()
    private fun at(day: Int, hour: Int) = ZonedDateTime.of(2026, 11, day, hour, 0, 0, 0, zone).toInstant().toEpochMilli()
    private fun event(id: String, title: String, start: Long) =
        PhoneCalendarEvent(externalId = id, source = "google_calendar", title = title, startUnixMs = start, attendees = listOf("Ann Lee"))

    @Test
    fun theWindowIsTodayAndTomorrowInLocalTime() {
        val (from, until) = PhoneAskCalendar.window(now, zone)
        assertEquals(at(29, 0), from)
        assertEquals(ZonedDateTime.of(2026, 12, 1, 0, 0, 0, 0, zone).toInstant().toEpochMilli(), until)
    }

    @Test
    fun eventsAreListedWithADefaultLengthAndMarkedMeetingsOnly() {
        val cal = PhoneAskCalendar.calendar(listOf(event("a", "Standup", at(30, 9)), event("far", "Next week", at(30, 9) + 6 * 86_400_000L)), true, now, zone, "Connect one.")
        assertTrue(cal["connected"]!!.jsonPrimitive.boolean)
        assertTrue(cal["meetings_only"]!!.jsonPrimitive.boolean)
        assertEquals("Connect one.", cal["connect_hint"]!!.jsonPrimitive.content)
        val events = cal["events"]!!.jsonArray
        assertEquals(1, events.size)
        val e = events[0].jsonObject
        assertEquals("Standup", e["title"]!!.jsonPrimitive.content)
        assertEquals("google_calendar", e["source"]!!.jsonPrimitive.content)
        assertEquals(listOf("Ann Lee"), (e["attendees"] as JsonArray).map { it.jsonPrimitive.content })
        assertEquals(30 * 60_000L, e["end_unix_ms"]!!.jsonPrimitive.long - e["start_unix_ms"]!!.jsonPrimitive.long)
    }

    @Test
    fun twoMeetingsWithTheSameTitleOnConsecutiveDaysAreBothListedAndNoDataMeansNotConnected() {
        val both = PhoneAskCalendar.calendar(listOf(event("a", "Standup", at(29, 15)), event("b", "Standup", at(30, 9))), true, now, zone, "x")
        assertEquals(listOf("a", "b"), both["events"]!!.jsonArray.map { it.jsonObject["id"]!!.jsonPrimitive.content })
        assertFalse(PhoneAskCalendar.calendar(emptyList(), false, now, zone, "x")["connected"]!!.jsonPrimitive.boolean)
        assertTrue(PhoneAskCalendar.calendar(emptyList(), true, now, zone, "x")["connected"]!!.jsonPrimitive.boolean)
    }

    @Test
    fun anyEventInTheReplicaCountsAsCalendarData() {
        val store = ScriptedStore()
        assertFalse(PhoneAskCalendar.calendar(store, now, zone, "x")["connected"]!!.jsonPrimitive.boolean)
        store.events = listOf(event("old", "Last month", at(29, 9) - 30 * 86_400_000L))
        val quiet = PhoneAskCalendar.calendar(store, now, zone, "x")
        assertTrue(quiet["connected"]!!.jsonPrimitive.boolean)
        assertEquals(0, quiet["events"]!!.jsonArray.size)
    }

    @Test
    fun theCalendarJoinsTheRoutingJsonOnce() {
        val calendar = JsonObject(mapOf("connected" to kotlinx.serialization.json.JsonPrimitive(true)))
        val routed = PhoneAskCalendar.routing("""{"sensitive":false}""", calendar)
        val parsed = Json.parseToJsonElement(routed).jsonObject
        assertFalse(parsed["sensitive"]!!.jsonPrimitive.boolean)
        assertTrue(parsed["calendar"]!!.jsonObject["connected"]!!.jsonPrimitive.boolean)
        assertEquals(routed, PhoneAskCalendar.routing(routed, JsonObject(emptyMap())))
        assertEquals("not json", PhoneAskCalendar.routing("not json", calendar))
    }
}
