package dev.eufyfix.core.direct

import dev.eufyfix.core.api.Zone
import dev.eufyfix.core.api.ZoneLens
import dev.eufyfix.core.api.ZoneList
import dev.eufyfix.core.api.ZonePoint
import dev.eufyfix.core.direct.DeviceSpecs.Ctx
import dev.eufyfix.core.direct.DeviceSpecs.Wire
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

/** Activity zones: reading the stored values and what a write sends (built only: nothing here talks to a device). */
class ZoneSpecsTest {
    private fun b64(s: String) = Base64.getEncoder().encodeToString(s.toByteArray())
    private fun unb64(s: String) = String(Base64.getDecoder().decode(s))

    // Values in the shapes the HomeBase keeps them (research/activity-zones.md §3), as the station table hands them
    // over after its own base64 is opened (StationTable.decodeBypass) or, for 1204, still base64 once.
    private val gun = """{"list":[{"activezone":{"polygens":[{"points":[{"x":1,"y":495},{"x":960,"y":500},{"x":1000,"y":637},{"x":995,"y":1000},{"x":2,"y":1000},{"x":2,"y":711}]}]},"sensor_id":0}]}"""
    private val ball = """{"list":[{"posZoneList":[{"activezone":{"polygens":[{"points":[{"x":1,"y":378},{"x":435,"y":152},{"x":999,"y":483},{"x":1000,"y":999},{"x":2,"y":1000},{"x":2,"y":681}]}]},"index":0}],"sensor_id":1}]}"""
    private val mdetect = """{"Normalized":1,"polygens":[{"points":[{"x":44,"y":22},{"x":703,"y":22},{"x":1000,"y":22},{"x":1000,"y":985},{"x":39,"y":985},{"x":188,"y":363}]}]}"""

    private fun hexagon(cx: Double, cy: Double, r: Double) = Zone((0 until 6).map { k ->
        val a = Math.PI / 3 * k
        ZonePoint(cx + r * Math.cos(a), cy + r * Math.sin(a))
    })

    @Test fun s4Reads() {
        val z = ZoneSpecs.read("T8172", mapOf(6476 to gun, 6487 to ball), fromStation = true)!!
        assertEquals(listOf("0", "1:0"), z.lists.map { it.key })
        assertEquals(4, z.maxZones)
        assertTrue(z.perPosition)
        val wide = z.list(ZoneLens.WIDE, null).zones.single()
        assertEquals(ZonePoint(0.001, 0.495), wide.points[0])
        assertEquals(ZonePoint(1.0, 0.637), wide.points[2])
        assertEquals(6, z.list(ZoneLens.PTZ, 0).zones.single().points.size)
        assertTrue(z.list(ZoneLens.PTZ, 2).zones.isEmpty())
    }

    @Test fun s4ReadsNothingStored() {
        val z = ZoneSpecs.read("T8172", emptyMap(), fromStation = false)!!
        assertEquals(listOf("0"), z.lists.map { it.key })
        assertTrue(z.lists.single().zones.isEmpty())
    }

    @Test fun batteryReadsBothForms() {
        // The station's plain param is base64 of the short stored form.
        val z = ZoneSpecs.read("T8160", mapOf(1204 to b64(mdetect)), fromStation = true)!!
        assertEquals(2, z.maxZones)
        assertFalse(z.perPosition)
        assertEquals(ZonePoint(0.044, 0.022), z.lists.single().zones.single().points[0])
        // The form the plugin sends (and uploads), with rectangles beside the polygons.
        val sent = """{"account":"a","DetSensitivity":0,"MoveDetStatus":1,"Normalized":0,"zonecount":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}],"points":[{"LeftPointX":100,"LeftPointY":100,"RightPointX":500,"RightPointY":400}]}"""
        assertEquals(4, ZoneSpecs.read("T8600", mapOf(1204 to sent), true)!!.lists.single().zones.single().points.size)
        // Only rectangles: read as four-cornered zones.
        val rects = """{"points":[{"LeftPointX":100,"LeftPointY":200,"RightPointX":300,"RightPointY":400}]}"""
        assertEquals(listOf(ZonePoint(0.1, 0.2), ZonePoint(0.3, 0.2), ZonePoint(0.3, 0.4), ZonePoint(0.1, 0.4)), ZoneSpecs.mdetect(ZoneSpecs.json(rects)).single().points)
        // Empty: the whole picture is watched.
        assertTrue(ZoneSpecs.read("T8160", mapOf(1204 to ""), true)!!.lists.single().zones.isEmpty())
        assertNull(ZoneSpecs.read("T8506", mapOf(1204 to mdetect), true))
    }

    @Test fun rounding() {
        assertEquals(0, ZoneSpecs.toDevice(0.0))
        assertEquals(1, ZoneSpecs.toDevice(0.001))
        assertEquals(500, ZoneSpecs.toDevice(0.5))
        assertEquals(1000, ZoneSpecs.toDevice(1.0))
        // Read and written back unchanged (eufy's own rounding moves each point by one per save).
        val z = ZoneSpecs.read("T8172", mapOf(6476 to gun), true)!!.lists[0]
        val p = ZoneSpecs.plan(Ctx("T8172", 6, 0, mapOf(6476 to gun)), z)
        assertTrue(p.check!!(mapOf(6476 to gun)))
    }

    @Test fun s4WideWrite() {
        val c = Ctx("T8172", 6, 0, mapOf(6476 to gun, 6487 to ball))
        val p = ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, listOf(hexagon(0.5, 0.5, 0.2))))
        val w = p.wires.single() as Wire.Payload
        assertEquals(6476, w.cmd)
        assertEquals(6, w.channel)
        val json = jsonString(w.payload)
        assertTrue(json, json.startsWith("""{"list":[{"sensor_id":0,"activezone":{"polygens":[{"points":[{"x":700,"y":500},{"x":600,"y":673}"""))
        // The cloud gets both lenses' values: the PTZ one as it was, the wide one as sent.
        assertEquals(listOf(6487, 6476), p.cloud.map { it.type })
        assertEquals(ZoneSpecs.json(ball), ZoneSpecs.json(unb64(p.cloud[0].value)))
        assertEquals(ZoneSpecs.json(json), ZoneSpecs.json(unb64(p.cloud[1].value)))
        assertEquals(ZoneSpecs.json(json), ZoneSpecs.json(p.table[6476]))
        // Confirmed by a table that holds the same points (the station's own key order).
        assertFalse(p.check!!(mapOf(6476 to gun)))
        val stored = """{"list":[{"activezone":{"polygens":[{"points":[{"x":700,"y":500},{"x":600,"y":673},{"x":400,"y":673},{"x":300,"y":500},{"x":400,"y":327},{"x":600,"y":327}]}]},"sensor_id":0}]}"""
        assertTrue(p.check!!(mapOf(6476 to b64(stored))))
    }

    @Test fun s4PositionWrite() {
        val c = Ctx("T8172", 6, 0, mapOf(6476 to gun, 6487 to ball))
        val p = ZoneSpecs.plan(c, ZoneList(ZoneLens.PTZ, 2, listOf(hexagon(0.3, 0.3, 0.1))))
        val w = p.wires.single() as Wire.Payload
        assertEquals(6487, w.cmd)
        assertTrue(jsonString(w.payload).startsWith("""{"list":[{"sensor_id":1,"posZoneList":[{"index":2,"activezone":{"polygens":[{"points":["""))
        // Position 0 is kept; position 2 added.
        val held = ZoneSpecs.read("T8172", mapOf(6487 to p.table[6487]!!), true)!!
        assertEquals(listOf("0", "1:0", "1:2"), held.lists.map { it.key })
        assertEquals(ZoneSpecs.json(p.table[6487]), ZoneSpecs.json(unb64(p.cloud[0].value)))
        assertEquals(ZoneSpecs.json(gun), ZoneSpecs.json(unb64(p.cloud[1].value)))
        assertTrue(p.check!!(mapOf(6487 to p.table[6487]!!)))
        // Clearing position 0 keeps its entry, empty.
        val cleared = ZoneSpecs.plan(c, ZoneList(ZoneLens.PTZ, 0, emptyList()))
        val after = ZoneSpecs.read("T8172", mapOf(6487 to cleared.table[6487]!!), true)!!
        assertEquals(listOf("0", "1:0"), after.lists.map { it.key })
        assertTrue(after.list(ZoneLens.PTZ, 0).zones.isEmpty())
        // With nothing stored yet.
        val fresh = ZoneSpecs.plan(Ctx("T8172", 6, 0), ZoneList(ZoneLens.PTZ, 1, listOf(hexagon(0.5, 0.5, 0.1))))
        assertEquals(listOf("0", "1:1"), ZoneSpecs.read("T8172", mapOf(6487 to fresh.table[6487]!!), true)!!.lists.map { it.key })
    }

    @Test fun batteryWrite() {
        val c = Ctx("T8160", 3, 0, mapOf(1204 to b64(mdetect)), account = "acc")
        val rect = Zone(listOf(ZonePoint(0.1, 0.1), ZonePoint(0.5, 0.1), ZonePoint(0.5, 0.4), ZonePoint(0.1, 0.4)))
        val p = ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, listOf(rect)))
        val w = p.wires.single() as Wire.Json
        assertEquals(1204, w.cmd)
        assertEquals(3, w.channel)
        assertEquals("account", w.accountKey)
        assertEquals(
            """{"DetSensitivity":0,"MoveDetStatus":1,"Normalized":0,"zonecount":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}],"points":[{"LeftPointX":100,"LeftPointY":100,"RightPointX":500,"RightPointY":400}]}""",
            jsonString(w.fields),
        )
        assertTrue(unb64(p.cloud.single().value).startsWith("""{"account":"acc","DetSensitivity":0,"""))
        assertTrue(p.check!!(mapOf(1204 to b64("""{"Normalized":1,"polygens":[{"points":[{"x":100,"y":100},{"x":500,"y":100},{"x":500,"y":400},{"x":100,"y":400}]}]}"""))))
        // No zones: the whole picture.
        val none = ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, emptyList()))
        assertEquals("""{"DetSensitivity":0,"MoveDetStatus":0,"Normalized":0,"zonecount":0,"polygens":[],"points":[]}""", jsonString((none.wires.single() as Wire.Json).fields))
        assertTrue(none.check!!(mapOf(1204 to "")))
    }

    @Test fun limits() {
        val c = Ctx("T8160", 3, 0)
        assertThrows(IllegalArgumentException::class.java) { ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, List(3) { hexagon(0.5, 0.5, 0.1) })) }
        assertThrows(IllegalArgumentException::class.java) { ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, listOf(Zone(listOf(ZonePoint(0.1, 0.1), ZonePoint(0.2, 0.1), ZonePoint(0.2, 0.2)))))) }
        assertThrows(IllegalArgumentException::class.java) { ZoneSpecs.plan(c, ZoneList(ZoneLens.PTZ, 0, emptyList())) }
        assertThrows(IllegalArgumentException::class.java) { ZoneSpecs.plan(Ctx("T8172", 6, 0), ZoneList(ZoneLens.PTZ, null, emptyList())) }
        val rect = Zone(listOf(ZonePoint(0.1, 0.1), ZonePoint(0.5, 0.1), ZonePoint(0.5, 0.4), ZonePoint(0.1, 0.4)))
        assertThrows(IllegalArgumentException::class.java) { ZoneSpecs.plan(c, ZoneList(ZoneLens.WIDE, null, listOf(rect, hexagon(0.5, 0.5, 0.1)))) }
        assertThrows(UnsupportedOperationException::class.java) { ZoneSpecs.plan(Ctx("T8506", 0, 0), ZoneList(ZoneLens.WIDE, null, emptyList())) }
    }
}
