package dev.eufyfix.app.ui

import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.input.pointer.positionChange
import androidx.compose.ui.platform.LocalViewConfiguration
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.eufyfix.app.media.SplitRenderer
import dev.eufyfix.app.media.StreamPlayer
import kotlinx.coroutines.launch
import kotlin.math.abs
import kotlin.math.sign

/**
 * The decoded video, fitted into the space given.
 *
 * The decoder always renders into [SplitRenderer] (SurfaceTexture -> one GL pass) on a SurfaceView that fills this
 * whole area; the renderer draws the picture into a rectangle inside it. Everything visual is a parameter of that
 * draw, never a change to the view (a scaled SurfaceView went black on this phone once a gesture ended; swapping
 * views blanks the picture until the next frame):
 *  - what part of the frame: whole, one lens of a dual-lens camera ("wide" top / "ptz" bottom), zoomed + panned;
 *  - both lenses side by side when that's clearly larger in this space than stacked;
 *  - where: fitted, plus a rubber-band offset/scale while the picture is pulled past its edges, springing back.
 *
 * Pinch to zoom (up to 8x) around the fingers, drag to pan; drag past an edge (or at 1x) pulls the picture with
 * growing resistance and it bounces back on release; pinching below 1x shrinks it a little and bounces back.
 * A one-finger drag that starts in a back-gesture strip at the screen's edge is left to the system. [onTwoFinger] reports a two-finger gesture (the screen hides its chrome meanwhile).
 */
@Composable
fun VideoSurface(
    player: StreamPlayer, videoW: Int, videoH: Int, lens: String, modifier: Modifier = Modifier,
    /** A tap (where, and the view's width). */
    onTap: (androidx.compose.ui.geometry.Offset, Float) -> Unit = { _, _ -> }, onTwoFinger: (Boolean) -> Unit = {},
    /** A double-tap (where, and the view's width); null: no double-tap, so a tap isn't held back waiting for one. */
    onDoubleTap: ((androidx.compose.ui.geometry.Offset, Float) -> Unit)? = null,
    /** Filled with the wide lens's rectangle on screen (this view's pixels), or null when it isn't shown. */
    wideRect: androidx.compose.runtime.MutableState<androidx.compose.ui.geometry.Rect?>? = null,
    onLongPress: (androidx.compose.ui.geometry.Offset) -> Unit = {},
    /** Filled with where the picture sits on screen, fitted and unzoomed (this view's pixels). */
    pictureRect: androidx.compose.runtime.MutableState<androidx.compose.ui.geometry.Rect?>? = null,
    /** Press and hold (unzoomed) picks the view up and moves it (the live grid's tiles, like cards). */
    lift: Lift? = null,
    /** This view shares its player's picture with others (see [LensHub]). */
    mirror: LensMirror? = null,
) {
    // A stacked dual-lens frame is cropped by the lens chosen (picture-in-picture: both there); any other frame is
    // shown whole (a one-lens or picture-in-picture stream: the camera already sent what was chosen). See LensView.
    val dual = LensView.stacked(videoW, videoH)
    val wholeLens = lens
    @Suppress("NAME_SHADOWING") val lens = LensView.cropLens(lens)
    val shownH = if (dual && lens != "both") videoH / 2f else videoH.toFloat()
    val stackedAspect = if (videoW > 0 && videoH > 0) videoW / shownH else 16f / 9f

    // Zoom state (the settled view) and the rubber band on top of it (visual only, springs back to 0 / 1).
    var zoom by remember { mutableFloatStateOf(1f) }
    var tx by remember { mutableFloatStateOf(0f) }
    var ty by remember { mutableFloatStateOf(0f) }
    val bandX = remember { Animatable(0f) }
    val bandY = remember { Animatable(0f) }
    val bandZ = remember { Animatable(1f) }
    val scope = rememberCoroutineScope()
    // Reset when the picture's shape changes, not its size: the S4 steps its resolution mid-stream (same shape), and
    // that mustn't throw away the user's zoom.
    remember(lens, if (videoW > 0 && videoH > 0) videoW * 100 / videoH else 0) { zoom = 1f; tx = 0f; ty = 0f; 0 }
    val twoFinger by rememberUpdatedState(onTwoFinger)
    val (edges, edgeMod) = rememberEdgeGuard()
    val tap by rememberUpdatedState(onTap)
    val doubleTap by rememberUpdatedState(onDoubleTap)
    val doubleTapOn = onDoubleTap != null
    val longPress by rememberUpdatedState(onLongPress)
    val lifting by rememberUpdatedState(lift)
    val slop = LocalViewConfiguration.current.touchSlop

    BoxWithConstraints(modifier.background(Color.Black)) {
        val maxW = constraints.maxWidth.toFloat()
        val maxH = (constraints.maxHeight.takeIf { constraints.hasBoundedHeight } ?: (maxW / stackedAspect).toInt()).toFloat()
        // Both lenses: stacked (as decoded) or side by side, whichever is drawn at least 20% larger here.
        val splitAspect = if (videoW > 0 && videoH > 0) 2f * videoW / (videoH / 2f) else stackedAspect
        fun fitArea(a: Float): Float { val w = minOf(maxW, maxH * a); return w * (w / a) }
        val split = dual && lens == "both" && (fitArea(splitAspect) > fitArea(stackedAspect) * 1.2f || forceSplit)
        val aspect = if (split) splitAspect else stackedAspect
        val boxW = minOf(maxW, maxH * aspect)
        val boxH = boxW / aspect
        val boxX = (maxW - boxW) / 2
        val boxY = (maxH - boxH) / 2
        if (split && (zoom != 1f || tx != 0f || ty != 0f)) { zoom = 1f; tx = 0f; ty = 0f } // no zoom side by side

        // The lens shown, as rows of the decoded frame (fractions from its top).
        val l0 = if (dual && lens == "ptz") 0.5f else 0f
        val l1 = if (dual && lens == "wide") 0.5f else 1f
        val rendererRef = remember { arrayOfNulls<SplitRenderer>(1) }
        val crop = remember { floatArrayOf(0f, 1f, 0f, 1f) }
        val rect = remember { floatArrayOf(0f, 0f, 1f, 1f) }
        val viewSize = remember { floatArrayOf(1f, 1f) }
        viewSize[0] = maxW; viewSize[1] = maxH

        // Zoomed, the picture grows past its fitted box into the whole view (like a photo viewer): (tx, ty) is its
        // top-left in the view. Along a side where it's still smaller than the view it stays centred; where it's
        // larger, it can't leave a gap at either edge.
        fun clampX(v: Float): Float { val w = boxW * zoom; return if (w <= maxW) (maxW - w) / 2 else v.coerceIn(maxW - w, 0f) }
        fun clampY(v: Float): Float { val h = boxH * zoom; return if (h <= maxH) (maxH - h) / 2 else v.coerceIn(maxH - h, 0f) }

        // Where it's drawn: that rectangle, scaled about its centre and offset by the rubber band...
        val bz = bandZ.value
        val pw0 = boxW * zoom
        val ph0 = boxH * zoom
        val pw = pw0 * bz
        val ph = ph0 * bz
        val px = clampX(tx) + (pw0 - pw) / 2 + bandX.value
        val py = clampY(ty) + (ph0 - ph) / 2 + bandY.value
        if (split) {
            rect[0] = px; rect[1] = py; rect[2] = pw; rect[3] = ph
        } else {
            // ...cut to the part inside the view, and the matching part of the frame (texture space, t=1 at the top).
            val vx0 = maxOf(px, 0f); val vx1 = minOf(px + pw, maxW)
            val vy0 = maxOf(py, 0f); val vy1 = minOf(py + ph, maxH)
            if (vx1 - vx0 >= 1f && vy1 - vy0 >= 1f) {
                val a0 = (vy0 - py) / ph
                val a1 = (vy1 - py) / ph
                crop[0] = (vx0 - px) / pw; crop[1] = (vx1 - px) / pw
                crop[2] = 1f - (l0 + a1 * (l1 - l0)); crop[3] = 1f - (l0 + a0 * (l1 - l0))
                rect[0] = vx0; rect[1] = vy0; rect[2] = vx1 - vx0; rect[3] = vy1 - vy0
            }
        }
        if (pictureRect != null) {
            // The fitted picture, unzoomed: what's laid out around it (the pan-and-tilt pad) stays put on screen
            // while the picture is zoomed and panned under it.
            val pr = androidx.compose.ui.geometry.Rect(boxX, boxY, boxX + boxW, boxY + boxH)
            androidx.compose.runtime.SideEffect { if (pictureRect.value != pr) pictureRect.value = pr }
        }
        if (wideRect != null) {
            val wr = when {
                // One lens / picture-in-picture: the whole picture, if the wide lens is the one (or the main one) sent.
                !dual -> if (LensView.wideVisible(wholeLens, videoW, videoH)) androidx.compose.ui.geometry.Rect(px, py, px + pw, py + ph) else null
                lens == "ptz" -> null
                split -> androidx.compose.ui.geometry.Rect(px, py, px + pw / 2, py + ph) // wide on the left
                lens == "both" -> androidx.compose.ui.geometry.Rect(px, py, px + pw, py + ph / 2) // wide on top
                else -> androidx.compose.ui.geometry.Rect(px, py, px + pw, py + ph)
            }
            androidx.compose.runtime.SideEffect { if (wideRect.value != wr) wideRect.value = wr }
        }
        rendererRef[0]?.let { r ->
            if (!split) r.setCrop(crop[0], crop[1], crop[2], crop[3])
            r.setTarget(rect[0], rect[1], rect[2], rect[3], viewSize[0], viewSize[1])
        }
        mirror?.let { m -> m.hub.view(m.key ?: LensHub.OWN, floatArrayOf(crop[0], crop[1], crop[2], crop[3], rect[0], rect[1], rect[2], rect[3], viewSize[0], viewSize[1], if (split) 1f else 0f)) }
        // Resistance: the pull grows ever slower towards `limit` (like iOS overscroll).
        fun rubber(d: Float, limit: Float) = sign(d) * limit * (1f - 1f / (abs(d) / limit * 0.55f + 1f))

        Box(
            Modifier
                .fillMaxSize()
                .then(edgeMod)
                // No double-tap zoom (it delayed every tap and zoomed by accident); a double-tap only where the
                // player asks for one (skipping 10 s in playback).
                .pointerInput(doubleTapOn) {
                    detectTapGestures(
                        onTap = { tap(it, size.width.toFloat()) },
                        onDoubleTap = if (doubleTapOn) { p -> doubleTap?.invoke(p, size.width.toFloat()) } else null,
                        onLongPress = { longPress(it) },
                    )
                }
                .pointerInput(boxW, boxH, maxW, maxH, split) {
                    awaitEachGesture {
                        val first = awaitFirstDown(requireUnconsumed = false)
                        // One finger starting in a back-gesture strip: that's the system's; don't pan with it.
                        // (A second finger makes it a pinch, which the back gesture never is.)
                        val fromEdge = edges.inEdge(first.position.x)
                        // Held still (unzoomed) for a long press: the view is picked up and follows the finger.
                        val l = lifting
                        if (l != null && !fromEdge && zoom <= 1.01f) {
                            var still = 0f
                            // null: still held when the time's up; 0 let go (a tap); 1 moved; 2+ a second finger.
                            val held: Int? = withTimeoutOrNull(viewConfiguration.longPressTimeoutMillis) {
                                var r = -1
                                while (r < 0) {
                                    val ev = awaitPointerEvent()
                                    val down = ev.changes.count { it.pressed }
                                    if (down != 1) r = down
                                    else {
                                        val p = ev.calculatePan()
                                        still += abs(p.x) + abs(p.y)
                                        if (still > slop) r = 1
                                    }
                                }
                                r
                            }
                            if (held == 0) return@awaitEachGesture
                            if (held == null && l.start(first.position)) {
                                try {
                                    do {
                                        val ev = awaitPointerEvent()
                                        if (ev.changes.any { it.pressed }) l.move(ev.calculatePan())
                                        ev.changes.forEach { it.consume() }
                                    } while (ev.changes.any { it.pressed })
                                } finally { l.end() }
                                return@awaitEachGesture
                            }
                        }
                        var overX = 0f; var overY = 0f // how far past the edges the fingers have gone (raw)
                        var rawZ = zoom
                        var moved = 0f
                        var dragging = false
                        var multiSeen = false
                        scope.launch { bandX.stop(); bandY.stop(); bandZ.stop() }
                        // finally: a gesture cut short (the picture's size changed, a fold) must still give the
                        // controls back, or they'd stay hidden as if a pinch were still going.
                        try { do {
                            val ev = awaitPointerEvent()
                            val pressed = ev.changes.count { it.pressed }
                            val multi = pressed > 1
                            if (multi && !multiSeen) { multiSeen = true; twoFinger(true) }
                            val z = ev.calculateZoom()
                            val pan = ev.calculatePan()
                            moved += abs(pan.x) + abs(pan.y)
                            if (!dragging && (multi || (moved > slop && !fromEdge))) dragging = true
                            // The lift event has no pressed pointers: its centroid is NaN, which would poison tx/ty
                            // (that was the picture going black, then grey, the moment a zoom gesture ended).
                            if (dragging && !split && pressed > 0) {
                                val c = ev.calculateCentroid(useCurrent = true)
                                rawZ *= z
                                val nz = rawZ.coerceIn(1f, 8f)
                                // Scale about the fingers from where the picture is under them (including any pull).
                                val wantX = c.x - (c.x - (clampX(tx) + overX)) * nz / zoom + pan.x
                                val wantY = c.y - (c.y - (clampY(ty) + overY)) * nz / zoom + pan.y
                                zoom = nz
                                tx = clampX(wantX); ty = clampY(wantY)
                                overX = wantX - tx; overY = wantY - ty
                                val bx = rubber(overX, boxW * 0.22f)
                                val by = rubber(overY, boxH * 0.22f)
                                val bzv = if (rawZ < 1f) 1f - rubber(1f - rawZ, 0.18f) else 1f
                                scope.launch { bandX.snapTo(bx); bandY.snapTo(by); bandZ.snapTo(bzv) }
                                ev.changes.forEach { if (it.positionChange() != androidx.compose.ui.geometry.Offset.Zero || multi) it.consume() }
                            }
                        } while (ev.changes.any { it.pressed }) } finally { if (multiSeen) twoFinger(false) }
                        // Let go: spring back to the edge (and to 1x).
                        val sp = spring<Float>(dampingRatio = 0.72f, stiffness = Spring.StiffnessMediumLow)
                        scope.launch { bandX.animateTo(0f, sp) }
                        scope.launch { bandY.animateTo(0f, sp) }
                        scope.launch { bandZ.animateTo(1f, sp) }
                    }
                },
        ) {
            // The surface's callbacks hold the player they were made with: a new player gets a new surface.
            androidx.compose.runtime.key(player, split) {
                AndroidView(
                    factory = { ctx ->
                        SurfaceView(ctx).apply {
                            holder.addCallback(object : SurfaceHolder.Callback {
                                var renderer: SplitRenderer? = null
                                override fun surfaceCreated(h: SurfaceHolder) {
                                    // Another view's renderer draws here (the same frames, this view's part of them).
                                    mirror?.key?.let { k -> mirror.hub.attach(k, h.surface); return }
                                    val r = SplitRenderer(h.surface)
                                    if (!r.ok) {
                                        // No GL: the picture straight on the view (no lens crop/zoom) beats a crash.
                                        r.release()
                                        player.setSurface(h.surface)
                                        return
                                    }
                                    renderer = r
                                    rendererRef[0] = r
                                    player.renderer = r
                                    if (!split) r.setCrop(crop[0], crop[1], crop[2], crop[3])
                                    r.setTarget(rect[0], rect[1], rect[2], rect[3], viewSize[0], viewSize[1])
                                    player.setSurface(r.input)
                                    mirror?.hub?.setRenderer(r)
                                }
                                override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, hh: Int) { renderer?.setSize(w, hh) }
                                override fun surfaceDestroyed(h: SurfaceHolder) {
                                    mirror?.key?.let { k -> mirror.hub.detach(k); return }
                                    val r = renderer ?: run { player.releaseSurface(h.surface); return }
                                    mirror?.hub?.dropRenderer(r)
                                    renderer = null
                                    if (rendererRef[0] === r) rendererRef[0] = null
                                    if (player.renderer === r) player.renderer = null
                                    player.releaseSurface(r.input) { r.release() }
                                }
                            })
                        }
                    },
                    modifier = Modifier.fillMaxSize(),
                )
            }
        }
        if (zoom > 1.01f) {
            androidx.compose.material3.Text(
                String.format(java.util.Locale.US, "%.1f×", zoom),
                color = Color.White,
                fontSize = androidx.compose.ui.unit.TextUnit(12f, androidx.compose.ui.unit.TextUnitType.Sp),
                modifier = Modifier.align(Alignment.CenterEnd).background(Color(0x99000000)).padding(6.dp),
            )
        }
    }
}

/** Testing aid: `adb shell setprop debug.eufyfix.split 1` shows both lenses side by side wherever possible. */
private val forceSplit: Boolean by lazy {
    try {
        Class.forName("android.os.SystemProperties").getMethod("get", String::class.java).invoke(null, "debug.eufyfix.split") == "1"
    } catch (_: Exception) { false }
}

/**
 * Picking a view up with a long press: [start] when held, with where in the view (false: not now), [move] by each
 * finger step, [end] when let go.
 */
class Lift(val start: (androidx.compose.ui.geometry.Offset) -> Boolean, val move: (androidx.compose.ui.geometry.Offset) -> Unit, val end: () -> Unit)

/**
 * One player's picture in several views (the live grid shows a dual-lens camera's two lenses as two tiles from its one
 * stream, and a tile picked up or sliding to another place as a copy drawn over the video): the view that owns the decoder's output (key null)
 * lends its renderer, which also draws into the others' surfaces, each showing its own part of the frame. Views come
 * and go in any order; whatever is attached when a renderer appears is drawn by it.
 */
class LensHub {
    private var renderer: SplitRenderer? = null
    private val surfaces = HashMap<String, android.view.Surface>()
    private val views = HashMap<String, FloatArray>()
    /** A copy drawn (see [copy]): whose picture it shows (a view's key, [OWN] for the owner's), and its size (px). */
    private class Copy(val of: String, var w: Float, var h: Float)
    private val copies = HashMap<String, Copy>()

    @Synchronized fun setRenderer(r: SplitRenderer?) {
        renderer = r
        if (r != null) for ((k, s) in surfaces) {
            r.addOutput(k, s)
            val c = copies[k]
            if (c != null) pushCopy(r, k, c) else views[k]?.let { push(r, k, it) }
        }
    }

    /**
     * `r` is going: it stops drawing into the other views and copies now (their surfaces can go before it's released),
     * and is let go unless another view's renderer has already taken its place.
     */
    @Synchronized fun dropRenderer(r: SplitRenderer) {
        for (k in surfaces.keys) r.removeOutput(k)
        if (renderer === r) renderer = null
    }

    @Synchronized fun attach(key: String, s: android.view.Surface) {
        surfaces[key] = s
        renderer?.let { r -> r.addOutput(key, s); views[key]?.let { push(r, key, it) } }
    }

    @Synchronized fun detach(key: String) {
        surfaces.remove(key)
        renderer?.removeOutput(key)
    }

    /**
     * What view `key` ([OWN] for the owner) shows: crop s0, s1, t0, t1; target x, y, w, h; view w, h; 1 when both
     * lenses are side by side (see [SplitRenderer.setOutputView]).
     */
    @Synchronized fun view(key: String, v: FloatArray) {
        if (views[key]?.contentEquals(v) == true) return
        views[key] = v
        val r = renderer ?: return
        if (key != OWN) push(r, key, v)
        for ((name, c) in copies) if (c.of == key) pushCopy(r, name, c)
    }

    /**
     * Also draw view `of`'s picture (its key; null, the owner's) into `s`, as copy `name`: a tile picked up or sliding
     * to another place, drawn over the others (its own video surface can't be: a moved surface view can go under
     * them, and moving the one held would disturb the finger's gesture). `w` x `h`: the copy's size (px); it shows the
     * same part of the frame as the view, fitted to its own shape.
     */
    @Synchronized fun copy(name: String, of: String?, s: android.view.Surface, w: Int, h: Int) {
        val c = Copy(of ?: OWN, w.toFloat(), h.toFloat())
        copies[name] = c
        attach(name, s)
        renderer?.let { pushCopy(it, name, c) }
    }

    /** Copy `name` has a new size. */
    @Synchronized fun resizeCopy(name: String, w: Int, h: Int) {
        val c = copies[name] ?: return
        c.w = w.toFloat(); c.h = h.toFloat()
        renderer?.let { pushCopy(it, name, c) }
    }

    /** Copy `name` is done with (before its surface goes). */
    @Synchronized fun uncopy(name: String) {
        copies.remove(name)
        detach(name)
    }

    /** A copy: its view's part of the frame, fitted (letterboxed) into its own size. */
    private fun pushCopy(r: SplitRenderer, name: String, c: Copy) {
        val v = views[c.of] ?: return
        if (c.w <= 0f || c.h <= 0f || v[6] <= 0f || v[7] <= 0f) return
        val a = v[6] / v[7]
        val pw = minOf(c.w, c.h * a)
        val ph = pw / a
        push(r, name, floatArrayOf(v[0], v[1], v[2], v[3], (c.w - pw) / 2, (c.h - ph) / 2, pw, ph, c.w, c.h, v.getOrElse(10) { 0f }))
    }

    private fun push(r: SplitRenderer, k: String, v: FloatArray) =
        r.setOutputView(k, if (v.getOrNull(10) == 1f) null else v.copyOfRange(0, 4), v[4], v[5], v[6], v[7], v[8], v[9])

    companion object {
        /** The owner's own view, in [view] (it isn't an extra output). */
        const val OWN = ""
    }
}

/**
 * A live copy of view `of`'s picture (its [LensMirror] key) from `hub`, as copy `name` (see [LensHub.copy]): a
 * TextureView, drawn in the window like the rest of the UI, so it can be moved over other video. It's see-through
 * until a frame is drawn into it (what's under it shows meanwhile); [onShown] then says so, once.
 */
@Composable
fun VideoCopy(hub: LensHub, name: String, of: String?, modifier: Modifier = Modifier, onShown: () -> Unit = {}) {
    val shown by rememberUpdatedState(onShown)
    AndroidView(
        factory = { ctx ->
            android.view.TextureView(ctx).apply {
                isOpaque = false
                surfaceTextureListener = object : android.view.TextureView.SurfaceTextureListener {
                    var surface: android.view.Surface? = null
                    var told = false
                    override fun onSurfaceTextureAvailable(st: android.graphics.SurfaceTexture, w: Int, h: Int) {
                        val s = android.view.Surface(st)
                        surface = s
                        hub.copy(name, of, s, w, h)
                    }
                    override fun onSurfaceTextureSizeChanged(st: android.graphics.SurfaceTexture, w: Int, h: Int) { hub.resizeCopy(name, w, h) }
                    override fun onSurfaceTextureDestroyed(st: android.graphics.SurfaceTexture): Boolean {
                        hub.uncopy(name)
                        surface?.release()
                        surface = null
                        return true
                    }
                    override fun onSurfaceTextureUpdated(st: android.graphics.SurfaceTexture) {
                        if (!told) { told = true; shown() }
                    }
                }
            }
        },
        modifier = modifier,
    )
}

/** A view's part in a [LensHub]: `key` null for the view whose surface the decoder renders to. */
class LensMirror(val hub: LensHub, val key: String?)
