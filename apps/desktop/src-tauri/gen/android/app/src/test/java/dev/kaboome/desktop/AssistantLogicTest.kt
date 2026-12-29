package dev.kaboome.desktop

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistantLogicTest {
    @Test
    fun onlyPhonesThatCanRunTheModelAreSupported() {
        assertTrue(AssistantLogic.supported(listOf("arm64-v8a", "armeabi-v7a"), 5_600_000_000))
        assertFalse("32 bit", AssistantLogic.supported(listOf("armeabi-v7a"), 8_000_000_000))
        assertFalse("too little memory", AssistantLogic.supported(listOf("arm64-v8a"), 3_800_000_000))
    }

    @Test
    fun theDownloadLeavesSomeSpace() {
        assertTrue(AssistantLogic.fits(3_000_000_000, 2_481_831_936))
        assertFalse(AssistantLogic.fits(2_600_000_000, 2_481_831_936))
    }

    @Test
    fun theChecksumIsTheUsualOne() {
        var seen = 0L
        val sum = AssistantLogic.sha256("abc".byteInputStream()) { seen = it }
        assertEquals("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad", sum)
        assertEquals(3L, seen)
    }

    @Test
    fun wholeNumbersStayWhole() {
        val args = mapOf("minutes" to 240.0, "share" to 0.5, "lines" to listOf(1.0, 2.0), "title" to "Report", "none" to null)
        assertEquals(
            mapOf("minutes" to 240L, "share" to 0.5, "lines" to listOf(1L, 2L), "title" to "Report", "none" to null),
            AssistantLogic.plain(args),
        )
    }
}
