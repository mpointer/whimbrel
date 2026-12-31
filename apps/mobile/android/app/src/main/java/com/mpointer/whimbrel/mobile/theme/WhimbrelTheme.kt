package com.mpointer.whimbrel.mobile.theme

import android.app.UiModeManager
import android.content.Context
import android.os.Build
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.ColorScheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.stringResource
import com.mpointer.whimbrel.mobile.R
import com.mpointer.whimbrel.mobile.design.LocalWAppearance
import com.mpointer.whimbrel.mobile.design.LocalWStrings
import com.mpointer.whimbrel.mobile.design.WAppearance
import com.mpointer.whimbrel.mobile.design.WStrings

/** The tokens Material has no slot for, read as `LocalThemePalette.current`. */
data class ExtraColors(
    val success: Color, val warning: Color, val link: Color,
    val highlight: Color, val selection: Color, val accentSecondary: Color, val accentHighlight: Color,
)

val LocalThemePalette = staticCompositionLocalOf {
    ExtraColors(Color.Unspecified, Color.Unspecified, Color.Unspecified, Color.Unspecified, Color.Unspecified, Color.Unspecified, Color.Unspecified)
}

private fun opaque(rgb: Int) = Color(0xFF000000.toInt() or rgb)

private fun ThemePalette.color(t: ThemeToken) = opaque(getValue(t))

/** A status color for its word and for its shape. */
data class StatusInk(val word: Color, val mark: Color)

/** By token; empty under high contrast, where all four are the text color. */
val LocalStatusInks = staticCompositionLocalOf { emptyMap<ThemeToken, StatusInk>() }

/** Under the High Contrast theme or the system's contrast setting the four are the text color. */
internal fun statusInks(palette: ThemePalette, themeId: String, highContrast: Boolean): Map<ThemeToken, StatusInk> =
    if (highContrast || themeId == "high-contrast") emptyMap() else palette.statusInks()

private fun ThemePalette.statusInks() = listOf(ThemeToken.danger, ThemeToken.warning, ThemeToken.waiting, ThemeToken.success).associateWith {
    StatusInk(
        word = opaque(ThemeContrast.statusColor(this, it, ThemeContrast.minimum)),
        mark = opaque(ThemeContrast.statusColor(this, it, ThemeContrast.markMinimum)),
    )
}

internal fun ThemePalette.toColorScheme(dark: Boolean): ColorScheme {
    fun c(t: ThemeToken) = color(t)
    val base = if (dark) darkColorScheme() else lightColorScheme()
    return base.copy(
        background = c(ThemeToken.backgroundPage), onBackground = c(ThemeToken.textPrimary),
        surface = c(ThemeToken.backgroundPage), onSurface = c(ThemeToken.textPrimary),
        surfaceVariant = c(ThemeToken.backgroundCard), onSurfaceVariant = c(ThemeToken.textSecondary),
        surfaceContainerLowest = c(ThemeToken.backgroundPage), surfaceContainerLow = c(ThemeToken.backgroundCard),
        surfaceContainer = c(ThemeToken.backgroundCard), surfaceContainerHigh = c(ThemeToken.backgroundCard),
        surfaceContainerHighest = c(ThemeToken.backgroundCard),
        primary = c(ThemeToken.accentPrimary), onPrimary = c(ThemeToken.textOnAccent),
        secondary = c(ThemeToken.accentSecondary), tertiary = c(ThemeToken.accentHighlight),
        error = c(ThemeToken.error),
        outline = c(ThemeToken.border), outlineVariant = c(ThemeToken.border),
        // Every slot a component can draw from comes from a Whimbrel token, so no Material default (purple) shows.
        onSecondary = c(ThemeToken.textOnAccent), onTertiary = c(ThemeToken.textOnAccent), onError = c(ThemeToken.textOnAccent),
        primaryContainer = c(ThemeToken.selection), onPrimaryContainer = c(ThemeToken.textPrimary),
        secondaryContainer = c(ThemeToken.selection), onSecondaryContainer = c(ThemeToken.textPrimary),
        tertiaryContainer = c(ThemeToken.highlight), onTertiaryContainer = c(ThemeToken.textPrimary),
        // contentColorFor(backgroundCard) lands here first (cards, sheets share that colour), so this is the default text colour on them.
        errorContainer = c(ThemeToken.backgroundCard), onErrorContainer = c(ThemeToken.textPrimary),
        surfaceTint = c(ThemeToken.accentPrimary), inversePrimary = c(ThemeToken.accentPrimary),
        inverseSurface = c(ThemeToken.textPrimary), inverseOnSurface = c(ThemeToken.backgroundPage),
        surfaceBright = c(ThemeToken.backgroundCard), surfaceDim = c(ThemeToken.backgroundPage),
    )
}

/** Wraps [content] in the selected theme's Material 3 scheme; a one-variant theme already serves both appearances. */
@Composable
fun WhimbrelTheme(store: ThemeStore, content: @Composable () -> Unit) {
    val themes by store.themes.collectAsState()
    val id by store.selectedId.collectAsState()
    val theme = themes.firstOrNull { it.id == id } ?: ThemeDefaults.theme
    val dark = isSystemInDarkTheme()
    val palette = if (dark) theme.dark else theme.light
    val extras = ExtraColors(
        success = palette.color(ThemeToken.success), warning = palette.color(ThemeToken.warning), link = palette.color(ThemeToken.link),
        highlight = palette.color(ThemeToken.highlight), selection = palette.color(ThemeToken.selection),
        accentSecondary = palette.color(ThemeToken.accentSecondary), accentHighlight = palette.color(ThemeToken.accentHighlight),
    )
    // The design-system components read these: light or dark with the system's contrast setting, and
    // their own words from resources (the recording words stay English until the phones record).
    val context = LocalContext.current
    val highContrast = Build.VERSION.SDK_INT >= 34 && (context.getSystemService(Context.UI_MODE_SERVICE) as UiModeManager).contrast > 0.5f
    val whimbrelWrote = stringResource(R.string.w_whimbrel_wrote)
    val sourceNumber = stringResource(R.string.w_source_number)
    val words = WStrings(
        now = stringResource(R.string.read_now), done = stringResource(R.string.done),
        problem = stringResource(R.string.w_problem), notDone = stringResource(R.string.w_not_done),
        searchPlaceholder = stringResource(R.string.w_search_placeholder), memory = stringResource(R.string.w_memory),
        transcriptMoment = stringResource(R.string.w_transcript_moment), seenOnScreen = stringResource(R.string.w_seen_on_screen),
        open = stringResource(R.string.w_open), listening = stringResource(R.string.w_listening), cited = stringResource(R.string.w_cited),
        loading = stringResource(R.string.w_loading), tryAgain = stringResource(R.string.w_try_again), offline = stringResource(R.string.w_offline),
        whimbrelWrote = { whimbrelWrote.format(it) }, sourceNumber = { sourceNumber.format(it) },
    )
    CompositionLocalProvider(
        LocalThemePalette provides extras, LocalWAppearance provides WAppearance(dark, highContrast), LocalWStrings provides words,
        LocalStatusInks provides statusInks(palette, theme.id, highContrast),
    ) {
        MaterialTheme(colorScheme = palette.toColorScheme(dark), content = content)
    }
}
