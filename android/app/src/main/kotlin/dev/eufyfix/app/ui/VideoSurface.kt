package dev.eufyfix.app.ui

import android.view.SurfaceHolder
import android.view.SurfaceView
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.calculateCentroid
import androidx.compose.foundation.gestures.calculatePan
import androidx.compose.foundation.gestures.calculateZoom
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.requiredSize
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.wrapContentSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.eufyfix.app.media.SplitRenderer
import dev.eufyfix.app.media.StreamPlayer

/**
 * The decoded video, fitted into the space given. A dual-lens camera's stacked frame can be cropped to one
 * lens ("wide" = top half, "ptz" = bottom half), or, showing both, laid out side by side when that draws the
 * picture clearly larger in this space (landscape, fullscreen) than stacked; that goes through [SplitRenderer].
 * Pinch to zoom up to 8x around the fingers, drag to pan, double-tap to reset. Zoom and crop are view
 * transforms on the SurfaceView: the compositor scales the decoded picture, nothing is re-rendered.
 */
@Composable
fun VideoSurface(player: StreamPlayer, videoW: Int, videoH: Int, lens: String, modifier: Modifier = Modifier, onTap: () -> Unit = {}) {
    val dual = videoW > 0 && videoH > videoW * 0.9f
    val shownH = if (dual && lens != "both") videoH / 2f else videoH.toFloat()
    val stackedAspect = if (videoW > 0 && videoH > 0) videoW / shownH else 16f / 9f

    var zoom by remember { mutableFloatStateOf(1f) }
    var tx by remember { mutableFloatStateOf(0f) }
    var ty by remember { mutableFloatStateOf(0f) }
    remember(lens, videoW, videoH) { zoom = 1f; tx = 0f; ty = 0f; 0 }

    BoxWithConstraints(modifier.background(Color.Black), contentAlignment = Alignment.Center) {
        val maxW = constraints.maxWidth.toFloat()
        val boundedH = constraints.maxHeight.toFloat().takeIf { constraints.hasBoundedHeight }
        // Both lenses: stacked (as decoded) or side by side, whichever is drawn at least 20% larger here.
        val splitAspect = if (videoW > 0 && videoH > 0) 2f * videoW / (videoH / 2f) else stackedAspect
        fun fitArea(a: Float): Float { val h = boundedH ?: (maxW / a); val w = minOf(maxW, h * a); return w * (w / a) }
        val split = dual && lens == "both" && boundedH != null && (fitArea(splitAspect) > fitArea(stackedAspect) * 1.2f || forceSplit)
        val aspect = if (split) splitAspect else stackedAspect
        val maxH = boundedH ?: (maxW / aspect)
        val boxW = minOf(maxW, maxH * aspect)
        val boxH = boxW / aspect
        val density = LocalDensity.current
        // The SurfaceView always shows the whole frame; a lens crop makes it twice the box height.
        val surfH = if (dual && lens != "both" && !split) boxH * 2 else boxH
        val baseY = if (dual && lens == "ptz") -boxH else 0f
        // The view is never scaled or swapped: a scaled SurfaceView went black on this phone's compositor once a
        // zoom gesture ended, and swapping views (direct <-> GL) blanks the picture until the next frame (forever
        // while paused). So the decoder always renders into the GL renderer, which draws the visible part of the
        // frame: whole, one lens, zoomed and panned (crop), or both lenses side by side. One GPU pass per frame.
        if (split && (zoom != 1f || tx != 0f || ty != 0f)) { zoom = 1f; tx = 0f; ty = 0f } // no zoom side by side
        val cropMode = !split
        val rendererRef = remember { arrayOfNulls<SplitRenderer>(1) }
        val cropNow = remember { floatArrayOf(0f, 1f, 0f, 1f) }
        val gl = true
        // The visible part of the frame, in texture space (t=1 at the top), for crop mode.
        if (cropMode) {
            val fullW = boxW * zoom
            val fullH = surfH * zoom
            val sx0 = (-tx) / fullW
            val vy0 = -(baseY * zoom + ty) / fullH
            val vy1 = vy0 + boxH / fullH
            cropNow[0] = sx0; cropNow[1] = sx0 + 1f / zoom; cropNow[2] = 1f - vy1; cropNow[3] = 1f - vy0
            rendererRef[0]?.setCrop(cropNow[0], cropNow[1], cropNow[2], cropNow[3])
        }

        fun clamp() {
            tx = tx.coerceIn(boxW - boxW * zoom, 0f)
            ty = ty.coerceIn(boxH - boxH * zoom, 0f)
        }

        Box(
            Modifier
                .size(with(density) { boxW.toDp() }, with(density) { boxH.toDp() })
                .clipToBounds()
                .pointerInput(boxW, boxH) {
                    detectTapGestures(
                        onTap = { onTap() },
                        onDoubleTap = { p ->
                            if (zoom > 1.01f) { zoom = 1f; tx = 0f; ty = 0f }
                            else { val nz = 2.5f; tx = p.x - (p.x - tx) * nz / zoom; ty = p.y - (p.y - ty) * nz / zoom; zoom = nz; clamp() }
                        },
                    )
                }
                .pointerInput(boxW, boxH) {
                    awaitEachGesture {
                        awaitFirstDown(requireUnconsumed = false)
                        do {
                            val ev = awaitPointerEvent()
                            val z = ev.calculateZoom()
                            val pan = ev.calculatePan()
                            val multi = ev.changes.count { it.pressed } > 1
                            if (multi || zoom > 1.01f) {
                                val c = ev.calculateCentroid(useCurrent = true)
                                val nz = (zoom * z).coerceIn(1f, 8f)
                                tx = c.x - (c.x - tx) * nz / zoom + pan.x
                                ty = c.y - (c.y - ty) * nz / zoom + pan.y
                                zoom = nz
                                if (zoom <= 1.01f) { zoom = 1f; tx = 0f; ty = 0f }
                                clamp()
                                if (z != 1f || pan.x != 0f || pan.y != 0f) ev.changes.forEach { it.consume() }
                            }
                        } while (ev.changes.any { it.pressed })
                    }
                },
            contentAlignment = Alignment.TopStart,
        ) {
            androidx.compose.runtime.key(split) { AndroidView(
                factory = { ctx ->
                    SurfaceView(ctx).apply {
                        holder.addCallback(object : SurfaceHolder.Callback {
                            var renderer: SplitRenderer? = null
                            var given: android.view.Surface? = null
                            override fun surfaceCreated(h: SurfaceHolder) {
                                val target = if (gl) SplitRenderer(h.surface).also { r ->
                                    renderer = r
                                    rendererRef[0] = r
                                    if (!split) r.setCrop(cropNow[0], cropNow[1], cropNow[2], cropNow[3])
                                }.input else h.surface
                                given = target
                                player.setSurface(target)
                            }
                            override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, hh: Int) { renderer?.setSize(w, hh) }
                            override fun surfaceDestroyed(h: SurfaceHolder) {
                                val r = renderer
                                renderer = null
                                if (rendererRef[0] === r) rendererRef[0] = null
                                given?.let { s -> player.releaseSurface(s) { r?.release() } } ?: r?.release()
                                given = null
                            }
                        })
                        pivotX = 0f
                        pivotY = 0f
                    }
                },
                update = { v ->
                    if (gl && !split) {
                        // Crop mode: the view stays box-sized; the renderer does the zoom.
                        v.scaleX = 1f; v.scaleY = 1f; v.translationX = 0f; v.translationY = 0f
                    } else {
                        v.scaleX = zoom
                        v.scaleY = zoom
                        v.translationX = tx
                        v.translationY = baseY * zoom + ty
                    }
                },
                // Taller than the box for a lens crop: pin it to the top-left (a plain oversize would be centred).
                modifier = Modifier.wrapContentSize(Alignment.TopStart, unbounded = true).requiredSize(with(density) { boxW.toDp() }, with(density) { (if (gl && !split) boxH else surfH).toDp() }),
            ) }
        }
        if (zoom > 1.01f) {
            androidx.compose.material3.Text(
                String.format(java.util.Locale.US, "%.1f×", zoom),
                color = Color.White,
                fontSize = androidx.compose.ui.unit.TextUnit(12f, androidx.compose.ui.unit.TextUnitType.Sp),
                modifier = Modifier.align(Alignment.TopEnd).background(Color(0x99000000)).padding(6.dp),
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
