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
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import dev.eufyfix.app.media.StreamPlayer

/**
 * The decoded video, fitted into the space given. A dual-lens camera's stacked frame can be cropped to one
 * lens ("wide" = top half, "ptz" = bottom half). Pinch to zoom up to 8x around the fingers, drag to pan,
 * double-tap to reset. Zoom and crop are view transforms on the SurfaceView: the compositor scales the
 * decoded picture, nothing is re-rendered.
 */
@Composable
fun VideoSurface(player: StreamPlayer, videoW: Int, videoH: Int, lens: String, modifier: Modifier = Modifier, onTap: () -> Unit = {}) {
    val dual = videoW > 0 && videoH > videoW * 0.9f
    val shownH = if (dual && lens != "both") videoH / 2f else videoH.toFloat()
    val aspect = if (videoW > 0 && videoH > 0) videoW / shownH else 16f / 9f

    var zoom by remember { mutableFloatStateOf(1f) }
    var tx by remember { mutableFloatStateOf(0f) }
    var ty by remember { mutableFloatStateOf(0f) }
    remember(lens, videoW, videoH) { zoom = 1f; tx = 0f; ty = 0f; 0 }

    BoxWithConstraints(modifier.background(Color.Black), contentAlignment = Alignment.Center) {
        val maxW = constraints.maxWidth.toFloat()
        val maxH = constraints.maxHeight.toFloat().takeIf { constraints.hasBoundedHeight } ?: (maxW / aspect)
        val boxW = minOf(maxW, maxH * aspect)
        val boxH = boxW / aspect
        val density = LocalDensity.current
        // The SurfaceView always shows the whole frame; a lens crop makes it twice the box height.
        val surfH = if (dual && lens != "both") boxH * 2 else boxH
        val baseY = if (dual && lens == "ptz") -boxH else 0f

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
            AndroidView(
                factory = { ctx ->
                    SurfaceView(ctx).apply {
                        holder.addCallback(object : SurfaceHolder.Callback {
                            override fun surfaceCreated(h: SurfaceHolder) = player.setSurface(h.surface)
                            override fun surfaceChanged(h: SurfaceHolder, f: Int, w: Int, hh: Int) {}
                            override fun surfaceDestroyed(h: SurfaceHolder) = player.setSurface(null)
                        })
                        pivotX = 0f
                        pivotY = 0f
                    }
                },
                update = { v ->
                    v.scaleX = zoom
                    v.scaleY = zoom
                    v.translationX = tx
                    v.translationY = baseY * zoom + ty
                },
                // Taller than the box for a lens crop: pin it to the top-left (a plain oversize would be centred).
                modifier = Modifier.wrapContentSize(Alignment.TopStart, unbounded = true).requiredSize(with(density) { boxW.toDp() }, with(density) { surfH.toDp() }),
            )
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
    DisposableEffect(player) { onDispose { player.setSurface(null) } }
}
