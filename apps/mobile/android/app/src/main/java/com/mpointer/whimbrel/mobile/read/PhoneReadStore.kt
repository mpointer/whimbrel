package com.mpointer.whimbrel.mobile.read

/** What the screens read from the phone's replica. Calls block: never on the main thread. */
interface PhoneReadStore {
    /** Grouped meetings, newest first (copies of one call collapse into one entry). */
    fun recentMeetings(limit: Int): List<PhoneMeeting>
    fun meeting(id: Long): PhoneMeeting?
    fun transcriptPage(meetingId: Long, offset: Int, limit: Int): PhoneTranscriptPage?
    fun actionItems(meetingId: Long): List<PhoneActionItem>
    fun routineRuns(limit: Int): List<PhoneRoutineRun>
    fun prep(eventId: String): PhoneMeetingPrep?
    fun upcomingEvents(fromUnixMs: Long, untilUnixMs: Long, limit: Int): List<PhoneCalendarEvent>

    /** [upcomingEvents], but null when the read failed, so a look ahead never takes a failure for a free day. */
    fun readUpcomingEvents(fromUnixMs: Long, untilUnixMs: Long, limit: Int): List<PhoneCalendarEvent>?

    /**
     * "Last time": the newest recording on this phone before [beforeMs] with this title and, when both name
     * people, a shared attendee. Searches every synced meeting; null when there is none.
     */
    fun lastLike(title: String, beforeMs: Long, attendees: List<String>): PhoneLastRecording? = null

    /** Topic pages as the computer built them; empty when none have synced. */
    fun topicSnapshots(): List<PhoneTopicSnapshot>

    /** The phones' list as core works it out now, in order; null when it could not be read. */
    fun clientThreads(): List<PhoneClientRow>? = null

    /**
     * This replica's id for the meeting a topic page names (the recording device and its id there); null when
     * that meeting is not on this phone. Local ids differ per device, so a ref is never compared with one.
     */
    fun meetingId(deviceId: String, sourceMeetingId: Long): Long? = null

    /** The core's notes switch: off in every release until notes are finished on every system. */
    fun notesEnabled(): Boolean = false

    /** Every note, newest edit first. */
    fun notes(): List<PhoneNoteSummary> = emptyList()
    fun note(id: String): PhoneNoteRead = PhoneNoteRead.Missing
}

/** The notes a screen may show: none while the switch is off. */
fun PhoneReadStore.shownNotes(): List<PhoneNoteSummary> = if (notesEnabled()) notes() else emptyList()

/** A capture's text for a citation. Separate from [PhoneReadStore] so the screens' fakes needn't know about captures. */
interface PhoneCaptureStore {
    fun captureItem(id: Long): PhoneCaptureItem?
}
