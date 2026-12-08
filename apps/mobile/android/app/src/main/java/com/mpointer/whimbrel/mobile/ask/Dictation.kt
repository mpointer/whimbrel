package com.mpointer.whimbrel.mobile.ask

import android.content.Context
import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.speech.RecognitionListener
import android.speech.RecognizerIntent
import android.speech.SpeechRecognizer
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/**
 * Dictates into the Ask composer with on-device speech recognition only: audio never leaves the phone. That is an
 * on-device recognizer on Android 12 and later; before that dictation is unavailable. Everything here runs on the main thread. The microphone permission
 * is asked by the screen on the first tap, not at launch. Ported from `Dictation.swift`.
 */
class Dictation(private val context: Context) {
    var transcript by mutableStateOf("")
    var state by mutableStateOf(DictationState.Idle)
        private set

    private var recognizer: SpeechRecognizer? = null

    private fun onDevice(): Boolean = DictationLogic.onDeviceSupported(
        Build.VERSION.SDK_INT,
        onDeviceAvailable = Build.VERSION.SDK_INT >= 31 && SpeechRecognizer.isOnDeviceRecognitionAvailable(context),
    )

    /** The result of the microphone prompt, or of looking at it again after Settings. */
    fun permission(granted: Boolean) {
        if (state == DictationState.Listening || state == DictationState.Starting) return
        state = DictationLogic.state(granted, onDevice())
    }

    @android.annotation.SuppressLint("NewApi") // onDevice() is false before API 31, so the on-device recognizer is only made there
    fun start(micGranted: Boolean) {
        if (state == DictationState.Listening || state == DictationState.Starting) return
        val next = DictationLogic.state(micGranted, onDevice())
        if (next != DictationState.Idle) { state = next; return }
        transcript = ""
        val r = SpeechRecognizer.createOnDeviceSpeechRecognizer(context)
        recognizer = r
        r.setRecognitionListener(listener(r))
        val intent = Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
            .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM)
            .putExtra(RecognizerIntent.EXTRA_PARTIAL_RESULTS, true)
            .putExtra(RecognizerIntent.EXTRA_CALLING_PACKAGE, context.packageName)
        state = DictationState.Listening
        try { r.startListening(intent) } catch (_: RuntimeException) { finish(DictationState.Unavailable) }
    }

    fun stop() = finish(DictationState.Idle)

    private fun finish(next: DictationState) {
        recognizer?.let { runCatching { it.cancel() }; runCatching { it.destroy() } }
        recognizer = null
        if (state == DictationState.Listening || state == DictationState.Starting || next == DictationState.Unavailable) state = next
    }

    private fun listener(owner: SpeechRecognizer) = object : RecognitionListener {
        private fun live() = recognizer === owner
        private fun heard(b: Bundle?) {
            val text = b?.getStringArrayList(SpeechRecognizer.RESULTS_RECOGNITION)?.firstOrNull().orEmpty()
            if (text.isNotEmpty()) transcript = text
        }
        override fun onPartialResults(partialResults: Bundle?) { if (live()) heard(partialResults) }
        override fun onResults(results: Bundle?) { if (live()) { heard(results); stop() } }
        override fun onError(error: Int) {
            if (!live()) return
            // Nothing heard or a pause ends the turn quietly; a language it has no model for is unavailable.
            if (DictationLogic.isUnsupported(error)) finish(DictationState.Unavailable) else stop()
        }
        override fun onReadyForSpeech(params: Bundle?) {}
        override fun onBeginningOfSpeech() {}
        override fun onRmsChanged(rmsdB: Float) {}
        override fun onBufferReceived(buffer: ByteArray?) {}
        override fun onEndOfSpeech() {}
        override fun onEvent(eventType: Int, params: Bundle?) {}
    }
}
