package com.mpointer.whimbrel.mobile.ask

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ReadAloudLogicTest {
    @Test fun englishIsEnUs() {
        assertEquals("en-US", ReadAloudLogic.voiceLanguage(""))
    }

    @Test fun otherTagsAreKept() {
        assertEquals("en-GB", ReadAloudLogic.voiceLanguage("en-GB"))
        assertEquals("fr", ReadAloudLogic.voiceLanguage("fr"))
    }

    @Test fun shortTextIsOnePiece() {
        assertEquals(listOf("Hello there."), ReadAloudLogic.chunks("  Hello there.  ", 100))
        assertEquals(emptyList<String>(), ReadAloudLogic.chunks("   ", 100))
    }

    @Test fun longTextSplitsAtSentencesWithinTheLimit() {
        val text = "One two three. Four five six. Seven eight nine."
        val pieces = ReadAloudLogic.chunks(text, 20)
        assertEquals(listOf("One two three.", "Four five six.", "Seven eight nine."), pieces)
        assertTrue(pieces.all { it.length <= 20 })
    }

    @Test fun prefersParagraphBreaks() {
        assertEquals(listOf("First part", "Second part"), ReadAloudLogic.chunks("First part\n\nSecond part", 15))
    }

    @Test fun aWordLongerThanTheLimitIsCut() {
        assertEquals(listOf("abcde", "fghij", "k"), ReadAloudLogic.chunks("abcdefghijk", 5))
    }
}
