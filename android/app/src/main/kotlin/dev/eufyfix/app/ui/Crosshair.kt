package dev.eufyfix.app.ui

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.foundation.gestures.detectDragGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.Composable
import androidx.compose.runtime.MutableState
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.hapticfeedback.HapticFeedbackType
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.layout.boundsInRoot
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalHapticFeedback
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** The aim crosshair's looks (Settings → player menu). */
enum class CrosshairStyle(val label: String) {
    RING("Ring"), BRACKETS("Brackets"), CROSS("Cross"), RETICLE("Scope"), OFF("Off");

    companion object {
        fun of(name: String?) = entries.firstOrNull { it.name == name } ?: BRACKETS
    }
}

/** Where the crosshair is on screen (root coordinates), so the controls it passes under can fade out. */
val LocalCrosshair = compositionLocalOf<MutableState<Rect?>> { mutableStateOf(null) }

/**
 * Fades this control almost out while the crosshair is over it (so you can see what you're aiming at), and back
 * when it moves off.
 */
fun Modifier.fadeUnderCrosshair(): Modifier = composed {
    val crosshair = LocalCrosshair.current
    var bounds by remember { mutableStateOf<Rect?>(null) }
    val over = crosshair.value?.let { c -> bounds?.overlaps(c) } == true
    val alpha by animateFloatAsState(if (over) 0.06f else 1f, tween(160), label = "fade")
    onGloballyPositioned { bounds = it.boundsInRoot() }.graphicsLayer { this.alpha = alpha }
}

/**
 * The aim crosshair over the wide lens: drag it onto something and let go, and the PTZ lens turns to it (the S4's
 * "go anywhere"). `wide` is the wide lens's rectangle in this box's pixels; `pos` the crosshair in 0..1 of it.
 */
@Composable
fun AimCrosshair(
    wide: Rect, pos: MutableState<Offset>, style: CrosshairStyle, sent: Int,
    onAim: (Offset) -> Unit,
) {
    if (style == CrosshairStyle.OFF || wide.width < 10f || wide.height < 10f) return
    val haptics = LocalHapticFeedback.current
    val density = LocalDensity.current
    val sizePx = with(density) { 64.dp.toPx() }
    var dragging by remember { mutableStateOf(false) }
    val scale by animateFloatAsState(if (dragging) 1.18f else 1f, tween(140), label = "scale")
    val aim by rememberUpdatedState(onAim)
    val rect by rememberUpdatedState(wide)
    val shared = LocalCrosshair.current
    // A ring that spreads out each time an aim is sent.
    val pulse = remember { Animatable(1f) }
    val scope = rememberCoroutineScope()
    androidx.compose.runtime.LaunchedEffect(sent) {
        if (sent > 0) scope.launch { pulse.snapTo(0f); pulse.animateTo(1f, tween(700, easing = LinearEasing)) }
    }
    // A tap elsewhere on the wide lens glides it there (a drag follows the finger directly).
    val shown by androidx.compose.animation.core.animateOffsetAsState(
        pos.value,
        if (dragging) androidx.compose.animation.core.snap() else tween(340, easing = androidx.compose.animation.core.CubicBezierEasing(0.25f, 0.8f, 0.25f, 1f)),
        label = "aim",
    )
    val cx = wide.left + shown.x * wide.width
    val cy = wide.top + shown.y * wide.height
    androidx.compose.runtime.DisposableEffect(Unit) { onDispose { shared.value = null } }
    Box(
        Modifier
            .offset { IntOffset((cx - sizePx / 2).roundToInt(), (cy - sizePx / 2).roundToInt()) }
            .size(64.dp)
            .onGloballyPositioned { c ->
                // Report the drawn mark (the middle of the touch area), not the whole touch target.
                val b = c.boundsInRoot()
                val inset = b.width * 0.25f
                shared.value = Rect(b.left + inset, b.top + inset, b.right - inset, b.bottom - inset)
            }
            .pointerInput(Unit) {
                detectDragGestures(
                    onDragStart = { dragging = true; haptics.performHapticFeedback(HapticFeedbackType.TextHandleMove) },
                    onDragEnd = { dragging = false; aim(pos.value) },
                    onDragCancel = { dragging = false },
                ) { change, drag ->
                    change.consume()
                    val r = rect
                    pos.value = Offset(
                        (pos.value.x + drag.x / r.width).coerceIn(0f, 1f),
                        (pos.value.y + drag.y / r.height).coerceIn(0f, 1f),
                    )
                }
            },
    ) {
        Canvas(Modifier.size(64.dp).graphicsLayer { scaleX = scale; scaleY = scale }) {
            val c = Offset(size.width / 2, size.height / 2)
            val p = pulse.value
            if (p < 1f) drawCircle(Color.White.copy(alpha = (1f - p) * 0.7f), radius = 10.dp.toPx() + p * 26.dp.toPx(), center = c, style = Stroke(2.dp.toPx()))
            val ink = if (dragging) Color(0xFF3DC8FF) else Color.White
            drawMark(style, c, ink)
        }
    }
}

/** One style, drawn twice: a soft dark copy under it so it reads on bright and dark scenes alike. */
private fun DrawScope.drawMark(style: CrosshairStyle, c: Offset, ink: Color) {
    val shadow = Color.Black.copy(alpha = 0.55f)
    val w = 1.6.dp.toPx()
    for ((color, width) in listOf(shadow to w + 2.dp.toPx(), ink to w)) {
        val st = Stroke(width, cap = StrokeCap.Round)
        when (style) {
            CrosshairStyle.RING -> {
                drawCircle(color, radius = 13.dp.toPx(), center = c, style = st)
                drawCircle(color, radius = if (color == ink) 2.dp.toPx() else 3.dp.toPx(), center = c)
            }
            CrosshairStyle.BRACKETS -> {
                val h = 15.dp.toPx(); val l = 6.dp.toPx()
                for ((sx, sy) in listOf(-1f to -1f, 1f to -1f, -1f to 1f, 1f to 1f)) {
                    val corner = Offset(c.x + sx * h, c.y + sy * h)
                    drawLine(color, corner, Offset(corner.x - sx * l, corner.y), width, StrokeCap.Round)
                    drawLine(color, corner, Offset(corner.x, corner.y - sy * l), width, StrokeCap.Round)
                }
                drawCircle(color, radius = if (color == ink) 1.8.dp.toPx() else 2.8.dp.toPx(), center = c)
            }
            CrosshairStyle.CROSS -> {
                val gap = 5.dp.toPx(); val len = 11.dp.toPx()
                drawLine(color, Offset(c.x - gap - len, c.y), Offset(c.x - gap, c.y), width, StrokeCap.Round)
                drawLine(color, Offset(c.x + gap, c.y), Offset(c.x + gap + len, c.y), width, StrokeCap.Round)
                drawLine(color, Offset(c.x, c.y - gap - len), Offset(c.x, c.y - gap), width, StrokeCap.Round)
                drawLine(color, Offset(c.x, c.y + gap), Offset(c.x, c.y + gap + len), width, StrokeCap.Round)
            }
            CrosshairStyle.RETICLE -> {
                val r = 15.dp.toPx(); val t = 6.dp.toPx()
                drawCircle(color, radius = r, center = c, style = st)
                drawLine(color, Offset(c.x - r, c.y), Offset(c.x - r + t, c.y), width, StrokeCap.Round)
                drawLine(color, Offset(c.x + r - t, c.y), Offset(c.x + r, c.y), width, StrokeCap.Round)
                drawLine(color, Offset(c.x, c.y - r), Offset(c.x, c.y - r + t), width, StrokeCap.Round)
                drawLine(color, Offset(c.x, c.y + r - t), Offset(c.x, c.y + r), width, StrokeCap.Round)
                drawCircle(color, radius = if (color == ink) 1.5.dp.toPx() else 2.5.dp.toPx(), center = c)
            }
            CrosshairStyle.OFF -> Unit
        }
    }
}

/** A small preview of a style for the menu. */
@Composable
fun CrosshairSwatch(style: CrosshairStyle, on: Boolean, onClick: () -> Unit) {
    Box(
        Modifier.size(44.dp).clip(RoundedCornerShape(10.dp)).background(if (on) C.accent.copy(alpha = 0.35f) else C.panel2).clickable(onClick = onClick),
    ) {
        Canvas(Modifier.size(44.dp)) {
            val c = Offset(size.width / 2, size.height / 2)
            scale(0.8f, c) {
                if (style == CrosshairStyle.OFF) drawLine(Color.White, Offset(c.x - 9.dp.toPx(), c.y + 9.dp.toPx()), Offset(c.x + 9.dp.toPx(), c.y - 9.dp.toPx()), 1.6.dp.toPx())
                else drawMark(style, c, Color.White)
            }
        }
    }
}
