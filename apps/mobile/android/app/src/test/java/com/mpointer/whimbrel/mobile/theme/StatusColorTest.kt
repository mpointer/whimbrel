package com.mpointer.whimbrel.mobile.theme

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/** The rule in `docs/ui-redesign/skins.md`, "Status colors", as `core/skins/src/contrast.rs` applies it. */
class StatusColorTest {
    private val light = ThemeDefaults.theme.light

    @Test
    fun aColorThatReadsIsKeptAndOneThatFailsIsTheTextColorAlone() {
        // Grey on white: 3.5 to 1, enough for a shape and not for a word.
        val palette = light + mapOf(
            ThemeToken.backgroundPage to 0xFFFFFF, ThemeToken.backgroundCard to 0xFFFFFF,
            ThemeToken.textPrimary to 0x000000, ThemeToken.warning to 0x888888,
        )
        assertEquals(0x000000, ThemeContrast.statusColor(palette, ThemeToken.warning, ThemeContrast.minimum))
        assertEquals(0x888888, ThemeContrast.statusColor(palette, ThemeToken.warning, ThemeContrast.markMinimum))
        assertEquals("the others keep theirs", palette[ThemeToken.danger], ThemeContrast.statusColor(palette, ThemeToken.danger, ThemeContrast.minimum))
    }

    @Test
    fun itMustReadOnThePageAndOnTheCard() {
        val palette = light + mapOf(ThemeToken.backgroundPage to 0xFFFFFF, ThemeToken.backgroundCard to 0x000000, ThemeToken.success to 0x000000)
        assertEquals(palette[ThemeToken.textPrimary], ThemeContrast.statusColor(palette, ThemeToken.success, ThemeContrast.markMinimum))
    }

    @Test
    fun highContrastHasNoStatusColors() {
        assertEquals(4, statusInks(light, "default", false).size)
        assertTrue(statusInks(light, "default", true).isEmpty())
        assertTrue(statusInks(light, "high-contrast", false).isEmpty())
    }

    @Test
    fun everyBundledPaletteReads() {
        val statuses = listOf(ThemeToken.danger, ThemeToken.warning, ThemeToken.waiting, ThemeToken.success)
        val bundled = listOf("default", "high-contrast", "sepia", "slate").map { ThemeLoader.parse(ThemeTestFiles.read("$it.json"))!! }
        for (theme in bundled) for (p in listOf(theme.light, theme.dark)) for (token in statuses) {
            val c = ThemeContrast.statusColor(p, token, ThemeContrast.minimum)
            for (under in listOf(ThemeToken.backgroundPage, ThemeToken.backgroundCard)) {
                assertTrue("${theme.id} $token", ThemeContrast.ratio(c, p.getValue(under)) >= ThemeContrast.minimum)
            }
        }
    }
}
