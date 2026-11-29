package com.mpointer.whimbrel.mobile.read

import com.mpointer.whimbrel.mobile.sync.SyncModel
import java.time.Instant
import java.time.ZoneId
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow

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

    private class Snapshot(val runs: List<PhoneRoutineRun>, val candidates: List<Pair<PhoneCalendarEvent, PhoneMeetingPrep?>>, val meetings: List<PhoneMeeting>)

    /** Today's events from 15 minutes ago to midnight, each with its prep, as of the last read. */
    private var candidates: List<Pair<PhoneCalendarEvent, PhoneMeetingPrep?>> = emptyList()

    companion object {
        private const val DAILY_BRIEF = "Daily Brief" // the routine's stored name, not display text

        /** How long an event that has started still counts as next (like the Mac). */
        const val GRACE_MS = 15 * 60_000L

        /** How many of today's events are kept, so the next one can take over without reading the store again. */
        const val CANDIDATE_LIMIT = 50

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
