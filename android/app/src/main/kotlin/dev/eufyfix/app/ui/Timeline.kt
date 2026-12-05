package dev.eufyfix.app.ui

import androidx.compose.animation.core.FloatExponentialDecaySpec
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animate
import androidx.compose.animation.core.animateDecay
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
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
import androidx.compose.ui.input.pointer.util.VelocityTracker
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.text.TextMeasurer
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.Job
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

const val DAY = 86400
const val MIN_SPAN = 60f
private const val STILL_MS = 280L

/**
 * One day of a camera's recordings, touch-first: the white playhead stays fixed in the centre and the day
 * moves under it. Drag (with fling) to move through time, pinch to zoom (1 min .. 24 h) around the playhead,
 * tap a moment to jump to it. Nothing is seeked while a finger is down: one seek goes out when the timeline
 * comes to rest, so the HomeBase isn't asked to restart its feed on every drag movement. While playing, the
 * timeline follows the picture. Times are seconds since the day's midnight.
 */
@Composable
fun Timeline(
    ranges: List<Pair<Int, Int>>,
    events: List<RecordedEvent>,
    nowSec: Int?, // null for a past day
    playheadSec: Int?,
    span: Float,
    onSpan: (Float) -> Unit,
    onSeek: (Int) -> Unit,
    modifier: Modifier = Modifier,
    /** A slim strip (under or over the video) instead of the full-height timeline. */
    compact: Boolean = false,
) {
    val text = rememberTextMeasurer()
    val scope = rememberCoroutineScope()
    val touchSlop = LocalViewConfiguration.current.touchSlop
    val spanNow by rememberUpdatedState(span)
    val maxSec by rememberUpdatedState((nowSec ?: DAY).toFloat().coerceIn(0f, DAY.toFloat()))
    val seek by rememberUpdatedState(onSeek)

    var center by remember { mutableFloatStateOf((playheadSec ?: nowSec ?: DAY / 2).toFloat()) }
    var touching by remember { mutableStateOf(false) } // a finger is down or the timeline is still moving
    var target by remember { mutableStateOf<Int?>(null) } // seek sent, picture not there yet
    var targetAt by remember { mutableLongStateOf(0L) }
    var widthPx by remember { mutableFloatStateOf(1f) }
    var motion by remember { mutableStateOf<Job?>(null) }
    var gestures by remember { mutableIntStateOf(0) }

    fun clamp(v: Float) = v.coerceIn(0f, maxSec)

    var sentSec by remember { mutableStateOf<Int?>(null) } // the last seek sent during this gesture

    /** Ask for `sec` (once per distinct second), and hold the timeline there until the picture arrives. */
    fun send(sec: Float) {
        val s = sec.toInt().coerceIn(0, DAY - 1)
        target = s
        targetAt = System.currentTimeMillis()
        if (sentSec?.let { abs(it - s) <= 1 } == true) return
        sentSec = s
        seek(s)
    }

    fun settle() {
        send(center)
        touching = false
    }

    // Follow the picture, unless the user is moving the timeline or a seek hasn't landed yet.
    LaunchedEffect(playheadSec, touching) {
        val p = playheadSec ?: return@LaunchedEffect
        if (touching) return@LaunchedEffect
        target?.let { t ->
            if (abs(p - t) > 6 && System.currentTimeMillis() - targetAt < 10_000) return@LaunchedEffect
            target = null
        }
        val to = p.toFloat()
        if (abs(to - center) > 10f) center = to
        else animate(center, to, animationSpec = tween(260, easing = LinearEasing)) { v, _ -> center = v }
    }

    val (edges, edgeMod) = rememberEdgeGuard()
    Canvas(
        modifier.fillMaxWidth().height(if (compact) 62.dp else 84.dp).then(edgeMod).pointerInput(Unit) {
            awaitEachGesture {
                val down = awaitFirstDown(requireUnconsumed = false)
                // Starting in a back-gesture strip (the timeline runs to the screen's edge): leave it to the system.
                if (edges.inEdge(down.position.x)) return@awaitEachGesture
                motion?.cancel()
                val gesture = ++gestures
                touching = true
                sentSec = null
                val vt = VelocityTracker()
                vt.addPosition(down.uptimeMillis, down.position)
                var dragged = 0f
                var moving = false
                var pinched = false
                // Drag up while scrubbing for precision: the higher the finger above the timeline, the finer the
                // scale (like video scrubbing on iOS). The zoom stays after release.
                val baseSpan = spanNow
                val upStart = 20.dp.toPx()
                val upScale = 90.dp.toPx()
                do {
                    // A finger resting on the timeline for a moment: start that seek now, before it lifts.
                    val ev = withTimeoutOrNull(STILL_MS) { awaitPointerEvent() }
                    if (ev == null) {
                        if (moving && !pinched) send(center)
                        continue
                    }
                    val pressed = ev.changes.filter { it.pressed }
                    if (pressed.isEmpty()) break
                    if (pressed.size >= 2) {
                        pinched = true
                        val z = ev.calculateZoom()
                        if (z != 1f) onSpan((spanNow / z).coerceIn(MIN_SPAN, DAY.toFloat()))
                        ev.changes.forEach { it.consume() }
                    } else if (!pinched) {
                        val c = pressed[0]
                        val dx = c.position.x - c.previousPosition.x
                        dragged += abs(dx) + abs(c.position.y - c.previousPosition.y)
                        if (!moving && dragged > touchSlop) moving = true
                        if (moving) {
                            val up = down.position.y - c.position.y
                            if (up > upStart) {
                                val ns = (baseSpan * kotlin.math.exp(-(up - upStart) / upScale)).coerceIn(MIN_SPAN, DAY.toFloat())
                                if (abs(ns - spanNow) > 0.5f) onSpan(ns)
                            }
                            center = clamp(center - dx / widthPx * spanNow)
                            c.consume()
                        }
                        vt.addPosition(c.uptimeMillis, c.position)
                    }
                } while (true)
                when {
                    pinched -> touching = false // zoom only; keep playing where we are
                    moving -> {
                        val v = -vt.calculateVelocity().x / widthPx * spanNow // seconds of timeline per second
                        if (abs(v) > spanNow * 0.15f) {
                            // A fling: seek to where it will stop right away, while it glides there.
                            val decay = FloatExponentialDecaySpec(frictionMultiplier = 2.2f)
                            send(clamp(decay.getTargetValue(center, v)))
                            motion = scope.launch {
                                animateDecay(center, v, decay) { value, _ ->
                                    val c = clamp(value)
                                    center = c
                                    if (c != value) throw kotlinx.coroutines.CancellationException("edge")
                                }
                            }.also { j -> j.invokeOnCompletion { if (gesture == gestures) touching = false } }
                        } else settle()
                    }
                    else -> {
                        // Tap: play that moment and glide it to the playhead.
                        val to = clamp(center + (down.position.x - widthPx / 2) / widthPx * spanNow)
                        send(to) // the seek goes out now; the glide is just for the eye
                        motion = scope.launch {
                            animate(center, to, animationSpec = tween(220)) { v, _ -> center = v }
                        }.also { j -> j.invokeOnCompletion { if (gesture == gestures) touching = false } }
                    }
                }
            }
        },
    ) {
        widthPx = size.width
        drawTimeline(ranges, events, nowSec, center, span, touching, text, compact)
    }
}

private fun DrawScope.drawTimeline(
    ranges: List<Pair<Int, Int>>,
    events: List<RecordedEvent>,
    nowSec: Int?,
    center: Float,
    s: Float,
    touching: Boolean,
    text: TextMeasurer,
    compact: Boolean,
) {
    val a = center - s / 2
    val w = size.width
    fun x(sec: Float) = (sec - a) / s * w
    val bandTop = (if (compact) 19 else 26).dp.toPx()
    val bandH = size.height - bandTop - (if (compact) 4 else 6).dp.toPx()
    val dayX0 = max(0f, x(0f))
    val dayX1 = min(w, x(DAY.toFloat()))

    // band background (only the day itself; outside it stays empty)
    if (dayX1 > dayX0) drawRoundRect(C.panel2, Offset(dayX0, bandTop), Size(dayX1 - dayX0, bandH), CornerRadius(8.dp.toPx()))
    // 24/7 coverage
    for ((r0, r1) in ranges) {
        val x0 = max(0f, x(r0.toFloat()))
        val x1 = min(w, x(r1.toFloat()))
        if (x1 <= x0) continue
        drawRect(C.accent.copy(alpha = 0.22f), Offset(x0, bandTop), Size(x1 - x0, bandH))
        drawRect(C.accent.copy(alpha = 0.85f), Offset(x0, bandTop + bandH - 2.dp.toPx()), Size(x1 - x0, 2.dp.toPx()))
    }
    // later today: hatched
    if (nowSec != null && nowSec < DAY) {
        val xn = max(0f, x(nowSec.toFloat()))
        val xe = min(w, dayX1)
        if (xn < xe) clipRect(xn, bandTop, xe, bandTop + bandH) {
            val step = 7.dp.toPx()
            var gx = xn - bandH
            while (gx < xe) {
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
    // Ticks: labelled majors at least ~76 dp apart, unlabelled minors down to ~9 dp apart, so the scale stays
    // readable at every zoom (seconds when zoomed right in, hours when out). 12-hour labels.
    val steps = listOf(1, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 21600)
    val major = steps.firstOrNull { it / s * w >= 76.dp.toPx() } ?: 21600
    val minor = steps.firstOrNull { it / s * w >= 9.dp.toPx() && major % it == 0 }?.takeIf { it < major }
    val lo = max(0f, a)
    val hi = min(DAY.toFloat(), a + s)
    if (minor != null) {
        var m = (lo / minor).toInt() * minor
        while (m <= hi) {
            if (m % major != 0) {
                val mx = x(m.toFloat())
                val half = m % (minor * 5) == 0 && minor * 5 < major
                drawLine(Color(if (half) 0x40FFFFFF else 0x24FFFFFF), Offset(mx, bandTop - (if (half) 3 else 2).dp.toPx()), Offset(mx, bandTop + bandH * (if (half) 0.28f else 0.16f)), 1.dp.toPx())
            }
            m += minor
        }
    }
    var t = (lo / major).toInt() * major
    val style = TextStyle(color = C.muted, fontSize = if (compact) 9.5.sp else 10.5.sp)
    while (t <= hi) {
        val tx = x(t.toFloat())
        if (tx >= 0) {
            drawLine(Color(0x55FFFFFF), Offset(tx, bandTop - 5.dp.toPx()), Offset(tx, bandTop + bandH * 0.4f), 1.dp.toPx())
            val label = when {
                major < 60 -> clock12(t % DAY, seconds = true)
                major < 3600 -> clock12(t % DAY)
                else -> clock12(t % DAY).replace(":00 ", " ")
            }
            val layout = text.measure(label, style)
            drawText(layout, topLeft = Offset(tx - layout.size.width / 2f, (if (compact) 2 else 4).dp.toPx()))
        }
        t += major
    }
    // the fixed playhead
    val px = w / 2
    drawLine(Color.White, Offset(px, bandTop - 6.dp.toPx()), Offset(px, size.height), 2.dp.toPx())
    // while moving the timeline, the time under the playhead
    if (touching) {
        val layout = text.measure(clock12(center.toInt().coerceIn(0, DAY - 1), seconds = s <= 1800f), TextStyle(color = Color(0xFF111111), fontSize = 11.5.sp, fontWeight = FontWeight.SemiBold))
        val pad = 6.dp.toPx()
        val bw = layout.size.width + pad * 2
        val bh = layout.size.height + 4.dp.toPx()
        drawRoundRect(Color.White, Offset(px - bw / 2, 0f), Size(bw, bh), CornerRadius(bh / 2))
        drawText(layout, topLeft = Offset(px - layout.size.width / 2f, 2.dp.toPx()))
    }
}
