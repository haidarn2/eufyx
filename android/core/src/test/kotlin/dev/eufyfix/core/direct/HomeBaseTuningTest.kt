package dev.eufyfix.core.direct

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.util.zip.Deflater

/** Offline checks of the HomeBase tuning (2026-12-06): compressed database answers, the day query, the cloud param upload. */
class HomeBaseTuningTest {
    private fun deflate(text: String): ByteArray {
        val d = Deflater()
        d.setInput(text.toByteArray())
        d.finish()
        val out = ByteArrayOutputStream()
        val buf = ByteArray(4096)
        while (!d.finished()) out.write(buf, 0, d.deflate(buf))
        d.end()
        return out.toByteArray()
    }

    @Test fun zlibAnswer() {
        val json = """{"cmd":10011,"data":[{"table_name":"history_record_info","payload":[{"record_id":2026120500192,"device_sn":"T8172X"}]}]}"""
        val z = deflate(json)
        assertTrue(DatabaseText.looksZlib(z))
        assertEquals(json, DatabaseText.inflate(z))
        // Zero padding after the stream (a level-1 answer is padded to 16 bytes) doesn't matter.
        assertEquals(json, DatabaseText.inflate(z + ByteArray(11)))
        // Half an answer isn't one yet.
        assertNull(DatabaseText.inflate(z.copyOf(z.size / 2)))
        val rows = DatabaseText.firstTableRows(DatabaseText.inflate(z)!!) as DatabaseText.Rows
        assertEquals("history_record_info", rows.rows[0]["table_name"].str)
    }

    @Test fun zlibAnswerInChunks() {
        val json = """{"cmd":10011,"data":[""" + (1..400).joinToString(",") { """{"record_id":$it,"device_sn":"T8172X"}""" } + "]}"
        val z = deflate(json) + ByteArray(5) // padded, like a level-1 answer
        DatabaseText.ZlibText().use { s ->
            val parts = z.toList().chunked(37).map { it.toByteArray() }
            val got = parts.map { s.push(it) }
            // Only the chunk that ends the stream gives the text; the padding after it gives nothing.
            assertEquals(1, got.count { it != null })
            assertEquals(json, got.first { it != null })
        }
        DatabaseText.ZlibText().use { s -> assertNull(s.push("not a zlib stream at all".toByteArray())) }
    }

    @Test fun plainAnswerIsNotZlib() {
        assertFalse(DatabaseText.looksZlib("""{"cmd":10011,"data":[]}""".toByteArray()))
        assertFalse(DatabaseText.looksZlib(byteArrayOf(0x78)))
        assertFalse(DatabaseText.looksZlib(byteArrayOf(0x78, 0x00))) // 0x7800 isn't a multiple of 31: no zlib header
        assertNull(DatabaseText.inflate("not a zlib stream at all".toByteArray()))
    }

    @Test fun dayQuery() {
        val q = StationDb.dayQuery("20261205", compressed = true)
        assertEquals("20261205", q["start_date"])
        assertEquals("20261205", q["end_date"])
        assertEquals(0, q["need_ai"])
        assertEquals(0, q["res_unzip"])
        assertEquals(1, StationDb.dayQuery("20261205", compressed = false)["res_unzip"])
        assertEquals(0, StationDb.dayQuery("20261205", compressed = false)["need_ai"])
    }

    @Test fun readyMessage() {
        // The LAN shortcut's packet: type F1 42 with CHECK_CAM's payload (the P2P id + 3 zero bytes).
        val did = "ABCDEFG-123456-XYZAB"
        val m = P2PWire.frameMessage(P2PWire.P2P_RDY, P2PWire.checkCamPayload(did))
        assertEquals(27, m.size)
        assertArrayEquals(byteArrayOf(0xF1.toByte(), 0x42, 0, 23), m.copyOfRange(0, 4))
        assertArrayEquals(P2PWire.p2pDidToBuffer(did), m.copyOfRange(4, 24))
        assertEquals(1051, Cmd.DOWNLOAD_CANCEL)
    }

    @Test fun cloudParamOfAWrite() {
        // S4 (params hold 1277): night vision is stored as param 1277, the mode as text.
        val s4 = setOf(1277, 6250)
        assertEquals(EufyCloud.CloudParam(1277, "2"), Control.cloudParam("nightVision", 2, "T8172", true, 82, s4))
        assertEquals(EufyCloud.CloudParam(1277, "1"), Control.cloudParam("nightVision", "infrared", "T8172", true, 82, s4))
        assertEquals(EufyCloud.CloudParam(1277, "0"), Control.cloudParam("nightVision", "0", "T8172", true, 82, s4))
        // The unanswered 1013 write (a camera that reports 2002 and no 1277): nothing stored.
        assertNull(Control.cloudParam("nightVision", 1, "T8113", true, null, setOf(2002)))
        // On/off: not uploaded (yet).
        assertNull(Control.cloudParam("enabled", false, "T8172", true, 82, s4))
        // No switch offered, or a setting we don't write: nothing.
        assertNull(Control.cloudParam("rotationSpeed", 2, "T8172", true, 82, s4))
    }

    @Test fun paramUploadBody() {
        val body = EufyCloud.paramUploadBody("T8172X", "T8030X", listOf(EufyCloud.CloudParam(1277, "2")))
        assertEquals(
            """{"device_sn":"T8172X","station_sn":"T8030X","params":[{"param_type":1277,"param_value":"2"}]}""",
            jsonString(body),
        )
        assertEquals("/v3/app/upload_devs_params", EufyCloud.PARAM_UPLOAD_PATH)
    }
}
