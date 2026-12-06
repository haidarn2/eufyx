package dev.eufyfix.core.direct

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PowerTest {
    @Test fun wirePerModel() {
        // The account's HomeBase 3 cameras: the S4 takes 6250 {switch}, the battery cameras the 1035 frame.
        assertEquals(6250, Control.powerWire("T8172", attached = true, deviceType = 82))
        assertEquals(1035, Control.powerWire("T8160", attached = true, deviceType = 89))
        assertEquals(1035, Control.powerWire("T8600", attached = true, deviceType = 132))
        // HomeBase arm of a split entry, and models eufy gives no switch.
        assertEquals(6250, Control.powerWire("T8410", attached = true, deviceType = null))
        assertEquals(1035, Control.powerWire("T8110", attached = true, deviceType = null))
        assertNull(Control.powerWire("T8452", attached = true, deviceType = null))
        assertNull(Control.powerWire("T8790", attached = true, deviceType = null))
        // Not handled: standalone cameras, the S350's privacy burst, an indoor camera's enable bit on 1035.
        assertNull(Control.powerWire("T8172", attached = false, deviceType = 82))
        assertNull(Control.powerWire("T8416", attached = true, deviceType = 104))
        assertNull(Control.powerWire("T8420", attached = true, deviceType = null))
    }

    @Test fun onValues() {
        assertEquals(true, Control.asOn(true))
        assertEquals(false, Control.asOn(0))
        assertEquals(false, Control.asOn("false"))
    }

    @Test fun powerCapability() {
        val raw = JSON.parseToJsonElement(
            """{"device_sn":"T8160X","device_model":"T8160","parent_sn":"T8030X","device_channel":2,"device_type":89}""",
        ) as kotlinx.serialization.json.JsonObject
        val i = DeviceMapper.toInfo(raw, mapOf(1035 to "1"))
        assertEquals(true, i.device.canSwitchPower)
        assertEquals(false, i.device.props["enabled"])
        assertEquals(true, i.withProps(i.device.props + ("enabled" to true)).device.props["enabled"])
    }
}
