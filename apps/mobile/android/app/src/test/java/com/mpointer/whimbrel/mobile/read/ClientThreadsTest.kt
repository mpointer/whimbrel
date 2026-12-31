package com.mpointer.whimbrel.mobile.read

import java.time.LocalDate
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/** Fixed words, so the tests read the composition and not the phone's formats. */
private object TestClientStrings : ClientStrings {
    override fun overdue(n: Long) = "$n overdue"
    override fun due(day: String) = "Due $day"
    override val waiting = "Waiting on them"
    override val onTrack = "On track"
    override fun quiet(days: Long) = "Quiet $days days"
    override val quietHere = "Quiet on your computer"
    override fun youOwe(n: Long) = "You owe $n"
    override fun owedToYou(n: Long) = "Owed to you $n"
    override fun next(title: String) = "Next: $title"
    override fun spoken(name: String, status: String, mine: Long, owed: Long) = "$name. $status. You owe $mine, owed to you $owed."
    override fun nextSpoken(whenText: String) = "Next meeting $whenText."
    override fun weekday(date: LocalDate) = "W$date"
    override fun dayTime(ms: Long) = "T$ms"
}

class ClientThreadsTest {
    private fun row(key: String, status: String?) = PhoneClientRow(key, key.uppercase(), status = status)

    /** The reply core's `client_threads_phone_json_lists_rows_in_order` checks. */
    private val reply = """{"rows":[
        {"topic_key":"b","name":"Beta","kind":"customer","status":"overdue","overdue":1,"due_date":null,"quiet_days":null,
         "quiet_here_only":false,"you_owe":1,"owed_to_you":0,"excluded":true,"next_meeting":{"title":"Sync","start_unix_ms":5000}},
        {"topic_key":"a","name":"Acme","kind":"customer","status":null,"overdue":0,"due_date":null,"quiet_days":null,
         "quiet_here_only":false,"you_owe":0,"owed_to_you":0,"excluded":false,"next_meeting":null}]}"""

    @Test
    fun decodesCoresReplyInItsOrder() {
        val rows = PhoneClientRow.decodeList(reply)!!
        assertEquals(listOf("b", "a"), rows.map { it.topicKey })
        assertEquals("overdue", rows[0].status)
        assertEquals(1L, rows[0].youOwe)
        assertEquals(PhoneClientRow.Meeting("Sync", 5000), rows[0].nextMeeting)
        assertNull(rows[1].status)
        assertNull(PhoneClientRow.decodeList("nope"))
        assertNull(PhoneClientRow.decodeList(null))
    }

    @Test
    fun theListShowsOnlyWhenARowHasAStatus() = runTest {
        val store = ScriptedStore().apply { topics = listOf(PhoneTopicSnapshot("a", "A")) }
        val model = TopicsModel()
        val sync = syncWith(store, backgroundScope)

        model.reload(sync)
        assertNull("no rows", model.clients.value)

        store.clients = listOf(row("a", null), row("b", null))
        model.reload(sync)
        assertNull("no computer sends summaries", model.clients.value)
        assertEquals(listOf("a"), model.topics.value.map { it.topicKey })

        store.clients = listOf(row("z", "quiet"), row("c", "overdue"), row("a", null))
        model.reload(sync)
        assertEquals("core's order, never re-sorted", listOf("z", "c", "a"), model.clients.value?.rows?.map { it.topicKey })

        store.clients = null
        model.reload(sync)
        assertNull("a failed read is today's list", model.clients.value)
    }

    @Test
    fun theHeadingWordComesWithTheList() = runTest {
        var word = WorkWord("client")
        val store = ScriptedStore().apply { clients = listOf(row("a", "on_track")) }
        val model = TopicsModel(word = { word })
        val sync = syncWith(store, backgroundScope)
        model.reload(sync)
        assertEquals(word, model.clients.value?.word)
        word = WorkWord("matter")
        model.reload(sync)
        assertEquals(word, model.clients.value?.word)
    }

    @Test
    fun topicsWithoutARowStayUnderOlderInTodaysOrder() = runTest {
        val store = ScriptedStore().apply { topics = listOf(PhoneTopicSnapshot("c", "Cee"), PhoneTopicSnapshot("a", "Ay"), PhoneTopicSnapshot("b", "Bee")) }
        val model = TopicsModel()
        val sync = syncWith(store, backgroundScope)

        store.clients = listOf(row("c", "overdue"), row("a", null), row("b", "quiet"))
        model.reload(sync)
        assertEquals("none left over", emptyList<String>(), model.clients.value?.older?.map { it.topicKey })

        store.clients = listOf(row("b", "overdue"))
        model.reload(sync)
        assertEquals("some left over, by name as today", listOf("a", "c"), model.clients.value?.older?.map { it.topicKey })

        store.clients = null
        model.reload(sync)
        assertNull("no client list", model.clients.value)
        assertEquals(listOf("a", "b", "c"), model.topics.value.map { it.topicKey })
    }

    private fun status(row: PhoneClientRow) = ClientText.status(row, TestClientStrings)

    @Test
    fun eachStatusHasItsWords() {
        val base = row("a", "overdue")
        assertEquals("2 overdue", status(base.copy(overdue = 2)))
        assertEquals("Due W2027-01-15", status(base.copy(status = "due_soon", dueDate = "2027-01-15")))
        assertEquals("Waiting on them", status(base.copy(status = "waiting")))
        assertEquals("On track", status(base.copy(status = "on_track")))
        assertEquals("Quiet 12 days", status(base.copy(status = "quiet", quietDays = 12)))
        assertEquals("Quiet on your computer", status(base.copy(status = "quiet", quietDays = 12, quietHereOnly = true)))
        assertNull(status(base.copy(status = null)))
        assertNull("a status this build does not know", status(base.copy(status = "later")))
    }

    @Test
    fun aRowIsSpokenAsOneSentence() {
        val row = row("a", "waiting").copy(youOwe = 0, owedToYou = 2)
        assertEquals("A. Waiting on them. You owe 0, owed to you 2.", ClientText.spoken(row, TestClientStrings))
        assertEquals(
            "A. Waiting on them. You owe 0, owed to you 2. Next meeting T9.",
            ClientText.spoken(row.copy(nextMeeting = PhoneClientRow.Meeting("M", 9)), TestClientStrings),
        )
        assertEquals("only the name without a status", "A", ClientText.spoken(row.copy(status = null), TestClientStrings))
    }
}
