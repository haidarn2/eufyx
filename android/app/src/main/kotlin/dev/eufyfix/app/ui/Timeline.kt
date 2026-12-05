package dev.eufyfix.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.clipRect
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChanged
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.core.api.RecordedEvent
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

const val DAY = 86400

/**
 * One day of a camera's recordings: 24/7 coverage as a tinted band, events as coloured marks, the rest of
 * today hatched. Pinch to zoom (10 min .. 24 h), drag to pan, tap to play from that moment, drag the
 * playhead to scrub. Times are seconds since the day's midnight.
 */
@Composable
fun Timeline(
    ranges: List<Pair<Int, Int>>,
    events: List<RecordedEvent>,
    nowSec: Int?, // null for a past day
    playheadSec: Int?,
    view: Pair<Float, Float>, // (start, span) in seconds
    onView: (Float, Float) -> Unit,
    onSeek: (Int) -> Unit,
    onScrub: (Int) -> Unit,
    onScrubEnd: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val text = rememberTextMeasurer()
    var scrubbing by remember { mutableStateOf<Int?>(null) }
    val viewState by rememberUpdatedState(view)
    val playhead by rememberUpdatedState(playheadSec)
    var widthPx by remember { mutableFloatStateOf(1f) }

    fun secAt(x: Float): Float { val (a, s) = viewState; return a + x / widthPx * s }
    fun xOf(sec: Float): Float { val (a, s) = viewState; return (sec - a) / s * widthPx }
    fun clampView(a: Float, s: Float): Pair<Float, Float> {
        val span = s.coerceIn(600f, DAY.toFloat())
        return Pair(a.coerceIn(0f, DAY - span), span)
    }

    Canvas(
        modifier.fillMaxWidth().height(76.dp).pointerInput(Unit) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                val ph = playhead
                val onKnob = ph != null && abs(down.position.x - xOf(ph.toFloat())) < 28.dp.toPx()
                var moved = false
                var lastScrubSent = 0L
                if (onKnob) scrubbing = ph
                do {
                    val ev = awaitPointerEvent()
                    val pressed = ev.changes.filter { it.pressed }
                    if (pressed.isEmpty()) break
                    if (onKnob && pressed.size == 1) {
                        val c = pressed[0]
                        if (c.positionChanged()) {
                            moved = true
                            val s = secAt(c.position.x).toInt().coerceIn(0, DAY - 1)
                            scrubbing = s
                            val now = System.currentTimeMillis()
                            if (now - lastScrubSent > 120) { lastScrubSent = now; onScrub(s) }
                            c.consume()
                        }
                    } else {
                        val zoom = ev.calculateZoom()
                        val pan = ev.calculatePan()
                        if (zoom != 1f || abs(pan.x) > 0.5f) {
                            if (abs(pan.x) > 2f || zoom != 1f) moved = true
                            val (a, s) = viewState
                            val c = ev.calculateCentroid(useCurrent = true).x
                            val anchor = a + c / widthPx * s
                            val ns = s / zoom
                            val na = anchor - c / widthPx * ns - pan.x / widthPx * ns
                            val (ca, cs) = clampView(na, ns)
                            onView(ca, cs)
                            ev.changes.forEach { it.consume() }
                        }
                    }
                } while (true)
                if (onKnob) {
                    val s = scrubbing
                    scrubbing = null
                    if (s != null && moved) onScrubEnd(s)
                } else if (!moved) {
                    onSeek(secAt(down.position.x).toInt().coerceIn(0, DAY - 1))
                }
            }
        },
    ) {
        widthPx = size.width
        drawTimeline(ranges, events, nowSec, scrubbing ?: playheadSec, view, text)
    }
}

private fun DrawScope.drawTimeline(
    ranges: List<Pair<Int, Int>>,
    events: List<RecordedEvent>,
    nowSec: Int?,
    playhead: Int?,
    view: Pair<Float, Float>,
    text: TextMeasurer,
) {
    val (a, s) = view
    val w = size.width
    fun x(sec: Float) = (sec - a) / s * w
    val bandTop = 22.dp.toPx()
    val bandH = size.height - bandTop - 4.dp.toPx()

    // band background
    drawRoundRect(C.panel2, Offset(0f, bandTop), Size(w, bandH), CornerRadius(8.dp.toPx()))
    // 24/7 coverage
    for ((r0, r1) in ranges) {
        val x0 = max(0f, x(r0.toFloat()))
        val x1 = min(w, x(r1.toFloat()))
        if (x1 <= x0) continue
        drawRect(C.accent.copy(alpha = 0.22f), Offset(x0, bandTop), Size(x1 - x0, bandH))
        drawRect(C.accent.copy(alpha = 0.85f), Offset(x0, bandTop + bandH - 2.dp.toPx()), Size(x1 - x0, 2.dp.toPx()))
    }
    // later today: hatched, clipped to its own area
    if (nowSec != null && nowSec < DAY) {
        val xn = max(0f, x(nowSec.toFloat()))
        if (xn < w) clipRect(xn, bandTop, w, bandTop + bandH) {
            val step = 7.dp.toPx()
            var gx = xn - bandH
            while (gx < w) {
                drawLine(Color(0x22FFFFFF), Offset(gx, bandTop + bandH), Offset(gx + bandH, bandTop), 1.dp.toPx())
                gx += step
            }
        }
    }
    // events
    val minW = 3.dp.toPx()
    for (e in events) {
        val x0 = x(e.startSec.toFloat())
        val x1 = max(x0 + minW, x(e.endSec.toFloat()))
        if (x1 < 0 || x0 > w) continue
        val color = C.eventColor(e.types.firstOrNull() ?: "motion")
        drawRoundRect(color, Offset(x0, bandTop + bandH * 0.22f), Size(x1 - x0, bandH * 0.56f), CornerRadius(2.dp.toPx()))
    }
    // ticks + labels (12-hour)
    val tick = listOf(60, 300, 600, 900, 1800, 3600, 7200, 10800, 21600).firstOrNull { it / s * w >= 70.dp.toPx() } ?: 21600
    var t = (a / tick).toInt() * tick
    val style = TextStyle(color = C.muted, fontSize = 10.5.sp)
    while (t <= a + s) {
        val tx = x(t.toFloat())
        if (tx >= 0) {
            drawLine(Color(0x33FFFFFF), Offset(tx, bandTop - 4.dp.toPx()), Offset(tx, bandTop), 1.dp.toPx())
            val label = clock12(t).replace(":00 ", " ").let { if (tick < 3600) clock12(t) else it }
            val layout = text.measure(label, style)
            val lx = (tx - layout.size.width / 2f).coerceIn(0f, w - layout.size.width)
            drawText(layout, topLeft = Offset(lx, 2.dp.toPx()))
        }
        t += tick
    }
    // playhead
    if (playhead != null) {
        val px = x(playhead.toFloat())
        if (px in -2f..w + 2f) {
            drawLine(Color.White, Offset(px, bandTop - 2.dp.toPx()), Offset(px, size.height), 2.dp.toPx())
            drawCircle(Color.White, 5.dp.toPx(), Offset(px, size.height - 4.dp.toPx()))
        }
    }
}
