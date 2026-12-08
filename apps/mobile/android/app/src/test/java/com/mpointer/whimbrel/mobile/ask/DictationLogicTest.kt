package com.mpointer.whimbrel.mobile.ask

import android.speech.SpeechRecognizer
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** Ported from `DictationTests.swift`, plus the Android-only rules for keeping recognition on the device. */
class DictationLogicTest {
    @Test fun deniedMicIsDenied() {
        assertEquals(DictationState.Denied, DictationLogic.state(micGranted = false, onDevice = true))
        assertEquals(DictationState.Denied, DictationLogic.state(micGranted = false, onDevice = false))
    }

    @Test fun noOnDeviceIsUnavailable() {
        assertEquals(DictationState.Unavailable, DictationLogic.state(micGranted = true, onDevice = false))
    }

    @Test fun grantedWithOnDeviceIsIdle() {
        assertEquals(DictationState.Idle, DictationLogic.state(micGranted = true, onDevice = true))
    }

    @Test fun mergeKeepsTypedTextAndHeardWords() {
        assertEquals("Who attended?", DictationLogic.merge("Who", "attended?"))
        assertEquals("hello", DictationLogic.merge("", "hello"))
        assertEquals("Who", DictationLogic.merge("Who", ""))
        assertEquals("", DictationLogic.merge("", ""))
    }

    @Test fun api31AsksTheOnDeviceRecognizer() {
        assertTrue(DictationLogic.onDeviceSupported(31, onDeviceAvailable = true))
        assertTrue(DictationLogic.onDeviceSupported(34, onDeviceAvailable = true))
        assertFalse(DictationLogic.onDeviceSupported(34, onDeviceAvailable = false))
    }

    @Test fun beforeApi31DictationIsNeverOnDevice() {
        assertFalse(DictationLogic.onDeviceSupported(30, onDeviceAvailable = true))
        assertFalse(DictationLogic.onDeviceSupported(29, onDeviceAvailable = true))
        assertEquals(DictationState.Unavailable, DictationLogic.state(micGranted = true, onDevice = DictationLogic.onDeviceSupported(30, true)))
    }

    @Test fun missingLanguageMeansUnavailable() {
        assertTrue(DictationLogic.isUnsupported(12))
        assertTrue(DictationLogic.isUnsupported(13))
    }

    @Test fun quietErrorsEndTheTurnOnly() {
        for (e in listOf(SpeechRecognizer.ERROR_NO_MATCH, SpeechRecognizer.ERROR_SPEECH_TIMEOUT, SpeechRecognizer.ERROR_AUDIO, SpeechRecognizer.ERROR_CLIENT)) {
            assertFalse("error $e", DictationLogic.isUnsupported(e))
        }
    }
}
