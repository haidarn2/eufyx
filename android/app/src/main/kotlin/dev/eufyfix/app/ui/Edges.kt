package dev.eufyfix.app.ui

import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.systemGestures
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInWindow
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.platform.LocalWindowInfo

/**
 * The strips at the left and right of the window where the system's back gesture starts (as wide as the system
 * says: `WindowInsets.systemGestures`; zero with 3-button navigation). A one-finger drag that starts there belongs
 * to the back gesture: content shouldn't move with it (the system only takes the touch over once it's sure, so
 * anything that reacts at once visibly fights it). Photo viewers and maps do the same.
 */
class EdgeGuard {
    internal var originX = 0f
    internal var left = 0f
    internal var right = 0f
    internal var windowW = 0f

    /** Whether `localX` (in the guarded element) is inside a back-gesture strip. */
    fun inEdge(localX: Float): Boolean {
        val x = originX + localX
        return x < left || (windowW > 0f && x > windowW - right)
    }
}

/** An [EdgeGuard] for one element; apply the returned modifier to that element. */
@Composable
fun rememberEdgeGuard(): Pair<EdgeGuard, Modifier> {
    val g = remember { EdgeGuard() }
    val density = LocalDensity.current
    val dir = LocalLayoutDirection.current
    val insets = WindowInsets.systemGestures
    g.left = insets.getLeft(density, dir).toFloat()
    g.right = insets.getRight(density, dir).toFloat()
    g.windowW = LocalWindowInfo.current.containerSize.width.toFloat()
    val mod = remember(g) { Modifier.onGloballyPositioned { g.originX = it.positionInWindow().x } }
    return g to mod
}
