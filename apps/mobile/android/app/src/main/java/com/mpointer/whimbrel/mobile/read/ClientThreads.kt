package com.mpointer.whimbrel.mobile.read

import android.content.Context
import android.text.format.DateUtils
import com.mpointer.whimbrel.mobile.R
import com.mpointer.whimbrel.mobile.sync.PhoneSettingsSync
import com.mpointer.whimbrel.mobile.sync.PrefStore
import java.time.LocalDate
import java.time.ZoneId

/** What the person calls the work they track, as synced: a listed word, or `custom` with their own plural. */
data class WorkWord(val key: String, val many: String = "") {
    companion object {
        private val listed = setOf("client", "customer", "project", "engagement", "product", "matter", "case", "account")

        /** An unset or unknown word, or an own word with no plural, is "client". */
        fun read(prefs: PrefStore): WorkWord {
            fun value(field: String) = prefs.getString(PhoneSettingsSync.PREFIX + "profile.$field").orEmpty()
            val key = value("workWord")
            val many = value("workWordMany").trim()
            return WorkWord(if (key in listed || key == "custom" && many.isNotEmpty()) key else "client", many)
        }
    }
}

/** The Topics tab's list once a computer sends summaries; [older] are the topics core gave no row, in today's order. */
data class ClientList(val rows: List<PhoneClientRow>, val word: WorkWord, val older: List<PhoneTopicSnapshot>)

/** The words and date styles a row needs: strings.xml and the phone's formats in the app, fixed text in tests. */
interface ClientStrings {
    fun overdue(n: Long): String
    fun due(day: String): String
    val waiting: String
    val onTrack: String
    fun quiet(days: Long): String
    val quietHere: String
    fun youOwe(n: Long): String
    fun owedToYou(n: Long): String
    fun next(title: String): String
    fun spoken(name: String, status: String, mine: Long, owed: Long): String
    fun nextSpoken(whenText: String): String
    /** "Fri". */
    fun weekday(date: LocalDate): String
    fun dayTime(ms: Long): String
}

class ResourceClientStrings(private val context: Context, private val zone: ZoneId = ZoneId.systemDefault()) : ClientStrings {
    private val topic = ResourceTopicStrings(context, zone)

    override fun overdue(n: Long) = context.getString(R.string.clients_overdue, n)
    override fun due(day: String) = context.getString(R.string.clients_due, day)
    override val waiting get() = context.getString(R.string.clients_waiting)
    override val onTrack get() = context.getString(R.string.clients_on_track)
    override fun quiet(days: Long) = context.resources.getQuantityString(R.plurals.clients_quiet_days, days.toInt(), days.toInt())
    override val quietHere get() = context.getString(R.string.clients_quiet_here)
    override fun youOwe(n: Long) = context.getString(R.string.clients_you_owe, n)
    override fun owedToYou(n: Long) = context.getString(R.string.clients_owed_to_you, n)
    override fun next(title: String) = context.getString(R.string.clients_next, title)
    override fun spoken(name: String, status: String, mine: Long, owed: Long) =
        context.getString(R.string.clients_row_spoken, name, status, mine, owed)
    override fun nextSpoken(whenText: String) = context.getString(R.string.clients_next_spoken, whenText)
    override fun weekday(date: LocalDate): String = DateUtils.formatDateTime(
        context, date.atStartOfDay(zone).toInstant().toEpochMilli(), DateUtils.FORMAT_SHOW_WEEKDAY or DateUtils.FORMAT_ABBREV_WEEKDAY,
    )
    override fun dayTime(ms: Long) = topic.dayTime(ms)
}

object ClientText {
    /** The status words; null without a status this build knows, and then only the name shows. */
    fun status(row: PhoneClientRow, strings: ClientStrings): String? = when (row.status) {
        "overdue" -> strings.overdue(maxOf(1, row.overdue))
        "due_soon" -> {
            val iso = row.dueDate.orEmpty()
            strings.due(runCatching { LocalDate.parse(iso) }.getOrNull()?.let(strings::weekday) ?: iso)
        }
        "waiting" -> strings.waiting
        "on_track" -> strings.onTrack
        "quiet" -> if (row.quietHereOnly) strings.quietHere else strings.quiet(row.quietDays ?: 10)
        else -> null
    }

    /** The row as one sentence for a screen reader. */
    fun spoken(row: PhoneClientRow, strings: ClientStrings): String {
        val status = status(row, strings) ?: return row.name
        val sentence = strings.spoken(row.name, status, row.youOwe, row.owedToYou)
        return row.nextMeeting?.let { "$sentence ${strings.nextSpoken(strings.dayTime(it.startUnixMs))}" } ?: sentence
    }
}
