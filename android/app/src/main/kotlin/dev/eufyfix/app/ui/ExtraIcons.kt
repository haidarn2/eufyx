package dev.eufyfix.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.dp

/** More 24×24 line icons in [Ic]'s style, for the snapshot / recording / grid / picture-in-picture / PTZ extras. */
object IcX {
    private fun icon(name: String, vararg paths: String, filled: Set<Int> = emptySet(), stroke: Float = 2f): ImageVector {
        val b = ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        paths.forEachIndexed { i, d ->
            val nodes = PathParser().parsePathString(d).toNodes()
            if (i in filled) b.addPath(nodes, fill = SolidColor(Color.Black))
            else b.addPath(nodes, stroke = SolidColor(Color.Black), strokeLineWidth = stroke, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round)
        }
        return b.build()
    }

    val record by lazy { icon("record", "M12 6a6 6 0 1 0 0 12a6 6 0 1 0 0 -12z", filled = setOf(0)) }
    val stop by lazy { icon("stop", "M7 7h10v10H7z", filled = setOf(0)) }
    val share by lazy { icon("share", "M12 15V4", "M8 7.5L12 3.5l4 4", "M6 11H5.5A1.5 1.5 0 0 0 4 12.5v6A1.5 1.5 0 0 0 5.5 20h13a1.5 1.5 0 0 0 1.5-1.5v-6a1.5 1.5 0 0 0-1.5-1.5H18") }
    val download by lazy { icon("download", "M12 4v11", "M8 11l4 4 4-4", "M5 19.5h14") }
    val pip by lazy { icon("pip", "M4.5 5.5h15A1.5 1.5 0 0 1 21 7v10a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 17V7a1.5 1.5 0 0 1 1.5-1.5z", "M12.5 12h5.5v4h-5.5z", filled = setOf(1)) }
    val grid by lazy { icon("grid", "M4 4h7v7H4zM13 4h7v7h-7zM4 13h7v7H4zM13 13h7v7h-7z") }
    val trash by lazy { icon("trash", "M4.5 7h15", "M9.5 7V4.5h5V7", "M6.5 7l1 13h9l1-13", "M10.5 11v5.5M13.5 11v5.5") }
    /** A hexagon with a dot: activity zones. */
    val zone by lazy { icon("zone", "M12 3.5l7.4 4.25v8.5L12 20.5l-7.4-4.25v-8.5z", "M12 10.6a1.4 1.4 0 1 0 0 2.8a1.4 1.4 0 1 0 0 -2.8z", filled = setOf(1)) }
    val sliders by lazy { icon("sliders", "M4 7h9M17 7h3M4 17h3M11 17h9", "M15 5v4M9 15v4") }
    val rotate by lazy { icon("rotate", "M20 12a8 8 0 1 1-2.4-5.7", "M20 4.5v4.5h-4.5", "M12 9.5a2.5 2.5 0 1 0 0 5a2.5 2.5 0 1 0 0 -5z") }
    val route by lazy { icon("route", "M6 18.5a2 2 0 1 0 0-4a2 2 0 1 0 0 4zM18 9.5a2 2 0 1 0 0-4a2 2 0 1 0 0 4z", "M8 16.5h7.5a2.5 2.5 0 0 0 0-5h-7a2.5 2.5 0 0 1 0-5H16") }
}
