package dev.eufyfix.core.direct

import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.Base64

/** Made-up values only. */
class StationInfoTest {
    private fun obj(s: String) = JSON.parseToJsonElement(s) as JsonObject

    @Test fun detailsHideSecrets() {
        val wifi = Base64.getEncoder().encodeToString("""{"ssid":"Home","password":"hunter2"}""".toByteArray())
        val raw = obj(
            """{"device_sn":"T8030X0000000001","device_model":"T8030","main_sw_version":"3.1.2","wifi_mac":"aa:bb:cc:00:00:01",
               "create_time":1700000000,"p2p_did":"ABCD-000000-XYZ","app_conn":"xx","dsk_key":"k","wakeup_key":"k2",
               "member":{"admin_user_id":"u","email":"a@b.c"},"station_conn":{"main_hw_version":"P1","setup_code":"123"},
               "params":[{"param_type":1224,"param_value":"1","update_time":1700000100},{"param_type":60001,"param_value":"secretpw"},
                         {"param_type":1264,"param_value":"$wifi"},{"param_type":1176,"param_value":"192.168.1.20","update_time":5}]}""",
        )
        val info = DeviceMapper.toInfo(raw, DeviceMapper.paramsOf(raw))
        val d = StationInfo.details(info)
        assertEquals("3.1.2", d.record["main_sw_version"])
        assertEquals("aa:bb:cc:00:00:01", d.record["wifi_mac"])
        assertEquals("P1", d.record["station_conn.main_hw_version"])
        for (k in listOf("p2p_did", "app_conn", "dsk_key", "wakeup_key", "station_conn.setup_code", "params")) assertFalse(k, d.record.containsKey(k))
        assertFalse(d.record.keys.any { it.startsWith("member") })
        assertNull(d.params.firstOrNull { it.id == 60001 }) // wifiPwd
        val hbWifi = d.params.first { it.id == 1264 }.value
        assertTrue(hbWifi.contains("Home"))
        assertFalse(hbWifi.contains("hunter2"))
        assertEquals(1700000100L, d.params.first { it.id == 1224 }.updatedSec)
        assertEquals("192.168.1.20", d.lanIp)
    }

    @Test fun storageFromNotify() {
        val notify = obj(
            """{"cmd":1307,"payload":{"code":0,"body":{"version":0,"cmd":11001,
               "emmc_info":{"disk_size":14000,"video_size":12000,"video_used":3000,"health":1,"work_status":1},
               "hdd_info":{"disk_size":1000000,"disk_size_1024":953000,"video_size":900000,"video_used":450000,"system_size":0,"health":1,"parted_status":1,"device_module":" ST1000 "}}}}""",
        )
        val body = StationInfo.findStorageBody(notify)
        assertNotNull(body)
        val s = StationInfo.parseStorage(body!!, "T8030")
        assertEquals(2, s.disks.size)
        val emmc = s.disks[0]
        assertEquals("emmc", emmc.kind)
        assertEquals(12000.0, emmc.totalMb!!, 0.01) // T8030, body_version 1: video_size
        assertEquals(1200.0, emmc.systemMb!!, 0.01)
        assertEquals(7800.0, emmc.freeMb!!, 0.01)
        val hdd = s.disks[1]
        assertEquals("ST1000", hdd.model)
        assertEquals(953000.0, hdd.totalMb!!, 0.01)
        assertEquals(476500.0, hdd.freeMb!!, 0.5)
        assertEquals(1, hdd.partedStatus)
    }

    @Test fun storageInsideJsonString() {
        val notify = obj("""{"cmd":1307,"payload":"{\"body\":{\"emmc_info\":{\"disk_size\":100,\"video_used\":10}}}"}""")
        val body = StationInfo.findStorageBody(notify)
        assertNotNull(body)
        assertEquals(1, StationInfo.parseStorage(body!!, "T8010").disks.size)
        assertNull(StationInfo.findStorageBody(obj("""{"cmd":1307,"payload":{"x":1}}""")))
    }
}
