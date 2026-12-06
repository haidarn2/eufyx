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
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.withFrameMillis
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
import androidx.compose.ui.platform.LocalDensity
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
/** [Timeline]'s "seek sent" marker for going live. */
private const val SENT_LIVE = -1_000_000
/** Live: the red of the LIVE pill and the live edge. */
val LIVE_RED = Color(0xFFFF3B30)

/**
 * One day of a camera's recordings, touch-first: the white playhead stays fixed in the centre and the day
 * moves under it. Drag (with fling) to move through time, pinch to zoom (1 min .. 24 h) around the playhead,
 * tap a moment to jump to it. Nothing is seeked while a finger is down: one seek goes out when the timeline
 * comes to rest, so the HomeBase isn't asked to restart its feed on every drag movement. While playing, the
 * timeline follows the picture. Times are seconds since the day's midnight.
 *
 * Today its right end is now, the live edge: coming to rest there (or in the stretch just before it that the
 * HomeBase hasn't saved yet, drawn hatched) goes live, and while live the playhead rides the edge.
 */
/** One day's 24/7 footage and events, in seconds of that day. */
data class DaySpan(val ranges: List<Pair<Int, Int>>, val events: List<RecordedEvent>)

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
    /** Showing live: the playhead rides the live edge (`nowSec`). */
    live: Boolean = false,
    /** Today: where the stretch the HomeBase hasn't saved yet starts (it runs to `nowSec`). */
    pendingFrom: Int? = null,
    /**
     * Live is on offer (today, camera on): coming to rest at the live edge or in the stretch not saved yet calls
     * this instead of [onSeek] (`band`: it came to rest in that stretch, rather than at the edge).
     */
    onLive: ((band: Boolean) -> Unit)? = null,
    /**
     * The days either side, so the timeline scrolls on past midnight: their 24/7 footage and events (seconds of
     * their own day), or null while not loaded (still drawn as an empty day). No `next` for today.
     */
    prev: DaySpan? = null,
    next: DaySpan? = null,
    /** Whether there's a day after this one (not for today). */
    hasNext: Boolean = false,
    /** The day shown (epoch day): when it changes (scrolled into the next one), the view stays on the same moment. */
    dayKey: Long = 0,
    /** Labels for the days either side, drawn at midnight. */
    prevLabel: String = "",
    nextLabel: String = "",
    /**
     * Whether there's footage to scrub through (24/7). Without it (a camera that only records clips), the timeline
     * just shows where the events are: a tap on one plays it, a pinch zooms, and dragging doesn't move it.
     */
    scrubbable: Boolean = true,
    /**
     * Clips only (no 24/7 between them): coming to rest snaps to the event there, or the next one after it, and the
     * timeline glides onto its start.
     */
    snapToEvents: Boolean = false,
) {
    val text = rememberTextMeasurer()
    val scrubNow by rememberUpdatedState(scrubbable)
    val snapNow by rememberUpdatedState(snapToEvents)
    // The three days joined in this day's seconds, once per change (not on every draw).
    val allRanges = remember(prev, ranges, next) {
        (prev?.ranges?.map { (a, b) -> Pair(a - DAY, b - DAY) } ?: emptyList()) + ranges +
            (next?.ranges?.map { (a, b) -> Pair(a + DAY, b + DAY) } ?: emptyList())
    }
    val allEvents = remember(prev, events, next) {
        (prev?.events?.map { it.copy(startSec = it.startSec - DAY, endSec = it.endSec - DAY) } ?: emptyList()) + events +
            (next?.events?.map { it.copy(startSec = it.startSec + DAY, endSec = it.endSec + DAY) } ?: emptyList())
    }
    // (Snapping and tapping look across the days drawn: an event on the previous day is a negative second, which the
    // controller turns into a trip to that day.)
    val eventsNow by rememberUpdatedState(allEvents)
    val scope = rememberCoroutineScope()
    val touchSlop = LocalViewConfiguration.current.touchSlop
    val snapPx = with(LocalDensity.current) { 14.dp.toPx() }
    val spanNow by rememberUpdatedState(span)
    // From the start of the day before to now (today), or to the end of the day after.
    val maxSec by rememberUpdatedState(if (nowSec != null) nowSec.toFloat().coerceIn(0f, DAY.toFloat()) else if (hasNext) 2f * DAY else DAY.toFloat())
    val seek by rememberUpdatedState(onSeek)
    val now by rememberUpdatedState(nowSec)
    val pending by rememberUpdatedState(pendingFrom)
    val toLive by rememberUpdatedState(onLive)

    var center by remember { mutableFloatStateOf((playheadSec ?: nowSec ?: DAY / 2).toFloat()) }
    var touching by remember { mutableStateOf(false) } // a finger is down or the timeline is still moving
    var target by remember { mutableStateOf<Int?>(null) } // seek sent, picture not there yet
    var targetAt by remember { mutableLongStateOf(0L) }
    var widthPx by remember { mutableFloatStateOf(1f) }
    var motion by remember { mutableStateOf<Job?>(null) }
    var gestures by remember { mutableIntStateOf(0) }

    fun clamp(v: Float) = v.coerceIn(-DAY.toFloat(), maxSec)

    // Scrolled into the next or previous day and it became the day shown: the same moment, in its seconds.
    var shownDay by remember { mutableLongStateOf(dayKey) }
    LaunchedEffect(dayKey) {
        if (dayKey == shownDay) return@LaunchedEffect
        val d = ((shownDay - dayKey) * DAY).toInt()
        shownDay = dayKey
        // A fling or glide still running is heading for a place in the old day's seconds: stop it, and land on where
        // it was going (in the new day's), else it would drag the view back a day (and the next seek a day further).
        val gliding = motion?.isActive == true
        motion?.cancel()
        center += d
        target = target?.let { it + d }
        if (gliding) target?.let { center = it.toFloat() }
        // Arrows / "latest day" jumps (no seek pending): keep the view on the day now shown.
        if (target == null && !touching) center = center.coerceIn(0f, maxOf(1f, maxSec))
    }

    // Now to the fraction of a second, every frame, when zoomed in far enough for a whole-second step to show (the
    // clock it's given ticks once a second): the live edge glides, and while live the timeline glides under it.
    var nowF by remember { mutableFloatStateOf((nowSec ?: 0).toFloat()) }
    var nowTickAt by remember { mutableLongStateOf(0L) }
    LaunchedEffect(nowSec) {
        nowTickAt = android.os.SystemClock.uptimeMillis()
        nowF = nowSec?.toFloat() ?: 0f
    }
    var riding by remember { mutableStateOf(false) } // live and resting on the edge: follow it frame by frame
    // (Only while the live edge is in view: otherwise nothing that moves each frame is on screen.)
    val edgeInView by remember(nowSec != null) { derivedStateOf { now?.let { abs(it - center) < spanNow * 0.6f } == true } }
    val smooth = nowSec != null && widthPx / span > 0.25f && (live || edgeInView)
    LaunchedEffect(smooth) {
        if (!smooth) return@LaunchedEffect
        while (true) {
            withFrameMillis {
                val n = now ?: return@withFrameMillis
                val f = n + ((android.os.SystemClock.uptimeMillis() - nowTickAt) / 1000f).coerceIn(0f, 1f)
                nowF = f
                if (riding && !touching) center = f
            }
        }
    }

    var sentSec by remember { mutableStateOf<Int?>(null) } // the last seek sent during this gesture

    /**
     * Ask for `sec` (once per distinct second), and hold the timeline there until the picture arrives. Returns the
     * second asked for (an event's start, when snapping to events), or null when it went live instead.
     */
    fun send(sec: Float): Int? {
        val n = now
        val goLive = toLive
        if (n != null && goLive != null) {
            // Within a finger's width of the live edge, or in the stretch not saved yet: live.
            val edge = n - snapPx / widthPx * spanNow
            if (sec >= min(edge, (pending ?: n).toFloat())) {
                target = null
                if (sentSec == SENT_LIVE) return null
                sentSec = SENT_LIVE
                goLive(sec < edge)
                return null
            }
        }
        // Seconds of the day shown; below 0 is the day before, past a day the day after (the controller switches day).
        var s = kotlin.math.floor(sec).toInt().coerceIn(-DAY, 2 * DAY - 1)
        if (snapNow) {
            // Clips: the event under it (within a finger's width), else the next one after it.
            val tol = snapPx / widthPx * spanNow
            val e = eventsNow.firstOrNull { s >= it.startSec - tol && s <= it.endSec + tol } ?: eventsNow.firstOrNull { it.startSec > s }
            if (e != null) s = e.startSec
        }
        target = s
        targetAt = System.currentTimeMillis()
        if (sentSec?.let { abs(it - s) <= 1 } == true) return s
        sentSec = s
        seek(s)
        return s
    }

    /** Glide onto where a snap landed, then let the timeline follow the picture again. */
    fun glideTo(to: Float, gesture: Int) {
        motion = scope.launch {
            animate(center, to, animationSpec = tween(280)) { v, _ -> center = v }
        }.also { j -> j.invokeOnCompletion { if (gesture == gestures) touching = false } }
    }

    fun settle() {
        val s = send(center)
        if (snapNow && s != null && abs(s - center) > 0.5f) glideTo(s.toFloat(), gestures) else touching = false
    }

    // Follow the picture, unless the user is moving the timeline or a seek hasn't landed yet.
    LaunchedEffect(playheadSec, touching, live) {
        val p = playheadSec ?: return@LaunchedEffect
        if (touching) return@LaunchedEffect
        if (!live) riding = false
        if (live) {
            // Ride the live edge; coming back to it from the past, glide there.
            target = null
            val to = p.toFloat()
            val d = abs(to - center)
            if (smooth && d <= 10f) { riding = true; return@LaunchedEffect } // the frame loop follows it
            riding = false
            when {
                d <= 10f -> animate(center, to, animationSpec = tween(260, easing = LinearEasing)) { v, _ -> center = v }
                d < spanNow -> animate(center, to, animationSpec = tween(360)) { v, _ -> center = v }
                else -> center = to
            }
            return@LaunchedEffect
        }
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
                if (!scrubNow) {
                    // Clips only: nothing to scrub through. A tap on an event plays it; a pinch zooms.
                    var pinchedOnly = false
                    var travel = 0f
                    do {
                        val ev = awaitPointerEvent()
                        val pressed = ev.changes.filter { it.pressed }
                        if (pressed.isEmpty()) break
                        if (pressed.size >= 2) {
                            pinchedOnly = true
                            val z = ev.calculateZoom()
                            if (z != 1f) onSpan((spanNow / z).coerceIn(MIN_SPAN, DAY.toFloat()))
                            ev.changes.forEach { it.consume() }
                        } else {
                            val c = pressed[0]
                            travel += abs(c.position.x - c.previousPosition.x) + abs(c.position.y - c.previousPosition.y)
                        }
                    } while (true)
                    if (!pinchedOnly && travel <= touchSlop) {
                        val sec = center + (down.position.x - widthPx / 2) / widthPx * spanNow
                        val tol = snapPx / widthPx * spanNow
                        eventsNow.filter { sec >= it.startSec - tol && sec <= it.endSec + tol }
                            .minByOrNull { abs((it.startSec + it.endSec) / 2f - sec) }
                            ?.let { seek(it.startSec) }
                    }
                    return@awaitEachGesture
                }
                motion?.cancel()
                val gesture = ++gestures
                touching = true
                riding = false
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
                        if (abs(v) > spanNow * 0.15f && snapNow) {
                            // Clips: a fling goes to the clip where it would have stopped (or the next one).
                            val decay = FloatExponentialDecaySpec(frictionMultiplier = 2.2f)
                            val to = clamp(decay.getTargetValue(center, v))
                            val s = send(to)
                            glideTo(s?.toFloat() ?: to, gesture)
                        } else if (abs(v) > spanNow * 0.15f) {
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
                        val s = send(to) // the seek goes out now; the glide is just for the eye
                        val end = if (snapNow && s != null) s.toFloat() else to
                        motion = scope.launch {
                            animate(center, end, animationSpec = tween(220)) { v, _ -> center = v }
                        }.also { j -> j.invokeOnCompletion { if (gesture == gestures) touching = false } }
                    }
                }
            }
        },
    ) {
        widthPx = size.width
        drawTimeline(
            allRanges, allEvents, nowSec, if (smooth && nowSec != null) nowF else nowSec?.toFloat(), center, span, touching, text, compact, live, pendingFrom, onLive != null,
            endSec = if (nowSec == null && hasNext) 2 * DAY else DAY, prevLabel = prevLabel, nextLabel = if (hasNext) nextLabel else "",
        )
    }
}

private fun DrawScope.drawTimeline(
    ranges: List<Pair<Int, Int>>,
    events: List<RecordedEvent>,
    nowSec: Int?,
    /** Now with its fraction of a second (where the live edge is drawn). */
    nowF: Float?,
    center: Float,
    s: Float,
    touching: Boolean,
    text: TextMeasurer,
    compact: Boolean,
    live: Boolean,
    pendingFrom: Int?,
    liveOffered: Boolean,
    /** Where the drawn days end (seconds of this day): the end of this day, or of the next. */
    endSec: Int = DAY,
    prevLabel: String = "",
    nextLabel: String = "",
) {
    val a = center - s / 2
    val w = size.width
    fun x(sec: Float) = (sec - a) / s * w
    val bandTop = (if (compact) 19 else 26).dp.toPx()
    val bandH = size.height - bandTop - (if (compact) 4 else 6).dp.toPx()
    // The days drawn: the one before (scrolled to), this one, and (a past day) the one after.
    val dayX0 = max(0f, x(-DAY.toFloat()))
    val dayX1 = min(w, x(endSec.toFloat()))
    val thisEndX = min(w, x(DAY.toFloat()))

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
        val xn = max(0f, x(nowF ?: nowSec.toFloat()))
        val xe = thisEndX
        if (xn < xe) clipRect(xn, bandTop, xe, bandTop + bandH) {
            val step = 7.dp.toPx()
            var gx = xn - bandH
            while (gx < xe) {
                drawLine(Color(0x22FFFFFF), Offset(gx, bandTop + bandH), Offset(gx + bandH, bandTop), 1.dp.toPx())
                gx += step
            }
        }
    }
    // Not saved yet (today, from the end of the 24/7 footage to now): soft accent stripes, labelled where there's
    // room. At least a few dp wide, so it reads as a stretch even zoomed right out.
    if (nowSec != null && pendingFrom != null && pendingFrom < nowSec) {
        val xn = x(nowF ?: nowSec.toFloat())
        val xp = min(x(pendingFrom.toFloat()), xn - 8.dp.toPx())
        val x0 = max(0f, xp)
        val x1 = min(w, xn)
        if (x1 > x0) {
            drawRect(C.accent.copy(alpha = 0.10f), Offset(x0, bandTop), Size(x1 - x0, bandH))
            clipRect(x0, bandTop, x1, bandTop + bandH) {
                val step = 6.dp.toPx()
                var gx = xp - bandH
                while (gx < x1) {
                    drawLine(C.accent.copy(alpha = 0.42f), Offset(gx, bandTop + bandH), Offset(gx + bandH, bandTop), 1.5.dp.toPx())
                    gx += step
                }
                val style = TextStyle(color = Color(0xE6FFFFFF), fontSize = if (compact) 9.5.sp else 10.5.sp, fontWeight = FontWeight.Medium)
                val pad = 8.dp.toPx()
                val label = listOf(pendingMessage(nowSec - pendingFrom), "Still being saved").map { text.measure(it, style) }
                    .firstOrNull { it.size.width + pad * 2 <= xn - xp }
                if (label != null) {
                    val lx = ((xp + xn) / 2 - label.size.width / 2f).coerceIn(x0 + pad / 2, max(x0 + pad / 2, x1 - label.size.width - pad / 2))
                    val ly = bandTop + (bandH - label.size.height) / 2
                    drawRoundRect(Color(0xB3101318), Offset(lx - 4.dp.toPx(), ly - 1.dp.toPx()), Size(label.size.width + 8.dp.toPx(), label.size.height + 2.dp.toPx()), CornerRadius(4.dp.toPx()))
                    drawText(label, topLeft = Offset(lx, ly))
                }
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
    val lo = max(-DAY.toFloat(), a)
    val hi = min(endSec.toFloat(), a + s)
    if (minor != null) {
        var m = kotlin.math.floor(lo / minor).toInt() * minor
        while (m <= hi) {
            if (Math.floorMod(m, major) != 0) {
                val mx = x(m.toFloat())
                val half = Math.floorMod(m, minor * 5) == 0 && minor * 5 < major
                drawLine(Color(if (half) 0x40FFFFFF else 0x24FFFFFF), Offset(mx, bandTop - (if (half) 3 else 2).dp.toPx()), Offset(mx, bandTop + bandH * (if (half) 0.28f else 0.16f)), 1.dp.toPx())
            }
            m += minor
        }
    }
    var t = kotlin.math.floor(lo / major).toInt() * major
    val style = TextStyle(color = C.muted, fontSize = if (compact) 9.5.sp else 10.5.sp)
    while (t <= hi) {
        val tx = x(t.toFloat())
        if (tx >= 0) {
            drawLine(Color(0x55FFFFFF), Offset(tx, bandTop - 5.dp.toPx()), Offset(tx, bandTop + bandH * 0.4f), 1.dp.toPx())
            val tt = Math.floorMod(t, DAY)
            val label = when {
                major < 60 -> clock12(tt, seconds = true)
                major < 3600 -> clock12(tt)
                else -> clock12(tt).replace(":00 ", " ")
            }
            val layout = text.measure(label, style)
            drawText(layout, topLeft = Offset(tx - layout.size.width / 2f, (if (compact) 2 else 4).dp.toPx()))
        }
        t += major
    }
    // Midnight between days: a divider, and the next day's name just after it (the earlier one's just before).
    for ((mid, before, after) in listOf(Triple(0, prevLabel, ""), Triple(DAY, "", nextLabel))) {
        val mx = x(mid.toFloat())
        if (mx < -80f || mx > w + 80f || (mid == DAY && endSec == DAY)) continue
        drawLine(Color(0x99FFFFFF), Offset(mx, bandTop - 2.dp.toPx()), Offset(mx, bandTop + bandH), 1.5.dp.toPx())
        val st = TextStyle(color = Color(0xE6FFFFFF), fontSize = if (compact) 9.5.sp else 10.5.sp, fontWeight = FontWeight.SemiBold)
        val pad = 5.dp.toPx()
        if (before.isNotEmpty()) {
            val l = text.measure(before, st)
            drawText(l, topLeft = Offset(mx - pad - l.size.width, bandTop + bandH - l.size.height - 3.dp.toPx()))
        }
        if (after.isNotEmpty()) {
            val l = text.measure(after, st)
            drawText(l, topLeft = Offset(mx + pad, bandTop + bandH - l.size.height - 3.dp.toPx()))
        }
    }
    // the live edge (now): a red line with a dot on top
    if (nowSec != null && liveOffered) {
        val xn = x(nowF ?: nowSec.toFloat())
        if (xn in -4f..w + 4f) {
            drawLine(LIVE_RED.copy(alpha = 0.9f), Offset(xn, bandTop), Offset(xn, bandTop + bandH), 2.dp.toPx())
            drawCircle(LIVE_RED, 3.5.dp.toPx(), Offset(xn, bandTop - 1.dp.toPx()))
        }
    }
    // the fixed playhead (red while live: it's on the live edge)
    val px = w / 2
    drawLine(if (live) LIVE_RED else Color.White, Offset(px, bandTop - 6.dp.toPx()), Offset(px, size.height), 2.dp.toPx())
    // while moving the timeline, what's under the playhead: the time, LIVE at the live edge, or that it's not saved yet
    if (touching) {
        val edge = if (nowSec != null && liveOffered) nowSec - 14.dp.toPx() / w * s else null
        val atLive = edge != null && center >= edge
        val inPending = !atLive && nowSec != null && pendingFrom != null && center >= pendingFrom
        val label = when {
            atLive -> "LIVE"
            inPending -> "Still being saved"
            else -> clock12(Math.floorMod(kotlin.math.floor(center).toInt(), DAY), seconds = s <= 1800f)
        }
        val layout = text.measure(label, TextStyle(color = if (atLive) Color.White else Color(0xFF111111), fontSize = 11.5.sp, fontWeight = if (atLive) FontWeight.Bold else FontWeight.SemiBold))
        val pad = 6.dp.toPx()
        val bw = layout.size.width + pad * 2
        val bh = layout.size.height + 4.dp.toPx()
        val bx = (px - bw / 2).coerceIn(0f, max(0f, w - bw))
        drawRoundRect(if (atLive) LIVE_RED else Color.White, Offset(bx, 0f), Size(bw, bh), CornerRadius(bh / 2))
        drawText(layout, topLeft = Offset(bx + pad, 2.dp.toPx()))
    }
}
