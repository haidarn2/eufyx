package dev.eufyfix.core.api

/**
 * Activity zones: the parts of a camera's picture where motion counts. With none, the whole picture is watched
 * (research/activity-zones.md).
 *
 * Points are fractions 0–1 of one lens's picture (x right, y down), whatever the picture's size in pixels. The S4
 * keeps a list for its wide lens and one per preset position for its PTZ lens; other cameras have one list.
 */
data class ZonePoint(val x: Double, val y: Double)

/** One zone: a polygon, six corners as eufy's app makes them (four on some older cameras). */
data class Zone(val points: List<ZonePoint>)

/** Which lens a list belongs to: 0 the wide lens (or the only one), 1 the S4's PTZ lens. */
object ZoneLens {
    const val WIDE = 0
    const val PTZ = 1
}

/** One editable list: a lens, and for the PTZ lens the preset position (0-based, as [PtzPreset.id]). */
data class ZoneList(val lens: Int, val position: Int?, val zones: List<Zone>) {
    val key: String get() = if (position == null) "$lens" else "$lens:$position"
}

/** What a camera's activity zones are now and what the editor may make. */
data class ActivityZones(
    /** The wide (or only) lens's list first, then the PTZ lens's positions that hold zones. */
    val lists: List<ZoneList>,
    /** Most zones in one list. */
    val maxZones: Int,
    /** Corners of a new zone. */
    val sides: Int,
    /** The S4: zones on the PTZ lens, one list per preset position. */
    val perPosition: Boolean,
    /** Where the values came from: true = the HomeBase's param table, false = eufy's cloud copy. */
    val fromStation: Boolean,
) {
    /** The list for (lens, position), or an empty one. */
    fun list(lens: Int, position: Int?): ZoneList =
        lists.firstOrNull { it.lens == lens && it.position == position } ?: ZoneList(lens, position, emptyList())
}
