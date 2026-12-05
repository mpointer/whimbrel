package com.mpointer.whimbrel.mobile.read

import androidx.lifecycle.Lifecycle
import java.time.LocalDate
import java.time.ZoneId
import java.time.ZoneOffset
import java.time.ZonedDateTime
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Test

class LookAheadTest {
    private val PREP = """{"summary":{"text":"s"},"attendees":[],"open_items":[],"open_questions":[]}"""

    private fun dec(day: Int) = LocalDate.of(2026, 12, day)
    private val friday = dec(4)

    private fun at(date: LocalDate, hour: Int, minute: Int = 0, zone: ZoneId = ZoneOffset.UTC) =
        ZonedDateTime.of(date, java.time.LocalTime.of(hour, minute), zone).toInstant().toEpochMilli()

    private fun event(id: String, startMs: Long, title: String = id, attendees: List<String> = emptyList()) =
        PhoneCalendarEvent(id, "google_calendar", title, startMs, attendees)

    @Test
    fun theViewsCoverTheirDaysFromAFriday() {
        assertEquals(listOf(friday), LookAhead.days(Look.TODAY, friday))
        assertEquals(listOf(dec(5)), LookAhead.days(Look.TOMORROW, friday))
        assertEquals(listOf(dec(6)), LookAhead.days(Look.THIS_WEEK, friday))
        assertEquals((7..13).map(::dec), LookAhead.days(Look.NEXT_WEEK, friday))
    }

    @Test
    fun weeksRunMondayToSunday() {
        assertEquals((9..13).map(::dec), LookAhead.days(Look.THIS_WEEK, dec(7)))
        assertEquals((14..20).map(::dec), LookAhead.days(Look.NEXT_WEEK, dec(7)))
        assertEquals((7..13).map(::dec), LookAhead.days(Look.NEXT_WEEK, dec(6)))
    }

    @Test
    fun thisWeekIsHiddenWhenNoDaysAreLeftAfterTomorrow() {
        assertEquals(listOf(Look.TODAY, Look.TOMORROW, Look.THIS_WEEK, Look.NEXT_WEEK), LookAhead.visible(friday))
        val without = listOf(Look.TODAY, Look.TOMORROW, Look.NEXT_WEEK)
        assertEquals(without, LookAhead.visible(dec(5)))
        assertEquals(without, LookAhead.visible(dec(6)))
    }

    @Test
    fun shownKeepsEmptyWeekdaysAndDropsEmptyWeekendDays() {
        val week = (7..13).map(::dec)
        assertEquals((7..11).map(::dec), LookAhead.shown(week, emptyMap()))
        val byDay = mapOf(dec(13) to listOf(event("sun", at(dec(13), 10))), dec(12) to emptyList())
        assertEquals((7..11).map(::dec) + dec(13), LookAhead.shown(week, byDay))
    }

    @Test
    fun aWeekAcrossTheSpringClockChangeKeepsSevenCalendarDays() {
        val zone = ZoneId.of("America/New_York")
        val days = LookAhead.days(Look.NEXT_WEEK, LocalDate.of(2027, 3, 5))
        assertEquals(7, days.distinct().size)
        assertEquals(LocalDate.of(2027, 3, 14), days.last())
        val bounds = days.map { LookAhead.bounds(it, zone) }
        bounds.zipWithNext().forEach { (a, b) -> assertEquals("each day ends where the next starts", a.second, b.first) }
        assertEquals("the clocks go forward on the Sunday", 23 * 3_600_000L, bounds.last().second - bounds.last().first)
    }

    @Test
    fun eventsAreGroupedByLocalCalendarDayAcrossTheClockChange() = runTest {
        val zone = ZoneId.of("America/New_York")
        val sunday = LocalDate.of(2027, 3, 14)
        val store = ScriptedStore().apply {
            events = listOf(
                event("late", at(sunday, 23, 30, zone)),
                // 24 hours after Sunday's midnight is 1 a.m. Monday on this night.
                event("after-midnight", at(sunday.plusDays(1), 0, 30, zone)),
            )
        }
        val model = TodayModel()
        model.reloadAhead(syncWith(store, backgroundScope), Look.NEXT_WEEK, LocalDate.of(2027, 3, 5), zone)
        val days = model.ahead.value!!.days
        assertEquals(listOf("late"), days.single { it.date == sunday }.meetings.map { it.event.externalId })
        assertFalse(days.any { d -> d.meetings.any { it.event.externalId == "after-midnight" } })
    }

    @Test
    fun aBusyFortnightCutsNoDayShort() = runTest {
        val store = ScriptedStore().apply {
            // 112 events over 14 days: far past 50 in all, 8 on each day.
            events = (0 until 14).flatMap { d -> (0 until 8).map { i -> event("e$d-$i", at(friday.plusDays(d.toLong()), 9 + i)) } }
        }
        val model = TodayModel()
        model.reloadAhead(syncWith(store, backgroundScope), Look.NEXT_WEEK, friday, ZoneOffset.UTC)
        val days = model.ahead.value!!.days
        assertEquals((7..13).map(::dec), days.map { it.date })
        assertEquals(List(7) { 8 }, days.map { it.meetings.size })
    }

    @Test
    fun eachMeetingCarriesItsPrepAndLastRecording() = runTest {
        val start = at(dec(5), 10)
        val scripted = ScriptedStore().apply {
            events = listOf(event("b", at(dec(5), 14), "New thing"), event("a", start, "Acme sync", listOf("Priya Nair")))
            preps["a"] = PhoneMeetingPrep("a", "Acme sync", start, PREP)
            lasts["Acme sync"] = PhoneLastRecording(7, at(dec(3), 10))
        }
        val model = TodayModel()
        model.reloadAhead(syncWith(scripted, backgroundScope), Look.TOMORROW, friday, ZoneOffset.UTC)
        val ahead = model.ahead.value!!
        assertEquals(Look.TOMORROW, ahead.look)
        assertEquals(friday, ahead.today)
        val (a, b) = ahead.days.single().meetings
        assertEquals("a", a.event.externalId)
        assertEquals("a", a.prep?.eventId)
        assertEquals(7L, a.last?.meetingId)
        assertNull(b.prep)
        assertNull(b.last)
        assertEquals(Triple("Acme sync", start, listOf("Priya Nair")), scripted.lastAsked.first())
    }

    @Test
    fun oneMeetingSentByTwoComputersIsOneCardThatKeepsItsPrep() = runTest {
        val start = at(dec(5), 10)
        val store = ScriptedStore().apply {
            events = listOf(
                event("mac", start, "Acme sync").copy(rowId = 1),
                event("pc", start, " acme SYNC ").copy(rowId = 2),
                event("again", at(dec(5), 15), "Acme sync").copy(rowId = 3),
            )
            // Only the older row's computer wrote a brief.
            preps["mac"] = PhoneMeetingPrep("mac", "Acme sync", start, PREP)
        }
        val model = TodayModel()
        model.reloadAhead(syncWith(store, backgroundScope), Look.TOMORROW, friday, ZoneOffset.UTC)
        val meetings = model.ahead.value!!.days.single().meetings
        assertEquals("the newest row wins; another hour is another meeting", listOf("pc", "again"), meetings.map { it.event.externalId })
        assertEquals("mac", meetings.first().prep?.eventId)
    }

    @Test
    fun nothingIsPublishedUntilTheStoreCanBeRead() = runTest {
        val model = TodayModel()
        model.reloadAhead(syncWith(null, backgroundScope), Look.TOMORROW, friday, ZoneOffset.UTC)
        assertNull("an unread day must not read as an empty one", model.ahead.value)
    }

    @Test
    fun aFailedDayPublishesNothingRatherThanAFreeDay() = runTest {
        val store = ScriptedStore().apply {
            events = listOf(event("mon", at(dec(7), 10)))
            failingFromMs = at(dec(5), 0)
        }
        val sync = syncWith(store, backgroundScope)
        val model = TodayModel()
        model.reloadAhead(sync, Look.TOMORROW, friday, ZoneOffset.UTC)
        assertNull("a failed read must not read as no meetings", model.ahead.value)
        // One day of seven, after a good read: back to loading, not a week with a hole in it.
        store.failingFromMs = null
        model.reloadAhead(sync, Look.NEXT_WEEK, friday, ZoneOffset.UTC)
        assertNotNull(model.ahead.value)
        store.failingFromMs = at(dec(9), 0)
        model.reloadAhead(sync, Look.NEXT_WEEK, friday, ZoneOffset.UTC)
        assertNull(model.ahead.value)
    }

    @Test
    fun aDayThatTwoComputersSendIsNotCutShortBeforeItsRowsCollapse() = runTest {
        val store = ScriptedStore().apply {
            // 60 meetings on one day, each sent twice: 120 rows.
            events = (0 until 60).flatMap { i ->
                val start = at(dec(5), 8) + i * 10 * 60_000L
                listOf(event("mac$i", start, "M$i").copy(rowId = i * 2L), event("pc$i", start, "M$i").copy(rowId = i * 2L + 1))
            }
        }
        val model = TodayModel()
        model.reloadAhead(syncWith(store, backgroundScope), Look.TOMORROW, friday, ZoneOffset.UTC)
        assertEquals((0 until 60).map { "M$it" }, model.ahead.value!!.days.single().meetings.map { it.event.title })
    }

    @Test
    fun leavingTheAppReturnsTheSelectionToToday() {
        val model = TodayModel()
        model.select(Look.NEXT_WEEK)
        // A dialog or the notification shade only pauses; the app has not been left.
        model.onAppLifecycle(Lifecycle.Event.ON_PAUSE)
        model.onAppLifecycle(Lifecycle.Event.ON_RESUME)
        assertEquals(Look.NEXT_WEEK, model.look.value)
        model.onAppLifecycle(Lifecycle.Event.ON_STOP)
        assertEquals(Look.TODAY, model.look.value)
    }

    @Test
    fun theSelectionStartsOnToday() {
        assertEquals(Look.TODAY, TodayModel().look.value)
    }
}
