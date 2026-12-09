package dev.eufyfix.core.direct

import dev.eufyfix.core.direct.push.PushMessage
import dev.eufyfix.core.direct.push.PushEvents
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class PushEventsTest {
    /** The shape of the HomeBase's own event notice (1351 / cmd 2037), seen 2026-12-08; serials made up. */
    private fun push(inner: String) = PushMessage(mapOf("payload" to """{"payload":$inner}"""), "id", 1_796_744_912_000L)

    @Test fun recordingFileIsTaken() {
        val e = PushEvents.parse(push("""{"msg_type":18,"event_type":3102,"device_sn":"T8172P0000000001","name":"S4","channel":6,"cipher":0,"record_id":2026120800208,"file_path":"/zx/hdd_data1/Camera06/202612/20261208104828/20261208104828.zxvideo"}"""))!!
        assertEquals("person", e.kind)
        assertEquals("/zx/hdd_data1/Camera06/202612/20261208104828/20261208104828.zxvideo", e.filePath)
        assertEquals("2026120800208", e.recordId)
    }

    @Test fun otherFilesAreNotRecordings() {
        val e = PushEvents.parse(push("""{"event_type":3101,"device_sn":"T8160P0000000001","file_path":"/zx/hdd_data1/Camera05/202612/20261208104828/snapshort.jpg"}"""))!!
        assertNull(e.filePath)
    }
}
