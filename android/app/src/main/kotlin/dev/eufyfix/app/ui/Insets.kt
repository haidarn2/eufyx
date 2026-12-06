package dev.eufyfix.app.ui

import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.padding
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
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
