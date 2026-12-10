package dev.eufyfix.core.direct

import dev.eufyfix.core.api.ActivityZones
import dev.eufyfix.core.api.Zone
import dev.eufyfix.core.api.ZoneLens
import dev.eufyfix.core.api.ZoneList
import dev.eufyfix.core.api.ZonePoint
import dev.eufyfix.core.direct.DeviceSpecs.Ctx
import dev.eufyfix.core.direct.DeviceSpecs.Plan
import dev.eufyfix.core.direct.DeviceSpecs.Wire
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlin.math.roundToInt

/**
 * Activity zones: how each model stores them and how a change is written, as eufy's plugins do it (research/
 * activity-zones.md §3). Pure and unit-tested (ZoneSpecsTest).
 *
 * - S4 (T8172): the wide lens in 6476 (`APP_CMD_SET_GUN_ACTIVE_AND_ALARM_ZONE`), the PTZ lens in 6487 (`…BALL…`) with a
 *   list per preset position; both 1350 envelopes (`SetActiveZoneIPCParser`). Their values are only in the HomeBase's
 *   table (`db_bypass_str`), not in the cloud copy.
 * - T8160 and T8600 on a HomeBase: 1204 (`APP_CMD_SET_MDETECTPARAM`, `SetActiveZoneParser1204`), the bare JSON under
 *   outer command 1204 with the plugin's own `account` field (how the host sends a plugin output with no sub-command:
 *   the snooze's params, which carry `account_id`, are exactly its captured frame).
 *
 * Points on the wire are 0–1000 of the lens's picture. eufy rounds a fraction with `round(f × 1000 + 0.5)`, which
 * moves every point by one each time a list is saved; here it is plain rounding, kept to 0–1000 (stations hold 0 too:
 * the T8600's list has corners at x = 0), so an untouched zone goes back unchanged.
 */
internal object ZoneSpecs {
    const val GUN = 6476
    const val BALL = 6487
    const val MDETECT = 1204

    class Limits(val maxZones: Int, val sides: Int, val perPosition: Boolean)

    /** eufy's thing descriptions (`activityzone_config`): hexagons, up to 4 on the S4 (per lens and position), 2 elsewhere. */
    fun limits(model: String): Limits? = when (DeviceSpecs.family(model)) {
        DeviceSpecs.S4 -> Limits(4, 6, perPosition = true)
        DeviceSpecs.BATTERY, DeviceSpecs.GARAGE -> Limits(2, 6, perPosition = false)
        else -> null
    }

    // ---- reading ---------------------------------------------------------------------------------------------------

    /** The camera's zones from its params (station table over the cloud copy), or null when the model has none. */
    fun read(model: String, params: Map<Int, String>, fromStation: Boolean): ActivityZones? {
        val l = limits(model) ?: return null
        val lists = if (l.perPosition) {
            val wide = ZoneList(ZoneLens.WIDE, null, sensor(json(params[GUN]), 0)?.get("activezone")?.let(::polygons).orEmpty())
            val ptz = positions(json(params[BALL])).map { (pos, zones) -> ZoneList(ZoneLens.PTZ, pos, zones) }.sortedBy { it.position }
            listOf(wide) + ptz
        } else {
            listOf(ZoneList(ZoneLens.WIDE, null, mdetect(json(params[MDETECT]))))
        }
        return ActivityZones(lists, l.maxZones, l.sides, l.perPosition, fromStation)
    }

    /** Plain JSON, or base64 of it (the cloud's copy, and the station table's plain 1204), or base64 of that. */
    fun json(v: String?): JsonElement? {
        var t = v?.trim()?.takeIf { it.isNotEmpty() } ?: return null
        repeat(3) {
            if (t.startsWith("{") || t.startsWith("[")) return parseJsonOrNull(t)
            t = runCatching { String(base64Lenient(t), Charsets.UTF_8).replace("\u0000", "").trim() }.getOrNull() ?: return null
        }
        return null
    }

    /** The `list` entry for [sensor] in an S4 zone value (`{list: [{sensor_id, …}]}`); the first one if none says. */
    private fun sensor(v: JsonElement?, sensor: Int): JsonObject? {
        val list = v["list"].arr ?: return null
        return list.firstOrNull { it["sensor_id"].int == sensor }?.obj ?: list.firstOrNull()?.obj
    }

    /** 6487's positions: `posZoneList: [{index, activezone: {polygens}}]` → index → zones. */
    private fun positions(v: JsonElement?): List<Pair<Int, List<Zone>>> =
        sensor(v, 1)?.get("posZoneList").arr.orEmpty().mapNotNull { e -> e["index"].int?.let { it to polygons(e["activezone"]) } }

    /** `{polygens: [{points: [{x, y}…]}…]}` (0–1000) → zones; polygons with fewer than 3 points are left out. */
    fun polygons(v: JsonElement?): List<Zone> = v["polygens"].arr.orEmpty().mapNotNull { p ->
        val pts = p["points"].arr.orEmpty().mapNotNull { pt ->
            val x = pt["x"].double ?: return@mapNotNull null
            val y = pt["y"].double ?: return@mapNotNull null
            ZonePoint((x / 1000).coerceIn(0.0, 1.0), (y / 1000).coerceIn(0.0, 1.0))
        }
        if (pts.size >= 3) Zone(pts) else null
    }

    /**
     * 1204 as the station keeps it (`{Normalized, polygens}`) or as the plugin sends it (also `points` rectangles):
     * the polygons, else the rectangles as four-cornered zones.
     */
    fun mdetect(v: JsonElement?): List<Zone> {
        val polys = polygons(v)
        if (polys.isNotEmpty()) return polys
        return v["points"].arr.orEmpty().mapNotNull { r ->
            val l = r["LeftPointX"].double ?: return@mapNotNull null
            val t = r["LeftPointY"].double ?: return@mapNotNull null
            val rr = r["RightPointX"].double ?: return@mapNotNull null
            val b = r["RightPointY"].double ?: return@mapNotNull null
            fun p(x: Double, y: Double) = ZonePoint((x / 1000).coerceIn(0.0, 1.0), (y / 1000).coerceIn(0.0, 1.0))
            Zone(listOf(p(l, t), p(rr, t), p(rr, b), p(l, b)))
        }
    }

    // ---- writing ---------------------------------------------------------------------------------------------------

    /** A fraction of the picture as the device's 0–1000 (see the class note on rounding). */
    fun toDevice(f: Double): Int = (f * 1000).roundToInt().coerceIn(0, 1000)

    private fun points(z: Zone): Map<String, Any?> =
        mapOf("points" to z.points.map { linkedMapOf("x" to toDevice(it.x), "y" to toDevice(it.y)) })

    /** The list as the device's integer points, for comparing what was sent with what the station holds. */
    private fun deviceForm(zones: List<Zone>): List<List<Pair<Int, Int>>> = zones.map { z -> z.points.map { toDevice(it.x) to toDevice(it.y) } }

    /** The editor's checks, as eufy's (`ZoneInfo.addPot`): rectangles or hexagons, all alike, at most [Limits.maxZones]. */
    fun validate(l: Limits, list: ZoneList) {
        require(list.zones.size <= l.maxZones) { "at most ${l.maxZones} zones" }
        require(list.zones.all { it.points.size == 4 || it.points.size == 6 }) { "a zone has 4 or 6 corners" }
        require(list.zones.map { it.points.size }.distinct().size <= 1) { "all the zones need the same number of corners" }
        require(list.zones.all { z -> z.points.all { it.x in 0.0..1.0 && it.y in 0.0..1.0 } }) { "a corner is outside the picture" }
        if (l.perPosition) {
            require(list.lens == ZoneLens.WIDE && list.position == null || list.lens == ZoneLens.PTZ && (list.position ?: -1) >= 0) { "the PTZ lens's zones need a preset position" }
        } else {
            require(list.lens == ZoneLens.WIDE && list.position == null) { "this camera has one lens" }
        }
    }

    private fun b64(text: String) = java.util.Base64.getEncoder().encodeToString(text.toByteArray())
    private fun cp(id: Int, value: String) = EufyCloud.CloudParam(id, value)

    /** The write for [list]: the frame, the cloud upload and the value the held table gets. */
    fun plan(c: Ctx, list: ZoneList): Plan {
        val l = limits(c.model) ?: throw UnsupportedOperationException("activity zones can't be changed on a ${c.model}")
        validate(l, list)
        val sent = deviceForm(list.zones)
        return if (l.perPosition) s4Plan(c, list, sent) else mdetectPlan(c, list, sent)
    }

    private val EMPTY_BALL = """{"list":[{"posZoneList":[],"sensor_id":1}]}"""

    /**
     * S4: the edited lens (or position) alone in the frame; the cloud gets both lenses' whole values, the PTZ one with
     * the edited position replaced or added (`SetActiveZoneIPCParser`). The other lens's value goes only when it is held:
     * an empty stand-in would wipe the cloud's copy of a list that may well exist.
     */
    private fun s4Plan(c: Ctx, list: ZoneList, sent: List<List<Pair<Int, Int>>>): Plan {
        val polys = mapOf("polygens" to list.zones.map(::points))
        val gunHeld = json(c.params[GUN])?.toString()
        val ballNow = json(c.params[BALL])?.toString() ?: EMPTY_BALL
        return if (list.lens == ZoneLens.WIDE) {
            val entry = linkedMapOf("sensor_id" to 0, "activezone" to polys)
            val gun = jsonString(mapOf("list" to listOf(entry)))
            Plan(
                listOf(Wire.Payload(GUN, mapOf("list" to listOf(entry)), c.channel)),
                listOfNotNull(json(c.params[BALL])?.let { cp(BALL, b64(it.toString())) }, cp(GUN, b64(gun))),
                mapOf(GUN to gun),
                check = { m -> deviceForm(sensor(json(m[GUN]), 0)?.get("activezone")?.let(::polygons).orEmpty()) == sent },
            )
        } else {
            val pos = list.position!!
            val entry = linkedMapOf("sensor_id" to 1, "posZoneList" to listOf(linkedMapOf("index" to pos, "activezone" to polys)))
            val ball = withPosition(ballNow, pos, toJson(polys)).toString()
            Plan(
                listOf(Wire.Payload(BALL, mapOf("list" to listOf(entry)), c.channel)),
                listOfNotNull(cp(BALL, b64(ball)), gunHeld?.let { cp(GUN, b64(it)) }),
                mapOf(BALL to ball),
                check = { m -> deviceForm(positions(json(m[BALL])).firstOrNull { it.first == pos }?.second.orEmpty()) == sent },
            )
        }
    }

    /** 6487's value with position [pos]'s `activezone` replaced (or the position added); the rest kept as it is. */
    fun withPosition(ballNow: String, pos: Int, activezone: JsonElement): JsonObject {
        val root = parseJsonOrNull(ballNow).obj ?: parseJsonOrNull(EMPTY_BALL)!!.obj!!
        val list = root["list"].arr?.toMutableList() ?: mutableListOf()
        var at = list.indexOfFirst { it["sensor_id"].int == 1 }
        if (at < 0) { list += JsonObject(mapOf("posZoneList" to JsonArray(emptyList()), "sensor_id" to JsonPrimitive(1))); at = list.lastIndex }
        val sensor = list[at].obj!!
        val posList = sensor["posZoneList"].arr?.toMutableList() ?: mutableListOf()
        val i = posList.indexOfFirst { it["index"].int == pos }
        if (i >= 0) posList[i] = JsonObject(posList[i].obj.orEmpty() + ("activezone" to activezone))
        else posList += JsonObject(linkedMapOf("index" to JsonPrimitive(pos), "activezone" to activezone))
        list[at] = JsonObject(sensor + ("posZoneList" to JsonArray(posList)))
        return JsonObject(root + ("list" to JsonArray(list)))
    }

    /**
     * T8160 / T8600: `ZoneInfo` as the plugin builds it: `{account, DetSensitivity: 0, MoveDetStatus, Normalized: 0,
     * zonecount, polygens, points: [the four-cornered polygons as rectangles]}` (`Normalized` stays 0 although the points
     * are 0–1000: what the plugin sends). Cloud 1204 = base64 of the same.
     */
    private fun mdetectPlan(c: Ctx, list: ZoneList, sent: List<List<Pair<Int, Int>>>): Plan {
        val rects = sent.filter { it.size == 4 }.map { pts ->
            linkedMapOf("LeftPointX" to pts.minOf { it.first }, "LeftPointY" to pts.minOf { it.second }, "RightPointX" to pts.maxOf { it.first }, "RightPointY" to pts.maxOf { it.second })
        }
        val fields = linkedMapOf<String, Any?>(
            "DetSensitivity" to 0,
            "MoveDetStatus" to if (list.zones.isEmpty()) 0 else 1,
            "Normalized" to 0,
            "zonecount" to list.zones.size,
            "polygens" to list.zones.map(::points),
            "points" to rects,
        )
        val upload = jsonString(LinkedHashMap<String, Any?>().apply { c.account?.let { put("account", it) }; putAll(fields) })
        return Plan(
            listOf(Wire.Json(MDETECT, fields, c.channel, accountKey = "account")),
            listOf(cp(MDETECT, b64(upload))),
            mapOf(MDETECT to jsonString(fields)),
            check = { m -> deviceForm(mdetect(json(m[MDETECT]))) == sent },
        )
    }
}
