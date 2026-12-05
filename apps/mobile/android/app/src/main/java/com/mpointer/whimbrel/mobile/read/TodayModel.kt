package com.mpointer.whimbrel.mobile.read

import androidx.lifecycle.Lifecycle
import com.mpointer.whimbrel.mobile.sync.SyncModel
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

/** A coming meeting as a look-ahead view shows it. */
data class LookMeeting(val event: PhoneCalendarEvent, val prep: PhoneMeetingPrep?, val last: PhoneLastRecording?)

/** One day heading and its meetings, soonest first. */
data class LookDay(val date: LocalDate, val meetings: List<LookMeeting>)

/** A look-ahead view as read for [look] when the date was [today]. */
data class Ahead(val look: Look, val today: LocalDate, val days: List<LookDay>)

/**
 * What Today shows, read from the replica on the store thread; ported from `TodayModel.swift`.
 * Call from the main thread.
 */
class TodayModel {
    private val _brief = MutableStateFlow<PhoneRoutineRun?>(null)
    val brief: StateFlow<PhoneRoutineRun?> = _brief.asStateFlow()
    private val _upNext = MutableStateFlow<PhoneCalendarEvent?>(null)
    val upNext: StateFlow<PhoneCalendarEvent?> = _upNext.asStateFlow()
    private val _prep = MutableStateFlow<PhoneMeetingPrep?>(null)
    val prep: StateFlow<PhoneMeetingPrep?> = _prep.asStateFlow()
    private val _recent = MutableStateFlow<List<PhoneMeeting>>(emptyList())
    val recent: StateFlow<List<PhoneMeeting>> = _recent.asStateFlow()
    private val _loaded = MutableStateFlow(false)

    /** False until the first read finished, so the screen can tell "loading" from "nothing". */
    val loaded: StateFlow<Boolean> = _loaded.asStateFlow()
    private val _look = MutableStateFlow(Look.TODAY)

    /**
     * The selected view. Held here rather than in the screen, which is dropped when a meeting opens, so coming
     * back keeps it. Never saved, and leaving the app returns it to Today ([onAppLifecycle]).
     */
    val look: StateFlow<Look> = _look.asStateFlow()
    private val _ahead = MutableStateFlow<Ahead?>(null)

    /** The last look-ahead read; the screen shows it only while its view and date are still the ones wanted. */
    val ahead: StateFlow<Ahead?> = _ahead.asStateFlow()

    fun select(look: Look) {
        _look.value = look
    }

    /**
     * The whole app's lifecycle. Home or Recents keeps this model alive, so a stop is what ends a look ahead;
     * moving between screens inside the app does not stop it.
     */
    fun onAppLifecycle(event: Lifecycle.Event) {
        if (event == Lifecycle.Event.ON_STOP) _look.value = Look.TODAY
    }

    private class Snapshot(val runs: List<PhoneRoutineRun>, val candidates: List<Pair<PhoneCalendarEvent, PhoneMeetingPrep?>>, val meetings: List<PhoneMeeting>)

    /** Today's events from 15 minutes ago to midnight, each with its prep, as of the last read. */
    private var candidates: List<Pair<PhoneCalendarEvent, PhoneMeetingPrep?>> = emptyList()

    companion object {
        private const val DAILY_BRIEF = "Daily Brief" // the routine's stored name, not display text

        /** How long an event that has started still counts as next (like the Mac). */
        const val GRACE_MS = 15 * 60_000L

        /** How many of today's events are kept, so the next one can take over without reading the store again. */
        const val CANDIDATE_LIMIT = 50

        /** Rows read for one look-ahead day, counted before two computers' copies of a meeting become one. */
        const val LOOK_LIMIT = 200

        /** Milliseconds until Today next needs the clock: a minute at most, sooner when the shown meeting stops counting as next. */
        fun tickMs(upNextStartMs: Long?, nowMs: Long): Long {
            var wait = 60_000L
            if (upNextStartMs != null) wait = minOf(wait, upNextStartMs + GRACE_MS - nowMs)
            return maxOf(1_000L, wait)
        }

        private fun startOfDay(nowMs: Long, zone: ZoneId) =
            Instant.ofEpochMilli(nowMs).atZone(zone).toLocalDate().atStartOfDay(zone)

        /** The newest successful Daily Brief run dated today, from any device. */
        fun briefRun(runs: List<PhoneRoutineRun>, nowMs: Long, zone: ZoneId): PhoneRoutineRun? {
            val start = startOfDay(nowMs, zone)
            val startMs = start.toInstant().toEpochMilli()
            val endMs = start.plusDays(1).toInstant().toEpochMilli()
            return runs
                .filter { it.routineName == DAILY_BRIEF && it.succeeded && it.ranAtUnixMs in startMs until endMs }
                .maxByOrNull { it.ranAtUnixMs }
        }
    }

    suspend fun reload(sync: SyncModel, nowMs: Long, zone: ZoneId) {
        // Like the Mac: an event that started up to 15 minutes ago still counts as next.
        val from = nowMs - GRACE_MS
        val endOfToday = startOfDay(nowMs, zone).plusDays(1).toInstant().toEpochMilli()
        val snapshot = sync.read { store ->
            val events = store.upcomingEvents(from, endOfToday, CANDIDATE_LIMIT)
            Snapshot(store.routineRuns(50), events.map { it to store.prep(it.externalId) }, store.recentMeetings(10))
        }
        candidates = snapshot?.candidates.orEmpty()
        _brief.value = snapshot?.let { briefRun(it.runs, nowMs, zone) }
        advance(nowMs)
        _recent.value = snapshot?.meetings.orEmpty()
        _loaded.value = true
    }

    /**
     * Reads a look-ahead view, one query per day so a busy stretch cuts no day short, each meeting with its
     * prep and "Last time". Publishes nothing while the store cannot be read, or when any day's read fails.
     */
    suspend fun reloadAhead(sync: SyncModel, look: Look, today: LocalDate, zone: ZoneId) {
        val days = LookAhead.days(look, today)
        val read = sync.read { store ->
            days.associateWith { day ->
                val (from, until) = LookAhead.bounds(day, zone)
                val events = store.readUpcomingEvents(from, until, LOOK_LIMIT) ?: return@read null
                sameMeetings(events).map { rows ->
                    val event = rows.maxBy { it.rowId ?: 0L }
                    // The brief is stored under the id of the computer that wrote it, which may be another row's.
                    val preps = rows.sortedByDescending { it.rowId ?: 0L }.asSequence().mapNotNull { store.prep(it.externalId) }
                    LookMeeting(event, preps.firstOrNull { it.brief != null }, store.lastLike(event.title, event.startUnixMs, event.attendees))
                }
            }
        }
        if (read == null) {
            _ahead.value = null
            return
        }
        val shown = LookAhead.shown(days, read.mapValues { day -> day.value.map { it.event } })
        _ahead.value = Ahead(look, today, shown.map { LookDay(it, read[it].orEmpty()) })
    }

    /**
     * Rows that are one meeting, sent by more than one computer: the same start (to the second) and the same
     * title, trimmed and ignoring case, which is how the computers match them. Soonest first, as given.
     */
    private fun sameMeetings(events: List<PhoneCalendarEvent>) =
        events.groupBy { it.startUnixMs / 1000 to it.title.trim().lowercase() }.values.toList()

    /**
     * Re-picks the next meeting from what is already loaded (no store read): the first event that has not
     * started more than 15 minutes ago. Driven by the clock, never by a sync.
     */
    fun advance(nowMs: Long) {
        val pick = candidates.firstOrNull { it.first.startUnixMs >= nowMs - GRACE_MS }
        val shown = _upNext.value
        if (pick?.first?.externalId != shown?.externalId || pick?.first?.startUnixMs != shown?.startUnixMs) {
            _upNext.value = pick?.first
            _prep.value = pick?.second
        }
    }
}
