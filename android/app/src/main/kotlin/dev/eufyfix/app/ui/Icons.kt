package dev.eufyfix.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.dp

/** The web app's 24×24 line icons (stroked; `filled` paths are filled). Built once, cached. */
object Ic {
    private fun icon(name: String, vararg paths: String, filled: Set<Int> = emptySet(), stroke: Float = 2f): ImageVector {
        val b = ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        paths.forEachIndexed { i, d ->
            val nodes = PathParser().parsePathString(d).toNodes()
            if (i in filled) b.addPath(nodes, fill = SolidColor(Color.Black))
            else b.addPath(nodes, stroke = SolidColor(Color.Black), strokeLineWidth = stroke, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round)
        }
        return b.build()
    }

    val check by lazy { icon("check", "M5 12.5l4.5 4.5L19 7.5") }
    val close by lazy { icon("close", "M6 6l12 12M18 6L6 18") }
    val back by lazy { icon("back", "M15 5l-7 7 7 7") }
    val live by lazy {
        icon("live", "M12 9.4a2.6 2.6 0 1 0 0 5.2a2.6 2.6 0 1 0 0 -5.2z", "M8.2 8.2a5.4 5.4 0 0 0 0 7.6M15.8 8.2a5.4 5.4 0 0 1 0 7.6M5.3 5.3a9.5 9.5 0 0 0 0 13.4M18.7 5.3a9.5 9.5 0 0 1 0 13.4", filled = setOf(0))
    }
    /** The history arrow without the clock hands (a skip button puts its seconds inside). */
    /** A joystick: base, stick, ball (the pan-and-tilt pad's button). */
    val joystick by lazy {
        icon(
            "joystick",
            "M6 19h12a1.5 1.5 0 0 0 1.5-1.5v-.5a2 2 0 0 0-2-2h-11a2 2 0 0 0-2 2v.5A1.5 1.5 0 0 0 6 19z",
            "M12 15V9.5",
            "M12 4a2.75 2.75 0 1 0 0 5.5a2.75 2.75 0 1 0 0-5.5z",
        )
    }
    val replay by lazy { icon("replay", "M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8") }
    val history by lazy { icon("history", "M3.5 12a8.5 8.5 0 1 0 2.5-6", "M3.5 4.5v4.5H8", "M12 7.5V12l3 2") }
    val refresh by lazy { icon("refresh", "M20 12a8 8 0 1 1-2.4-5.7", "M20 4.5v4.5h-4.5") }
    val camera by lazy { icon("camera", "M4 8.5A1.5 1.5 0 0 1 5.5 7h2.2L9.2 5h5.6l1.5 2h2.2A1.5 1.5 0 0 1 20 8.5v9a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 4 17.5z", "M12 9.6a3.4 3.4 0 1 0 0 6.8a3.4 3.4 0 1 0 0 -6.8z") }
    val sound by lazy { icon("sound", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M15.5 9a4 4 0 0 1 0 6M18 6.5a7.5 7.5 0 0 1 0 11", filled = setOf(0)) }
    val mute by lazy { icon("mute", "M4 9.5h3.5L12 5.5v13l-4.5-4H4z", "M16 9.5l5 5M21 9.5l-5 5", filled = setOf(0)) }
    val up by lazy { icon("up", "M6 14.5l6-6 6 6") }
    val down by lazy { icon("down", "M6 9.5l6 6 6-6") }
    val left by lazy { icon("left", "M14.5 6l-6 6 6 6") }
    val right by lazy { icon("right", "M9.5 6l6 6-6 6") }
    val home by lazy { icon("home", "M4 11l8-7 8 7", "M6.5 9.5V20h4v-5h3v5h4V9.5") }
    val minus by lazy { icon("minus", "M5 12h14") }
    val plus by lazy { icon("plus", "M12 5v14M5 12h14") }
    val expand by lazy { icon("expand", "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5") }
    val collapse by lazy { icon("collapse", "M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5") }
    val moon by lazy { icon("moon", "M20 14.5A8 8 0 0 1 9.5 4a8 8 0 1 0 10.5 10.5z") }
    val settings by lazy { icon("settings", "M12 9a3 3 0 1 0 0 6a3 3 0 1 0 0 -6z", "M19.4 15a1.7 1.7 0 0 0 .3 1.8l.1.1a2 2 0 1 1-2.8 2.8l-.1-.1a1.7 1.7 0 0 0-1.8-.3 1.7 1.7 0 0 0-1 1.5V21a2 2 0 1 1-4 0v-.1a1.7 1.7 0 0 0-1.1-1.5 1.7 1.7 0 0 0-1.8.3l-.1.1a2 2 0 1 1-2.8-2.8l.1-.1a1.7 1.7 0 0 0 .3-1.8 1.7 1.7 0 0 0-1.5-1H3a2 2 0 1 1 0-4h.1a1.7 1.7 0 0 0 1.5-1.1 1.7 1.7 0 0 0-.3-1.8l-.1-.1a2 2 0 1 1 2.8-2.8l.1.1a1.7 1.7 0 0 0 1.8.3H9a1.7 1.7 0 0 0 1-1.5V3a2 2 0 1 1 4 0v.1a1.7 1.7 0 0 0 1 1.5 1.7 1.7 0 0 0 1.8-.3l.1-.1a2 2 0 1 1 2.8 2.8l-.1.1a1.7 1.7 0 0 0-.3 1.8V9a1.7 1.7 0 0 0 1.5 1H21a2 2 0 1 1 0 4h-.1a1.7 1.7 0 0 0-1.5 1z", stroke = 1.8f) }
    val play by lazy { icon("play", "M8 5.5v13a1 1 0 0 0 1.5.86l10.4-6.5a1 1 0 0 0 0-1.72L9.5 4.64A1 1 0 0 0 8 5.5z", filled = setOf(0)) }
    /** Previous / next clip: a bar and a filled triangle. */
    val prevClip by lazy { icon("prevClip", "M6.5 5.5v13", "M18 6.3v11.4a.8.8 0 0 1-1.2.7L9.6 12.7a.8.8 0 0 1 0-1.4l7.2-5.7a.8.8 0 0 1 1.2.7z", filled = setOf(1)) }
    val nextClip by lazy { icon("nextClip", "M17.5 5.5v13", "M6 6.3v11.4a.8.8 0 0 0 1.2.7l7.2-5.7a.8.8 0 0 0 0-1.4L7.2 5.6A.8.8 0 0 0 6 6.3z", filled = setOf(1)) }
    val fastForward by lazy { icon("fastForward", "M3.5 6.6v10.8a.7.7 0 0 0 1.1.6L12 12.6a.7.7 0 0 0 0-1.2L4.6 6A.7.7 0 0 0 3.5 6.6z", "M12 6.6v10.8a.7.7 0 0 0 1.1.6l7.4-5.4a.7.7 0 0 0 0-1.2L13.1 6a.7.7 0 0 0-1.1.6z", filled = setOf(0, 1)) }
    val pause by lazy { icon("pause", "M6.5 5h4v14h-4zM13.5 5h4v14h-4z", filled = setOf(0)) }
    val calendar by lazy { icon("calendar", "M6.5 5.5h11A2.5 2.5 0 0 1 20 8v9.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17.5V8a2.5 2.5 0 0 1 2.5-2.5z", "M4 10h16M8.5 3.5v4M15.5 3.5v4") }
    val lock by lazy { icon("lock", "M7.5 10.5h9A2.5 2.5 0 0 1 19 13v5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18v-5a2.5 2.5 0 0 1 2.5-2.5z", "M8 10.5V8a4 4 0 0 1 8 0v2.5M12 14.5v2") }
    val base by lazy { icon("base", "M6.5 12h11a2.5 2.5 0 0 1 2.5 2.5v2.5a2.5 2.5 0 0 1-2.5 2.5h-11A2.5 2.5 0 0 1 4 17v-2.5A2.5 2.5 0 0 1 6.5 12z", "M8 15.8h.01M12 15.8h.01M8.5 8.5a5 5 0 0 1 7 0M6 6a8.5 8.5 0 0 1 12 0") }
    val plug by lazy { icon("plug", "M9 3v5M15 3v5M6.5 8h11v3.5a5.5 5.5 0 0 1-11 0zM12 17v4") }
    val person by lazy { icon("person", "M12 3.8a3.2 3.2 0 1 0 0 6.4a3.2 3.2 0 1 0 0 -6.4z", "M5.5 20a6.5 6.5 0 0 1 13 0") }
    val vehicle by lazy { icon("vehicle", "M5 16.8H3.5v-3.4c0-.8.5-1.5 1.3-1.7l2-.6 2.4-3.4c.4-.5 1-.8 1.6-.8h4.6c.6 0 1.2.3 1.6.8l2.7 3.4 1.5.4c.8.2 1.3.9 1.3 1.7v3.6H19M9 16.8h6M9 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M19 16.8a2 2 0 1 1-4 0a2 2 0 1 1 4 0M8.4 11.2h10.4M13.2 7.3v3.9") }
    val pet by lazy { icon("pet", "M5 9.5L6 3.8l4.2 3.1a8 8 0 0 1 3.6 0L18 3.8l1 5.7c.7 1.1 1 2.4 1 3.7 0 4.2-3.6 6.8-8 6.8s-8-2.6-8-6.8c0-1.3.3-2.6 1-3.7zM9.2 13.2h.01M14.8 13.2h.01") }
    val motion by lazy { icon("motion", "M4.5 19.5c-.5-7.6 4.2-13.4 13-14.5.6 8.6-4.8 14-13 14.5zM4.5 19.5l8-8M16 17h4M18 20.5h2.5") }
    val wifi by lazy { icon("wifi", "M2.5 9a14 14 0 0 1 19 0", "M5.5 12.3a9.5 9.5 0 0 1 13 0", "M8.6 15.6a5 5 0 0 1 6.8 0", "M12 19.2h.01") }
    val wifiOff by lazy { icon("wifiOff", "M2.5 9a14 14 0 0 1 11.5-4.3", "M5.5 12.3a9.5 9.5 0 0 1 7-2.7", "M8.6 15.6a5 5 0 0 1 3.9-1.4", "M12 19.2h.01", "M16 13l5 5M21 13l-5 5") }
    val cell by lazy { icon("cell", "M5 19v-3", "M9.5 19v-6", "M14 19V9.5", "M18.5 19V5.5") }
    val globe by lazy { icon("globe", "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M3.5 12h17", "M12 3.5c2.4 2.3 3.6 5.1 3.6 8.5s-1.2 6.2-3.6 8.5c-2.4-2.3-3.6-5.1-3.6-8.5s1.2-6.2 3.6-8.5z") }
    val bell by lazy { icon("bell", "M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5l1.5 1.8h-14z", "M10 20.8h4") }
    val cams by lazy { icon("cams", "M3.5 7.5A1.5 1.5 0 0 1 5 6h9.5A1.5 1.5 0 0 1 16 7.5v9a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z", "M16 10.5l4.5-2.5v8l-4.5-2.5") }
    val eye by lazy { icon("eye", "M2.5 12s3.5-6.5 9.5-6.5S21.5 12 21.5 12s-3.5 6.5-9.5 6.5S2.5 12 2.5 12z", "M12 9.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0 -5.6z") }
    val eyeOff by lazy { icon("eyeOff", "M3.5 3.5l17 17", "M10.4 5.6A9.7 9.7 0 0 1 12 5.5c6 0 9.5 6.5 9.5 6.5a16.8 16.8 0 0 1-2.7 3.5", "M6.7 6.7C4 8.4 2.5 12 2.5 12s3.5 6.5 9.5 6.5c1.7 0 3.2-.5 4.5-1.2", "M10 10a2.8 2.8 0 0 0 4 4") }
    val mail by lazy { icon("mail", "M5 5.5h14A1.5 1.5 0 0 1 20.5 7v10a1.5 1.5 0 0 1-1.5 1.5H5A1.5 1.5 0 0 1 3.5 17V7A1.5 1.5 0 0 1 5 5.5z", "M4 7l8 6 8-6") }
    val search by lazy { icon("search", "M10.5 4a6.5 6.5 0 1 0 0 13a6.5 6.5 0 1 0 0 -13z", "M15.5 15.5L20 20") }
    val key by lazy { icon("key", "M7.5 8.5a3.5 3.5 0 1 0 0 7a3.5 3.5 0 1 0 0 -7z", "M11 12h9.5M17.5 12v3M20.5 12v2.5") }
    val power by lazy { icon("power", "M12 3.5v8", "M7.2 6.6a7.5 7.5 0 1 0 9.6 0", stroke = 2.4f) }
    val target by lazy { icon("target", "M12 5a7 7 0 1 0 0 14a7 7 0 1 0 0 -14z", "M12 9.8a2.2 2.2 0 1 0 0 4.4a2.2 2.2 0 1 0 0 -4.4z", "M12 2.5v3M12 18.5v3M2.5 12h3M18.5 12h3") }

    fun event(type: String) = when (type) {
        "person" -> person
        "vehicle" -> vehicle
        "pet" -> pet
        else -> motion
    }
}
