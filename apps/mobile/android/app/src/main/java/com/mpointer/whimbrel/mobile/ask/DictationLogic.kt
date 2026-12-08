package com.mpointer.whimbrel.mobile.ask

import android.speech.SpeechRecognizer

/** Where dictation is. Ported from `DictationState` in `Dictation.swift`. */
enum class DictationState { Idle, Starting, Listening, Denied, Unavailable }

/** The pure rules of dictation, so they are tested without a recognizer. Ported from `Dictation.swift`. */
object DictationLogic {
    /** The draft while dictating: what was typed before, then the words heard so far. */
    fun merge(base: String, transcript: String): String =
        listOf(base, transcript).filter { it.isNotEmpty() }.joinToString(" ")

    /** Denied when the microphone is not allowed; otherwise idle when speech can be recognized on the device. */
    fun state(micGranted: Boolean, onDevice: Boolean): DictationState = when {
        !micGranted -> DictationState.Denied
        onDevice -> DictationState.Idle
        else -> DictationState.Unavailable
    }

    /**
     * Whether speech can be recognized on the device. Only Android 12 (API 31) and later can say so and can ask for a
     * recognizer that never leaves the phone. Before that there is no way to promise it, so dictation is unavailable.
     */
    fun onDeviceSupported(sdk: Int, onDeviceAvailable: Boolean): Boolean = sdk >= 31 && onDeviceAvailable

    /** An error that means the recognizer has no model for the language here, so dictation is unavailable. */
    fun isUnsupported(error: Int): Boolean = error == ERROR_LANGUAGE_NOT_SUPPORTED || error == ERROR_LANGUAGE_UNAVAILABLE

    // API 31 constants, spelled out because minSdk is 29.
    const val ERROR_LANGUAGE_NOT_SUPPORTED = 12
    const val ERROR_LANGUAGE_UNAVAILABLE = 13
}

/** Pure rules of read-aloud. Ported from `ReadAloud.swift`. */
object ReadAloudLogic {
    /** The voice speaks the language answers are written in; "" (English) is en-US. */
    fun voiceLanguage(outputTag: String): String = outputTag.ifEmpty { "en-US" }

    /**
     * The answer in pieces no longer than [max] characters, split at a paragraph, a line, a sentence or a space, in that
     * order of preference, because the speech engine refuses one very long input.
     */
    fun chunks(text: String, max: Int): List<String> {
        val out = ArrayList<String>()
        var rest = text.trim()
        while (rest.length > max) {
            val window = rest.substring(0, max)
            var cut = -1
            for (sep in listOf("\n\n", "\n", ". ", "? ", "! ", " ")) {
                val at = window.lastIndexOf(sep)
                if (at > 0) { cut = at + sep.length; break }
            }
            if (cut <= 0) cut = max
            out += rest.substring(0, cut).trim()
            rest = rest.substring(cut).trim()
        }
        if (rest.isNotEmpty()) out += rest
        return out.filter { it.isNotEmpty() }
    }
}
