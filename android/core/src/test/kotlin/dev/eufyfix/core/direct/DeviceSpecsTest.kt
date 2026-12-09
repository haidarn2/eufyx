package dev.eufyfix.core.direct

import dev.eufyfix.core.direct.DeviceSpecs.Ctx
import dev.eufyfix.core.direct.DeviceSpecs.Wire
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

/** What each camera setting write sends and uploads (built only: nothing here talks to a device or the cloud). */
class DeviceSpecsTest {
    private fun ctx(model: String, ch: Int = 6) = Ctx(model, ch, 1_700_000_000L)
    private fun cloud(p: DeviceSpecs.Plan) = p.cloud.map { it.type to it.value }

    @Test fun s4Reads() {
        // An S4's table entries as the station reports them (synthetic values in its shape).
        val m = mapOf(6040 to "1", 1210 to "4", 1298 to "196623", 1249 to "60", 1250 to "5", 1251 to "0", 6257 to "1", 1288 to "0", 6010 to "1", 1045 to "0", 6027 to "518")
        val s = DeviceSpecs.settings("T8172", m).associateBy { it.key }
        assertEquals(listOf("motionDetection", "sensitivity", "detectionTypes", "clipLength", "retrigger", "endClipEarly", "preRecord", "audioRecording", "continuous", "statusLed", "notifyTypes"), s.keys.toList())
        assertEquals(1, s["motionDetection"]!!.value)
        assertEquals(4, s["sensitivity"]!!.value)
        assertTrue(s["detectionTypes"]!!.has(3) && s["detectionTypes"]!!.has(4) && s["detectionTypes"]!!.has(8) && !s["detectionTypes"]!!.has(32768))
        assertEquals(1, s["endClipEarly"]!!.value) // raw 0 = on
        assertEquals(1, s["audioRecording"]!!.value) // record_mute 0 = recording audio
        assertEquals(0, s["statusLed"]!!.value)
        assertTrue(s["notifyTypes"]!!.has(2) && s["notifyTypes"]!!.has(512) && !s["notifyTypes"]!!.has(1))
        assertEquals("Detection", s["sensitivity"]!!.group)
        assertEquals("Indicators", s["statusLed"]!!.group)
    }

    @Test fun unreportedSettingsAreLeftOut() {
        val s = DeviceSpecs.settings("T8160", mapOf(1011 to "1", 1249 to "60"))
        assertEquals(listOf("motionDetection", "clipLength"), s.map { it.key })
        assertTrue(DeviceSpecs.settings("T8506", mapOf(1249 to "60")).isEmpty())
    }

    @Test fun s4Writes() {
        val c = ctx("T8172")
        DeviceSpecs.plan("motionDetection", 0, c).let {
            assertEquals(listOf(Wire.Control(6040, mapOf("status" to 0), 6)), it.wires)
            assertEquals(listOf(6040 to "0"), cloud(it))
        }
        DeviceSpecs.plan("sensitivity", 6, c).let {
            assertEquals(listOf(Wire.Direct(1210, 6, 6)), it.wires)
            assertEquals(listOf(1210 to "6", 6070 to "6"), cloud(it))
        }
        DeviceSpecs.plan("detectionTypes", 196623 or 32768, c).let {
            assertEquals(listOf(Wire.Payload(1298, mapOf("ai_detect_type" to 229391, "channel" to 6), 0)), it.wires)
            assertEquals(listOf(1298 to "229391"), cloud(it))
        }
        assertEquals(listOf(Wire.Direct(1249, 120, 6)), DeviceSpecs.plan("clipLength", 120, c).wires)
        assertEquals(listOf(Wire.Direct(1250, 10, 6)), DeviceSpecs.plan("retrigger", 10, c).wires)
        DeviceSpecs.plan("endClipEarly", 1, c).let {
            assertEquals(listOf(Wire.Direct(1251, 0, 6)), it.wires) // inverted
            assertEquals(listOf(1251 to "0"), cloud(it))
        }
        assertEquals(listOf(Wire.Payload(6257, mapOf("value" to 0), 6)), DeviceSpecs.plan("preRecord", 0, c).wires)
        DeviceSpecs.plan("audioRecording", 0, c).let {
            assertEquals(listOf(Wire.Payload(1288, mapOf("record_mute" to 1, "channel" to 6), 6)), it.wires)
            assertEquals(listOf(1288 to "1"), cloud(it))
        }
        assertEquals(listOf(Wire.Control(6010, mapOf("enable" to 1), 6)), DeviceSpecs.plan("continuous", 1, c).wires)
        DeviceSpecs.plan("statusLed", 1, c).let {
            assertEquals(listOf(Wire.Direct(1045, 1, 6)), it.wires)
            assertEquals(listOf(1045 to "1"), cloud(it))
        }
        DeviceSpecs.plan("notifyTypes", 518 or 1, c).let {
            assertEquals(listOf(Wire.Payload(6027, mapOf("onoff" to 519), 6)), it.wires)
            assertEquals(listOf(6027 to "519"), cloud(it))
            assertEquals(mapOf(6027 to "519"), it.table)
        }
    }

    @Test fun batteryAndGarageWrites() {
        val b = ctx("T8160", ch = 1)
        assertEquals(listOf(Wire.Direct(1011, 0, 1)), DeviceSpecs.plan("motionDetection", 0, b).wires)
        assertEquals(listOf(1210 to "5"), cloud(DeviceSpecs.plan("sensitivity", 5, b)))
        assertThrows(UnsupportedOperationException::class.java) { DeviceSpecs.plan("continuous", 1, b) }
        assertThrows(UnsupportedOperationException::class.java) { DeviceSpecs.plan("notifyTypes", 1, b) }
        val g = ctx("T8600", ch = 4)
        assertEquals(listOf(Wire.Payload(1276, mapOf("channel" to 4, "sensitivity" to 3), 4)), DeviceSpecs.plan("sensitivity", 3, g).wires)
        assertEquals(listOf(Wire.Payload(6027, mapOf("value" to 1), 4)), DeviceSpecs.plan("notifications", 1, g).wires)
        assertThrows(UnsupportedOperationException::class.java) { DeviceSpecs.plan("preRecord", 1, g) }
    }

    @Test fun badValuesAreRefused() {
        val c = ctx("T8172")
        assertThrows(IllegalArgumentException::class.java) { DeviceSpecs.plan("clipLength", 61, c) }
        assertThrows(IllegalArgumentException::class.java) { DeviceSpecs.plan("statusLed", 2, c) }
        assertThrows(IllegalArgumentException::class.java) { DeviceSpecs.plan("sensitivity", 8, c) }
    }

    @Test fun snoozeWrites() {
        val c = ctx("T8172")
        DeviceSpecs.snoozePlan(c, 60).let {
            val w = it.wires.single() as Wire.Json
            assertEquals(1271 to 6, w.cmd to w.channel)
            assertEquals("""{"snooze_time":3600,"startTime":1700000000,"chime_onoff":0,"homebase_onoff":0,"motion_notify_onoff":1}""", jsonString(w.fields))
            assertEquals(listOf(1271 to Base64.getEncoder().encodeToString("{\"snooze_time\":3600}".toByteArray())), cloud(it))
            val s = DeviceSpecs.snoozeOf(it.table[1271], 1_700_000_100L)!!
            assertEquals(1_700_003_600L, s.untilSec)
        }
        DeviceSpecs.snoozePlan(c, 0).let {
            assertEquals("""{"snooze_time":0}""", jsonString((it.wires.single() as Wire.Json).fields))
            assertEquals("eyJzbm9vemVfdGltZSI6MH0=", it.cloud.single().value)
            assertEquals("", it.table[1271])
        }
        assertThrows(IllegalArgumentException::class.java) { DeviceSpecs.snoozePlan(c, 45) }
    }

    @Test fun snoozeReads() {
        fun b64(s: String) = Base64.getEncoder().encodeToString(s.toByteArray())
        val now = 1_700_000_100L
        assertNull(DeviceSpecs.snoozeOf("", now))
        assertNull(DeviceSpecs.snoozeOf(b64("{\"snooze_time\":3600}"), now)) // no start: unknown end
        assertEquals(1_700_001_800L, DeviceSpecs.snoozeOf(b64("{\"snooze_time\":1800,\"startTime\":1700000000}"), now)!!.untilSec)
        // A 10-digit snooze_time is the end time.
        assertEquals(1_700_007_200L, DeviceSpecs.snoozeOf("{\"snooze_time\":1700007200,\"startTime\":1700000000}", now)!!.untilSec)
        assertNull(DeviceSpecs.snoozeOf(b64("{\"snooze_time\":60,\"startTime\":1700000000}"), now)) // run out
    }

    @Test fun liveResolutionS4() {
        // The S4's 2730 as it holds it: cur_mode 9 = the dual view, whose quality is mode_1's.
        val stored = Base64.getEncoder().encodeToString("{\"mode_0\":{\"quality\":0},\"mode_1\":{\"quality\":2},\"cur_mode\":9}".toByteArray())
        assertEquals(2, DeviceSpecs.settings("T8172", mapOf(2730 to stored)).first { it.key == "liveResolution" }.value)
        val p = DeviceSpecs.plan("liveResolution", 3, Ctx("T8172", 6, 1_700_000_000L, mapOf(2730 to stored)))
        val w = p.wires.single() as Wire.Payload
        assertEquals(2730, w.cmd)
        assertEquals(mapOf("quality" to 3, "mode" to -1, "primary_view" to -1), w.payload)
        assertEquals(6, w.channel)
        // Only the active mode's quality changes in the upload.
        val up = String(Base64.getDecoder().decode(p.cloud.single().value))
        assertTrue(up, up.contains("\"mode_1\":{\"quality\":3}") && up.contains("\"mode_0\":{\"quality\":0}") && up.contains("\"cur_mode\":9"))
        assertThrows(IllegalArgumentException::class.java) { DeviceSpecs.plan("liveResolution", 7, ctx("T8172")) }
    }

    @Test fun liveResolutionBattery() {
        assertEquals(7, DeviceSpecs.settings("T8160", mapOf(1705 to "7")).first { it.key == "liveResolution" }.value)
        assertEquals(5, DeviceSpecs.settings("T8160", mapOf(1705 to "0")).first { it.key == "liveResolution" }.value)
        val p = DeviceSpecs.plan("liveResolution", 10, ctx("T8160", 3))
        assertEquals(Wire.Direct(1705, 10, 3), p.wires.single())
        assertEquals(listOf(1705 to "10"), cloud(p))
    }

    @Test fun snapshot() {
        assertEquals(600, DeviceSpecs.settings("T8172", mapOf(6453 to "{\"enable\":1,\"interval\":600}")).first { it.key == "snapshot" }.value)
        assertEquals(0, DeviceSpecs.snapshotOf("{\"enable\":0,\"interval\":1800}"))
        val p = DeviceSpecs.plan("snapshot", 1800, ctx("T8172"))
        assertEquals(mapOf("enable" to 1, "interval" to 1800), (p.wires.single() as Wire.Payload).payload)
        assertEquals("{\"enable\":1,\"interval\":1800}", String(Base64.getDecoder().decode(p.cloud.single().value)))
    }
}
