package dev.eufyfix.app.ui

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.displayCutout
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection

/** Insets a parent has already made room for (the side rail takes the start edge), so pages don't pad them again. */
val LocalConsumedInsets = staticCompositionLocalOf { WindowInsets(0, 0, 0, 0) }

/**
 * Padding for system bars / the cutout, like `windowInsetsPadding`, but read during composition.
 *
 * The activity handles rotation itself, and on a rotation the insets come in two steps: the old orientation's
 * values first, the right ones a moment later. `windowInsetsPadding` laid out the first and was never measured
 * again for the second (the page did recompose with the right values), so after landscape → portrait the home
 * screen kept a landscape-sized gap down the left and too little room at the top. Read here, the second step
 * recomposes and the padding follows.
 */
@Composable
fun Modifier.insetsPadding(insets: WindowInsets): Modifier {
    val d = LocalDensity.current
    val dir = LocalLayoutDirection.current
    val used = LocalConsumedInsets.current
    val l = (insets.getLeft(d, dir) - used.getLeft(d, dir)).coerceAtLeast(0)
    val t = (insets.getTop(d) - used.getTop(d)).coerceAtLeast(0)
    val r = (insets.getRight(d, dir) - used.getRight(d, dir)).coerceAtLeast(0)
    val b = (insets.getBottom(d) - used.getBottom(d)).coerceAtLeast(0)
    return padding(with(d) { PaddingValues.Absolute(l.toDp(), t.toDp(), r.toDp(), b.toDp()) })
}

/**
 * Keeps an element clear of the camera hole only where the hole really is (the cutout's own rectangles), rather
 * than the whole edge band `WindowInsets.displayCutout` reserves. Landscape on the cover screen puts the hole in
 * the middle of the left (or right) edge: the full-screen picture runs edge to edge, and so should the header and
 * the timeline above and below the hole; only something beside it moves over.
 */
@Composable
fun Modifier.clearOfCutout(): Modifier {
    val view = androidx.compose.ui.platform.LocalView.current
    val d = LocalDensity.current
    // Read so a rotation (new cutout) re-runs this.
    val band = WindowInsets.displayCutout
    band.getTop(d); band.getLeft(d, androidx.compose.ui.unit.LayoutDirection.Ltr)
    val padState = androidx.compose.runtime.remember { androidx.compose.runtime.mutableStateOf(listOf(0, 0, 0, 0)) }
    val pad = padState.value
    return onGloballyPositioned { c ->
        val rects = view.rootWindowInsets?.displayCutout?.boundingRects.orEmpty()
        val ww = view.rootView.width
        val wh = view.rootView.height
        val p = c.positionInWindow()
        val x0 = p.x.toInt(); val y0 = p.y.toInt(); val x1 = x0 + c.size.width; val y1 = y0 + c.size.height
        var l = 0; var t = 0; var r = 0; var b = 0
        for (rc in rects) {
            val acrossX = rc.left < x1 && rc.right > x0
            val acrossY = rc.top < y1 && rc.bottom > y0
            when {
                rc.top <= 0 && acrossX && y0 < rc.bottom -> t = maxOf(t, rc.bottom - y0)
                rc.bottom >= wh && acrossX && y1 > rc.top -> b = maxOf(b, y1 - rc.top)
                rc.left <= 0 && acrossY && x0 < rc.right -> l = maxOf(l, rc.right - x0)
                rc.right >= ww && acrossY && x1 > rc.left -> r = maxOf(r, x1 - rc.left)
            }
        }
        val next = listOf(l, t, r, b)
        if (next != padState.value) padState.value = next
    }.padding(with(d) { PaddingValues.Absolute(pad[0].toDp(), pad[1].toDp(), pad[2].toDp(), pad[3].toDp()) })
}
