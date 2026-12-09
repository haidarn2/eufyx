package dev.eufyfix.core.direct

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Test

/** Expected values are what the SDK's Device.applyParams + server.mjs primitiveProps give for the same params. */
class PropertiesTest {
    @Test fun t8160() {
        val p = Properties.resolve(
            "T8160",
            mapOf(1035 to "1", 1101 to "88", 1142 to "-60", 1277 to "1", 1251 to "0", 2111 to "4", 1271 to "", 99999 to "x"),
        )
        assertEquals(false, p["enabled"]) // 1035 is a disable bit on battery cams
        assertEquals(88, p["battery"])
        assertEquals(-60, p["wifiRssi"])
        assertEquals(1, p["nightVision"])
        assertEquals(true, p["recordAutoStop"]) // inverted
        assertEquals(true, p["charging"]) // 4 ∉ {0, 2}
        assertEquals("", p["snoozeTime"])
        assertFalse(p.containsKey("unknown_99999"))
    }

    @Test fun stationAndUnknownModel() {
        val hb = Properties.resolve("T8030", mapOf(1224 to "1", 1176 to "192.168.1.250"))
        assertEquals(1, hb["armingMode"])
        assertEquals("192.168.1.250", hb["ipAddress"])
        assertEquals("station", Properties.specsFor("t8030")?.codec)
        assertEquals(88, Properties.resolve("T9999", mapOf(1101 to "88"))["battery"]) // dictionary names still apply
    }

    @Test fun jsNumberSemantics() {
        assertEquals(0, Properties.coerceByType(ParamType.NUMBER, ""))
        assertEquals(1.5, Properties.coerceByType(ParamType.NUMBER, "1.5"))
        assertEquals("abc", Properties.coerceByType(ParamType.NUMBER, "abc"))
    }

    @Test fun recordHelpers() {
        assertEquals(listOf("person", "vehicle"), StationDb.detectionTypes(2 or 4))
        assertEquals(listOf("motion"), StationDb.detectionTypes(0))
        assertEquals(79664, StationDb.secOfDay("2026-12-04 22:07:44"))
        assertEquals("20261204", StationDb.normalizeDay("2026-12-04"))
        val (x, y) = Control.correctAim(0.5, 0.3)
        assertEquals(0.54, x, 1e-9)
        assertEquals(0.09, y, 1e-9)
    }
}
