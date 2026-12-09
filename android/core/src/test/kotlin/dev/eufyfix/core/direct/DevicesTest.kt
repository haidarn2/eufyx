package dev.eufyfix.core.direct

import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.PtzOp
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Models beyond the account's: the SDK-generated tables, the fallback for unknown codes, cameras that are their own station. */
class DevicesTest {
    private fun info(json: String, params: Map<Int, String> = emptyMap()) =
        DeviceMapper.toInfo(JSON.parseToJsonElement(json) as JsonObject, params)

    @Test fun theAccountsModelsKeepTheirTables() {
        val s4 = info("""{"device_sn":"T8172P0000000001","device_model":"T8172","parent_sn":"T8030P0000000001","device_channel":6}""")
        assertEquals(DeviceKind.CAMERA, s4.device.kind)
        assertTrue(s4.attached && s4.device.hasPtz && s4.device.dualLens)
        assertEquals(DeviceKind.HOMEBASE, info("""{"device_sn":"T8030P0000000001","device_model":"T8030","p2p_did":"TEST-000000-ABCDE"}""").device.kind)
        assertEquals(DeviceKind.LOCK, info("""{"device_sn":"T8506P0000000001","device_model":"T8506","parent_sn":"T8030P0000000001"}""").device.kind)
    }

    @Test fun aStandaloneCameraIsItsOwnStation() {
        // An Indoor Cam S350 on its own: no parent, its own P2P id.
        val i = info("""{"device_sn":"T8416P0000000001","device_model":"T8416","p2p_did":"TEST-000001-ABCDE","device_channel":0}""", mapOf(1101 to "90"))
        assertEquals(DeviceKind.CAMERA, i.device.kind)
        assertFalse(i.attached)
        assertEquals("T8416P0000000001", i.stationSn)
        assertEquals("T8416P0000000001", i.device.stationSn)
        assertEquals("TEST-000001-ABCDE", i.p2pDid)
        assertTrue(i.device.hasPtz)
        assertFalse(i.device.dualLens)
    }

    @Test fun anUnknownModelFallsBackToItsFamily() {
        // A camera code the tables don't have: live view, snapshots and events at least, pan/tilt when its presets show.
        val cam = info("""{"device_sn":"T84Z9P0000000001","device_model":"T84Z9","p2p_did":"TEST-000002-ABCDE"}""", mapOf(6090 to "[]", 1101 to "50"))
        assertEquals(DeviceKind.CAMERA, cam.device.kind)
        for (c in listOf("video", "snapshot", "camera", "ptz", "battery")) assertTrue(c, c in cam.device.capabilities)
        assertEquals(50, cam.device.battery) // the dictionary still names its params
        val fixed = info("""{"device_sn":"T84Z8P0000000001","device_model":"T84Z8","parent_sn":"T8030P0000000001"}""")
        assertTrue("video" in fixed.device.capabilities && !fixed.device.hasPtz)
        // A HomeBase code the tables don't have, a sensor on a HomeBase, and a code of no known family (on one, alone).
        val hb = info("""{"device_sn":"T8009P0000000001","device_model":"T8009"}""")
        assertEquals(DeviceKind.HOMEBASE, hb.device.kind)
        assertTrue("storage" in hb.device.capabilities)
        assertEquals(DeviceKind.OTHER, info("""{"device_sn":"T8900P0000000001","device_model":"T8900","parent_sn":"T8030P0000000001"}""").device.kind)
        assertEquals(DeviceKind.CAMERA, info("""{"device_sn":"X1P0000000001","device_model":"X1","parent_sn":"T8030P0000000001"}""").device.kind)
        assertEquals(DeviceKind.OTHER, info("""{"device_sn":"X1P0000000002","device_model":"X1"}""").device.kind)
    }

    @Test fun modelFamilies() {
        assertEquals("station", DeviceMapper.codecFromModel("T8001"))
        assertEquals("camera", DeviceMapper.codecFromModel("T800A"))
        assertEquals("station", DeviceMapper.codecFromModel("t9000"))
        assertEquals("lock", DeviceMapper.codecFromModel("T85D0"))
        assertEquals("keypad", DeviceMapper.codecFromModel("T8960"))
        assertEquals("camera", DeviceMapper.codecFromModel("T8410"))
        assertNull(DeviceMapper.codecFromModel("T2351"))
    }

    @Test fun untestedModelsFromTheSdk() {
        // Pan/tilt where the SDK grants it, the S4's dual lens nowhere else.
        for (m in listOf("T8416", "T8410", "T8411", "T8417", "T8423", "T8425", "T8170", "T8171")) assertTrue(m, "ptz" in Properties.specsFor(m)!!.capabilities)
        for (m in listOf("T8161", "T8162", "T8400", "T8424", "T8210", "T8214")) {
            val s = Properties.specsFor(m)!!
            assertEquals(m, "camera", s.codec)
            assertTrue(m, "video" in s.capabilities && "ptz" !in s.capabilities)
        }
        assertEquals("station", Properties.specsFor("T8010")?.codec)
        // An indoor camera reports "camera off" as 1035 (a disable bit) or 2001 (an enable bit).
        assertEquals(true, Properties.resolve("T8416", mapOf(1035 to "0"))["enabled"])
        assertEquals(false, Properties.resolve("T8416", mapOf(2001 to "0"))["enabled"])
    }

    @Test fun s4OnlyPtzOperations() {
        for (op in listOf(PtzOp.Aim(0.5, 0.5), PtzOp.Tracking(true), PtzOp.Linkage(false), PtzOp.AutoCruise(true), PtzOp.CruiseOnce, PtzOp.LookAround, PtzOp.DefaultAngle(true), PtzOp.DefaultAngleIdle(60))) {
            assertTrue(op.toString(), Control.s4Only(op))
        }
        for (op in listOf(PtzOp.Move("left"), PtzOp.Zoom(2), PtzOp.Home, PtzOp.Preview(1), PtzOp.SavePreset(1), PtzOp.DeletePreset(1), PtzOp.SetHomePreset(1), PtzOp.TurnSpeed(3))) {
            assertFalse(op.toString(), Control.s4Only(op))
        }
    }

    @Test fun ownSessionStartBody() {
        // SDK startLiveJson's level-2 body, field for field and in its order.
        assertEquals(
            """{"commandType":1000,"data":{"cmd":1000,"account_id":"acct","accountId":"acct","mValueStrSub":"acct",""" +
                """"mChannel":0,"mValue3":0,"mValue5":0,"msg_id":1,"camera_type":0,"entrytype":0,"extValue":1000,"ivalue":1,"restore":0,""" +
                """"streamtype":2,"video_type":12,"timestamp":1700000000123,"transaction":"1700000000123","encryptkey":"C0FFEE"}}""",
            LiveStream.ownSessionStart(0, "acct", "C0FFEE", 1_700_000_000_123),
        )
        assertEquals(listOf<Byte>(6, 0, 0, 0), LiveStream.ownSessionStop(6).toList())
    }
}
