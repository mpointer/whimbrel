package com.mpointer.whimbrel.mobile.reminders

import org.junit.Assert.assertEquals
import org.junit.Test

class AlarmModeTest {
    @Test
    fun exactWhenPermitted() {
        assertEquals(AlarmMode.Exact, alarmMode(sdk = 34, canScheduleExact = true))
    }

    @Test
    fun windowOtherwise() {
        assertEquals(AlarmMode.Window, alarmMode(sdk = 34, canScheduleExact = false))
    }

    @Test
    fun exactBelowApi31() {
        assertEquals(AlarmMode.Exact, alarmMode(sdk = 30, canScheduleExact = false))
        assertEquals(AlarmMode.Exact, alarmMode(sdk = 29, canScheduleExact = false))
    }

    private class RecordingCalls(val exactRefused: Boolean = false) : AlarmCalls {
        val made = mutableListOf<String>()
        override fun exact(atMs: Long) { if (exactRefused) throw SecurityException(); made += "exact $atMs" }
        override fun window(startMs: Long, lengthMs: Long) { made += "window $startMs+$lengthMs" }
    }

    @Test
    fun theFallbackIsAWindowEndingAtTheFireTime() {
        val calls = RecordingCalls()
        setAlarm(sdk = 34, canScheduleExact = false, fireAtMs = 1_000_000L, calls = calls)
        assertEquals(listOf("window 400000+600000"), calls.made)
    }

    @Test
    fun aPermissionRevokedBeforeTheCallFallsBackTheSameWay() {
        val calls = RecordingCalls(exactRefused = true)
        setAlarm(sdk = 34, canScheduleExact = true, fireAtMs = 1_000_000L, calls = calls)
        assertEquals(listOf("window 400000+600000"), calls.made)
    }

    @Test
    fun anAllowedExactAlarmStaysExact() {
        val calls = RecordingCalls()
        setAlarm(sdk = 34, canScheduleExact = true, fireAtMs = 1_000_000L, calls = calls)
        assertEquals(listOf("exact 1000000"), calls.made)
    }
}
