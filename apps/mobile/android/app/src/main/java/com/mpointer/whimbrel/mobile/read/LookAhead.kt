package com.mpointer.whimbrel.mobile.read

import java.time.DayOfWeek
import java.time.LocalDate
import java.time.ZoneId
import java.time.temporal.TemporalAdjusters

/** What Today's selector shows. */
enum class Look { TODAY, TOMORROW, THIS_WEEK, NEXT_WEEK }

/**
 * The days behind each view. Weeks run Monday to Sunday, and everything counts calendar days in local time,
 * never steps of 24 hours, so a clock change moves no meeting to another day.
 */
object LookAhead {
    /** [Look.THIS_WEEK] is the days after tomorrow up to Sunday, so it can be empty. */
    fun days(look: Look, today: LocalDate): List<LocalDate> {
        val sunday = today.with(TemporalAdjusters.nextOrSame(DayOfWeek.SUNDAY))
        fun through(first: LocalDate, last: LocalDate) = generateSequence(first) { it.plusDays(1) }.takeWhile { !it.isAfter(last) }.toList()
        return when (look) {
            Look.TODAY -> listOf(today)
            Look.TOMORROW -> listOf(today.plusDays(1))
            Look.THIS_WEEK -> through(today.plusDays(2), sunday)
            Look.NEXT_WEEK -> through(sunday.plusDays(1), sunday.plusDays(7))
        }
    }

    /** The views to offer: those with at least one day. */
    fun visible(today: LocalDate): List<Look> = Look.entries.filter { days(it, today).isNotEmpty() }

    /** The days that get a heading: every weekday, and a weekend day only when it has a meeting. */
    fun shown(days: List<LocalDate>, byDay: Map<LocalDate, List<PhoneCalendarEvent>>): List<LocalDate> =
        days.filter { (it.dayOfWeek != DayOfWeek.SATURDAY && it.dayOfWeek != DayOfWeek.SUNDAY) || !byDay[it].isNullOrEmpty() }

    /** [day] in [zone] as `[from, until)` milliseconds: its start and the next day's, 23 to 25 hours apart. */
    fun bounds(day: LocalDate, zone: ZoneId): Pair<Long, Long> =
        day.atStartOfDay(zone).toInstant().toEpochMilli() to day.plusDays(1).atStartOfDay(zone).toInstant().toEpochMilli()
}
