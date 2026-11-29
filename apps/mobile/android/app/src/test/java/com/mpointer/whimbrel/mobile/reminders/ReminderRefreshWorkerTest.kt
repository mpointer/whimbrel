package com.mpointer.whimbrel.mobile.reminders

import androidx.work.NetworkType
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** Perf review item 42: the background refresh runs hourly, with a network, and not on a low battery. */
class ReminderRefreshWorkerTest {
    @Test
    fun runsHourly() {
        assertEquals(60L, ReminderRefreshWorker.INTERVAL_MINUTES)
    }

    @Test
    fun needsANetworkAndABatteryThatIsNotLow() {
        val c = ReminderRefreshWorker.constraints
        assertEquals(NetworkType.CONNECTED, c.requiredNetworkType)
        assertTrue(c.requiresBatteryNotLow())
    }
}
