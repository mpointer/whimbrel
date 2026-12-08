package com.mpointer.whimbrel.mobile.ask

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.speech.tts.TextToSpeech
import android.speech.tts.UtteranceProgressListener
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import java.util.Locale

/**
 * Speaks an answer with the system voice. One answer at a time: speaking a second stops the first, and speaking the
 * same one again stops it. The voice is the language answers are written in. Main thread only. Ported from
 * `ReadAloud.swift`.
 */
class ReadAloud(context: Context, private val outputTag: () -> String) {
    /** The id of the answer being read, or null. */
    var speaking by mutableStateOf<Long?>(null)
        private set

    private val main = Handler(Looper.getMainLooper())
    private var ready = false
    private var gone = false
    private var generation = 0
    private var pending: (() -> Unit)? = null
    private val tts: TextToSpeech = TextToSpeech(context.applicationContext) { status ->
        main.post {
            if (gone) return@post
            ready = status == TextToSpeech.SUCCESS
            val run = pending
            pending = null
            if (ready) run?.invoke() else speaking = null
        }
    }

    init {
        tts.setOnUtteranceProgressListener(object : UtteranceProgressListener() {
            override fun onStart(utteranceId: String?) {}
            override fun onDone(utteranceId: String?) = ended(utteranceId, isDone = true)
            @Deprecated("Deprecated in Java") override fun onError(utteranceId: String?) = ended(utteranceId, isDone = false)
            override fun onError(utteranceId: String?, errorCode: Int) = ended(utteranceId, isDone = false)
        })
    }

    /** Utterance ids are "generation:index:last|more", so a late callback from a stopped answer is ignored. */
    private fun ended(utteranceId: String?, isDone: Boolean) {
        val parts = utteranceId?.split(":") ?: return
        val gen = parts.getOrNull(0)?.toIntOrNull() ?: return
        val isLast = parts.getOrNull(2) == "last"
        main.post { if (gen == generation && !gone && (isLast || !isDone)) speaking = null }
    }

    fun toggle(id: Long, text: String) { if (speaking == id) stop() else speak(id, text) }

    fun speak(id: Long, text: String) {
        stop()
        val gen = generation
        speaking = id
        val begin = {
            val language = Locale.forLanguageTag(ReadAloudLogic.voiceLanguage(outputTag()))
            // A voice that is not installed leaves the engine's default voice, as the iPhone does.
            runCatching { tts.setLanguage(language) }
            val pieces = ReadAloudLogic.chunks(text, (TextToSpeech.getMaxSpeechInputLength() - 100).coerceAtLeast(500))
            pieces.forEachIndexed { i, piece ->
                val last = if (i == pieces.lastIndex) "last" else "more"
                val mode = if (i == 0) TextToSpeech.QUEUE_FLUSH else TextToSpeech.QUEUE_ADD
                tts.speak(piece, mode, null, "$gen:$i:$last")
            }
            if (pieces.isEmpty()) speaking = null
        }
        if (ready) begin() else pending = begin
    }

    fun stop() {
        generation++
        pending = null
        if (ready) tts.stop()
        speaking = null
    }

    fun shutdown() {
        if (gone) return
        stop()
        gone = true
        tts.shutdown()
    }
}
