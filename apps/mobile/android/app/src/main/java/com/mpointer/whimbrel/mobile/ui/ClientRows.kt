package com.mpointer.whimbrel.mobile.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.onClick
import androidx.compose.ui.semantics.role
import androidx.compose.ui.text.font.FontWeight
import com.mpointer.whimbrel.mobile.R
import com.mpointer.whimbrel.mobile.design.WCard
import com.mpointer.whimbrel.mobile.design.WTokens
import com.mpointer.whimbrel.mobile.design.style
import com.mpointer.whimbrel.mobile.read.ClientStrings
import com.mpointer.whimbrel.mobile.read.ClientText
import com.mpointer.whimbrel.mobile.read.PhoneClientRow
import com.mpointer.whimbrel.mobile.read.WorkWord
import com.mpointer.whimbrel.mobile.theme.LocalStatusInks
import com.mpointer.whimbrel.mobile.theme.ThemeToken

/** "Clients and topics", with the person's word. */
@Composable
internal fun clientsHeading(word: WorkWord): String = when (word.key) {
    "customer" -> stringResource(R.string.clients_heading_customer)
    "project" -> stringResource(R.string.clients_heading_project)
    "engagement" -> stringResource(R.string.clients_heading_engagement)
    "product" -> stringResource(R.string.clients_heading_product)
    "matter" -> stringResource(R.string.clients_heading_matter)
    "case" -> stringResource(R.string.clients_heading_case)
    "account" -> stringResource(R.string.clients_heading_account)
    "custom" -> stringResource(R.string.clients_heading_custom, word.many)
    else -> stringResource(R.string.clients_heading_client)
}

/**
 * One client: its name, status, counts each way and next meeting, or only the name without a status. The whole
 * card opens the topic page and is read as one sentence.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ClientRow(row: PhoneClientRow, strings: ClientStrings, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    val status = ClientText.status(row, strings)
    val spoken = ClientText.spoken(row, strings)
    WCard(
        Modifier.clip(RoundedCornerShape(WTokens.Radius.card)).clickable(role = Role.Button, onClick = onClick)
            .clearAndSetSemantics { contentDescription = spoken; role = Role.Button; onClick { onClick(); true } },
        raised = true,
    ) {
        Row(
            Modifier.heightIn(min = WTokens.Size.target),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(WTokens.Space.sm),
        ) {
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(WTokens.Space.xs)) {
                Text(row.name, style = WTokens.TypeScale.subtitle.style())
                if (status != null) {
                    val ink = statusToken(row.status)?.let { LocalStatusInks.current[it] }
                    // Quiet is grey; under high contrast the other four are the text color.
                    val plain = if (row.status == "quiet") scheme.onSurfaceVariant else scheme.onSurface
                    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(WTokens.Space.xs)) {
                        StatusShape(row.status, ink?.mark ?: plain)
                        Text(status, style = WTokens.TypeScale.secondary.style().copy(fontWeight = FontWeight.SemiBold), color = ink?.word ?: plain)
                    }
                    FlowRow(horizontalArrangement = Arrangement.spacedBy(WTokens.Space.md)) {
                        val counts = WTokens.TypeScale.secondary.style()
                        Text(strings.youOwe(row.youOwe), style = counts, color = scheme.onSurfaceVariant)
                        Text(strings.owedToYou(row.owedToYou), style = counts, color = scheme.onSurfaceVariant)
                    }
                    row.nextMeeting?.let { next ->
                        Text(strings.next(next.title), style = WTokens.TypeScale.secondary.style())
                        Text(strings.dayTime(next.startUnixMs), style = WTokens.TypeScale.time.style(), color = scheme.primary)
                    }
                }
            }
            Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null, tint = scheme.onSurfaceVariant)
        }
    }
}

private fun statusToken(status: String?) = when (status) {
    "overdue" -> ThemeToken.danger
    "due_soon" -> ThemeToken.warning
    "waiting" -> ThemeToken.waiting
    "on_track" -> ThemeToken.success
    else -> null
}

/** One shape per status, so it never rests on color: the Mac's triangle, clock, hourglass, check and moon. */
@Composable
private fun StatusShape(status: String?, color: Color) {
    // Offscreen, so that cutting one shape out of another clears to the card and not to black.
    Canvas(Modifier.size(textIconSize(14)).graphicsLayer(compositingStrategy = CompositingStrategy.Offscreen)) {
        val s = size.minDimension
        fun at(x: Float, y: Float) = Offset(x * s, y * s)
        fun triangle(a: Offset, b: Offset, c: Offset) = drawPath(Path().apply { moveTo(a.x, a.y); lineTo(b.x, b.y); lineTo(c.x, c.y); close() }, color)
        fun cut(from: Offset, to: Offset) = drawLine(Color.Transparent, from, to, 0.13f * s, StrokeCap.Round, blendMode = BlendMode.Clear)
        when (status) {
            "overdue" -> {
                triangle(at(0.5f, 0.04f), at(1f, 0.94f), at(0f, 0.94f))
                cut(at(0.5f, 0.38f), at(0.5f, 0.62f))
                cut(at(0.5f, 0.79f), at(0.5f, 0.8f))
            }
            "due_soon" -> {
                drawCircle(color, s / 2)
                cut(at(0.5f, 0.5f), at(0.5f, 0.22f))
                cut(at(0.5f, 0.5f), at(0.72f, 0.6f))
            }
            "waiting" -> {
                triangle(at(0.14f, 0.08f), at(0.86f, 0.08f), at(0.5f, 0.5f))
                triangle(at(0.14f, 0.92f), at(0.86f, 0.92f), at(0.5f, 0.5f))
                drawLine(color, at(0.12f, 0.06f), at(0.88f, 0.06f), 0.12f * s)
                drawLine(color, at(0.12f, 0.94f), at(0.88f, 0.94f), 0.12f * s)
            }
            "on_track" -> {
                drawCircle(color, s / 2)
                val tick = Path().apply { moveTo(0.27f * s, 0.52f * s); lineTo(0.44f * s, 0.69f * s); lineTo(0.74f * s, 0.34f * s) }
                drawPath(tick, Color.Transparent, style = Stroke(0.13f * s, cap = StrokeCap.Round), blendMode = BlendMode.Clear)
            }
            "quiet" -> {
                drawCircle(color, s / 2)
                drawCircle(Color.Transparent, 0.4f * s, at(0.74f, 0.3f), blendMode = BlendMode.Clear)
            }
        }
    }
}
