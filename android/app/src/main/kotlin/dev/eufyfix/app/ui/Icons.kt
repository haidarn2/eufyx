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
    /** Four arrows, one each way (the pan-and-tilt pad's button). */
    val joystick by lazy { icon("joystick", "M12 3v18M3 12h18", "M9 6l3-3 3 3M9 18l3 3 3-3M6 9l-3 3 3 3M18 9l3 3-3 3") }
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
    val edit by lazy { icon("edit", "M4.5 19.5h3.8L18.6 9.2a1.9 1.9 0 0 0 0-2.7l-1.1-1.1a1.9 1.9 0 0 0-2.7 0L4.5 15.7z", "M13.5 7l3.5 3.5") }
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

    // The settings icon catalogue (same paths as the web and Windows apps).
    val walk by lazy { icon("walk", "M13.5 2.6a1.9 1.9 0 1 0 0 3.8a1.9 1.9 0 1 0 0-3.8z", "M12.3 8.4L10.4 14l3.1 2.6V21", "M10.4 14L8 21", "M7.2 11.6l3-3h3.2l2 3.1 2.6 1", filled = setOf(0)) }
    val walkOff by lazy { icon("walkOff", "M13.5 2.6a1.9 1.9 0 1 0 0 3.8a1.9 1.9 0 1 0 0-3.8z", "M12.3 8.4L10.4 14l3.1 2.6V21", "M10.4 14L8 21", "M7.2 11.6l3-3h3.2l2 3.1 2.6 1", "M4 4l16 16", filled = setOf(0)) }
    val bellOff by lazy { icon("bellOff", "M6.5 16.5V11a5.5 5.5 0 0 1 11 0v5.5l1.5 1.8h-14z", "M10 20.8h4", "M4 4l16 16") }
    val info by lazy { icon("info", "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0 -17z", "M12 11v5.5M12 7.8h.01") }
    val logout by lazy { icon("logout", "M10 4H6.5A2.5 2.5 0 0 0 4 6.5v11A2.5 2.5 0 0 0 6.5 20H10", "M15 16l4-4-4-4M19 12H9") }
    val stats by lazy { icon("stats", "M4 19.5h16", "M7 16v-4M11 16V8M15 16v-6M19 16V5") }
    val bookmark by lazy { icon("bookmark", "M6.5 4h11v16l-5.5-4-5.5 4z") }
    /** A floppy disk. */
    val save by lazy { icon("save", "M6 4h10.5L20 7.5V18a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2z", "M8 4v4.5h7V4", "M7.5 20v-5.5h9V20") }
    val resolution by lazy { icon("resolution", "M5 5.5h14a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2z", "M7 9.5v5M7 12h3.5M10.5 9.5v5", "M13.5 9.5v5H15a2.5 2.5 0 0 0 0-5z", stroke = 1.8f) }
    val lens by lazy { icon("lens", "M8.5 2.5h7A2.5 2.5 0 0 1 18 5v14a2.5 2.5 0 0 1-2.5 2.5h-7A2.5 2.5 0 0 1 6 19V5a2.5 2.5 0 0 1 2.5-2.5z", "M12 5.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0-5.6z", "M12 13.2a2.8 2.8 0 1 0 0 5.6a2.8 2.8 0 1 0 0-5.6z") }
    val repeat by lazy { icon("repeat", "M17 2.5l3 3-3 3", "M4 11.5V10a4.5 4.5 0 0 1 4.5-4.5H20", "M7 21.5l-3-3 3-3", "M20 12.5V14a4.5 4.5 0 0 1-4.5 4.5H4") }
    val gauge by lazy { icon("gauge", "M4.2 17.5a8.5 8.5 0 1 1 15.6 0", "M12 14l3.8-4", "M12 12.4a1.6 1.6 0 1 0 0 3.2a1.6 1.6 0 1 0 0-3.2z", filled = setOf(2)) }
    val track by lazy { icon("track", "M4 8V5.5A1.5 1.5 0 0 1 5.5 4H8M16 4h2.5A1.5 1.5 0 0 1 20 5.5V8M20 16v2.5a1.5 1.5 0 0 1-1.5 1.5H16M8 20H5.5A1.5 1.5 0 0 1 4 18.5V16", "M12 7.3a2 2 0 1 0 0 4a2 2 0 1 0 0-4z", "M8.5 16.5a3.5 3.5 0 0 1 7 0") }
    val linkage by lazy { icon("linkage", "M5.5 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z", "M18.5 9a3 3 0 1 0 0 6a3 3 0 1 0 0-6z", "M9.5 12H14M11.8 9.8l2.2 2.2-2.2 2.2") }
    val wrench by lazy { icon("wrench", "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76z") }
    val doorbell by lazy { icon("doorbell", "M9.5 2.5h5A2.5 2.5 0 0 1 17 5v14a2.5 2.5 0 0 1-2.5 2.5h-5A2.5 2.5 0 0 1 7 19V5a2.5 2.5 0 0 1 2.5-2.5z", "M12 6.8h.01", "M12 12.2a2.6 2.6 0 1 0 0 5.2a2.6 2.6 0 1 0 0-5.2z") }
    /** "package" is a Kotlin keyword, so the name is written in backticks. */
    val `package` by lazy { icon("package", "M12 3l8 4.5v9L12 21l-8-4.5v-9z", "M4 7.5l8 4.5 8-4.5", "M12 12v9", "M8 5.25l8 4.5") }
    val mic by lazy { icon("mic", "M12 3.5a3 3 0 0 0-3 3v5a3 3 0 0 0 6 0v-5a3 3 0 0 0-3-3z", "M5.5 11a6.5 6.5 0 0 0 13 0", "M12 17.5v3") }
    val face by lazy { icon("face", "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17z", "M9 10h.01M15 10h.01", "M8.5 14.5a4.5 4.5 0 0 0 7 0") }
    val timer by lazy { icon("timer", "M12 6.5a7 7 0 1 0 0 14a7 7 0 1 0 0-14z", "M10 2.5h4M12 2.5v4", "M12 13.5l2.5-2.5") }
    val hourglass by lazy { icon("hourglass", "M6.5 3.5h11M6.5 20.5h11", "M8 3.5v2.8a4 4 0 0 0 1.6 3.2L12 11.5l2.4-2a4 4 0 0 0 1.6-3.2V3.5", "M8 20.5v-2.8a4 4 0 0 1 1.6-3.2L12 12.5l2.4 2a4 4 0 0 1 1.6 3.2v2.8") }
    val clock by lazy { icon("clock", "M12 3.5a8.5 8.5 0 1 0 0 17a8.5 8.5 0 1 0 0-17z", "M12 7.5V12l3 2") }
    val bulb by lazy { icon("bulb", "M12 3a6 6 0 0 0-3.5 10.9c.6.5 1 1.2 1 2v.6h5v-.6c0-.8.4-1.5 1-2A6 6 0 0 0 12 3z", "M9.5 19h5M10.5 21.5h3") }
    val filter by lazy { icon("filter", "M4 5h16l-6.2 7.4V18l-3.6 2v-7.6z") }
    val pulse by lazy { icon("pulse", "M3 12h4l2.5-6.5 5 13 2.5-6.5h4") }
    val link by lazy { icon("link", "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71", "M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71") }
    val network by lazy { icon("network", "M9.5 3.5h5v4h-5z", "M3.5 16.5h5v4h-5zM15.5 16.5h5v4h-5z", "M12 7.5V12M6 16.5V12h12v4.5") }
    val chip by lazy { icon("chip", "M7.5 6h9A1.5 1.5 0 0 1 18 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-9A1.5 1.5 0 0 1 6 16.5v-9A1.5 1.5 0 0 1 7.5 6z", "M10 10h4v4h-4z", "M9.5 3v3M14.5 3v3M9.5 18v3M14.5 18v3M3 9.5h3M3 14.5h3M18 9.5h3M18 14.5h3") }
    val list by lazy { icon("list", "M9 6h11M9 12h11M9 18h11", "M4.5 6h.01M4.5 12h.01M4.5 18h.01") }
    val drive by lazy { icon("drive", "M3.5 13.5L6.3 5.4A1.5 1.5 0 0 1 7.7 4.5h8.6a1.5 1.5 0 0 1 1.4.9l2.8 8.1v5a1.5 1.5 0 0 1-1.5 1.5H5a1.5 1.5 0 0 1-1.5-1.5z", "M3.5 13.5h17", "M7 16.8h.01M10 16.8h.01") }
    val keyboard by lazy { icon("keyboard", "M4.5 6h15A1.5 1.5 0 0 1 21 7.5v9a1.5 1.5 0 0 1-1.5 1.5h-15A1.5 1.5 0 0 1 3 16.5v-9A1.5 1.5 0 0 1 4.5 6z", "M7 10h.01M10 10h.01M13 10h.01M16 10h.01", "M8 14h8") }
    val battery by lazy { icon("battery", "M4.5 7.5h13A1.5 1.5 0 0 1 19 9v6a1.5 1.5 0 0 1-1.5 1.5h-13A1.5 1.5 0 0 1 3 15V9a1.5 1.5 0 0 1 1.5-1.5z", "M21.5 10.5v3") }
    val bluetooth by lazy { icon("bluetooth", "M7 7l10 10-5 4.5V2.5L17 7 7 17") }
    val tag by lazy { icon("tag", "M3.5 12.1V4.5a1 1 0 0 1 1-1h7.6a1 1 0 0 1 .7.3l8 8a1 1 0 0 1 0 1.4l-7.6 7.6a1 1 0 0 1-1.4 0l-8-8a1 1 0 0 1-.3-.7z", "M8 8h.01") }
    val shield by lazy { icon("shield", "M12 3l7.5 3v5.5c0 4.5-3.2 8.2-7.5 9.5-4.3-1.3-7.5-5-7.5-9.5V6z") }
    val cloud by lazy { icon("cloud", "M7 18.5h10.5A4 4 0 0 0 18.1 10.55A6 6 0 0 0 6.6 9.1A4.75 4.75 0 0 0 7 18.5z") }
    val alert by lazy { icon("alert", "M10.3 4.2L2.8 17.5A2 2 0 0 0 4.5 20.5h15a2 2 0 0 0 1.7-3L13.7 4.2a2 2 0 0 0-3.4 0z", "M12 9.5V14M12 17.2h.01") }

    fun event(type: String) = when (type) {
        "person" -> person
        "vehicle" -> vehicle
        "pet" -> pet
        else -> motion
    }

    /** A camera setting's icon by its key (the catalogue's map; a key it doesn't know gets the gear). */
    fun settingIcon(key: String): ImageVector = when (key) {
        "motionDetection" -> walk
        "sensitivity" -> IcX.sliders
        "detectionTypes" -> eye
        "notifications" -> bell
        "notifyTypes" -> filter
        "clipLength" -> timer
        "retrigger" -> hourglass
        "endClipEarly" -> IcX.stop
        "preRecord" -> replay
        "audioRecording" -> mic
        "continuous" -> clock
        "snapshot" -> camera
        "liveResolution" -> resolution
        "statusLed" -> bulb
        else -> settings
    }

    /** The icon of one option of a flags setting ("Detect", "Notify me about"), or null. */
    fun settingOptionIcon(key: String, value: Int): ImageVector? = when (key) {
        "detectionTypes" -> when (value) { 3 -> person; 4 -> vehicle; 8 -> pet; 32768 -> motion; else -> null }
        "notifyTypes" -> when (value) { 2 -> person; 512 -> vehicle; 4 -> pet; 1 -> motion; 16 -> sound; 65536 -> face; else -> null }
        else -> null
    }

    /** A settings section (group) title's icon. */
    fun settingGroupIcon(group: String): ImageVector? = when (group) {
        "Detection" -> walk
        "Recording" -> IcX.record
        "Video" -> resolution
        "Indicators" -> bulb
        "Notifications" -> bell
        "Wi-Fi" -> wifi
        "Settings" -> settings
        else -> null
    }

    /**
     * An info row's icon by its label (one table for the camera and HomeBase pages); null for none. [homeBase]: the
     * row is on a HomeBase page (its Model gets the HomeBase icon, a camera's the camera one).
     */
    fun factIcon(label: String, value: String, homeBase: Boolean = false): ImageVector? = when (label) {
        "State" -> power
        "Power" -> if (value == "Wired") plug else battery
        "Signal", "Wi-Fi signal", "Wi-Fi network", "Wi-Fi MAC" -> wifi
        "Firmware update", "Received" -> IcX.download
        "Added to the account", "Bound", "Firmware released", "Secondary firmware released" -> calendar
        "Cloud record updated" -> refresh
        "Reached", "Path" -> if (value.startsWith("On your home network") || value.startsWith("Local network")) home else globe
        "Reached at", "IP address", "LAN address", "IP address (reported)", "IP address (record)", "Local IP (record)" -> network
        "Channel on the HomeBase", "HomeBase" -> base
        "Bluetooth MAC" -> bluetooth
        "WAN mode" -> globe
        "Model" -> if (homeBase) base else cams
        "Serial number", "Device type", "SKU", "Lot", "Cloud device id" -> tag
        "Firmware", "Secondary firmware", "System version", "Hardware version", "Secondary hardware", "WebRTC SDK" -> chip
        "Guard mode", "Current mode" -> shield
        "Alarm tone", "Alarm volume", "Prompt volume" -> sound
        "Cloud connection" -> cloud
        "Time zone" -> clock
        "Round trip" -> timer
        "Sessions" -> link
        "Lost packets" -> alert
        "Encryption" -> lock
        "Health" -> pulse
        "Drive status", "Work status" -> drive
        // The camera's readings (labels made from the property keys).
        "Battery" -> battery
        "Night vision" -> moon
        "Motion detection" -> walk
        "Status led", "Led status" -> bulb
        "Wifi rssi" -> wifi
        else -> if (label.startsWith("Version (")) chip else null
    }
}
