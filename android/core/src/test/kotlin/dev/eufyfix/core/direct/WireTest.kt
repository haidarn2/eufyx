package dev.eufyfix.core.direct

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Vectors produced by @mega-yfue/eufy-sdk 0.6.0's own `p2pCodec` (see tools/vectors.mjs), fake ids/keys. */
class WireTest {
    private val did = "ABCDEFG-123456-XYZAB"
    private val key = P2PWire.level1Key("T8030P0000000000", did)

    @Test fun didAndLevel1Key() {
        assertEquals("41424344454647000001e24058595a4142000000", P2PWire.p2pDidToBuffer(did).hex())
        assertEquals("0000000-123456-X", String(key))
    }

    @Test fun commandFraming() {
        assertEquals("d1001234585a59484605", P2PWire.commandHeader(0x1234, 1350).hex())
        assertEquals("000000000100ff000000", P2PWire.voidCommandPayload(255).hex())
        assertEquals("d1010001beef", P2PWire.ackPayload(1, 0xBEEF).hex())
        assertEquals("f1d000020102", P2PWire.frameMessage(P2PWire.DATA, "0102".unhex()).hex())
    }

    @Test fun level1Payloads() {
        assertEquals("1000000001000301000047e12e89b3df3356af4f6c9a2e4a7f69", P2PWire.stringCommandPayload("hello world", 3, key).hex())
        val intStr = P2PWire.intStringCommandPayload(5, 7, "acct", 6, key)
        assertTrue(intStr.hex().startsWith("90000000010006010000f60da2bf5453650123a4f403ea3f3ad013fbfae25ffc5255f6f6a3dba00904ff"))
        assertEquals(10 + 144, intStr.size)
        val pair = P2PWire.stringPairCommandPayload("/zx/a.zxvideo", "acct", 6, key)
        assertTrue(pair.hex().startsWith("1001000001000601000014f559dedb5203ee8bdad8d7ebdd0eaf087ee49d520da9c533be7d009199984113fbfae25ffc5255f6f6a3dba00904ff"))
        assertEquals(10 + 272, pair.size)
        val plain = Crypto.aesEcb(false, key, pair, 10, pair.size - 10)
        assertEquals("/zx/a.zxvideo", plain.cString(5))
    }

    @Test fun frameHeader() {
        val h = "585a594814050c0000000000ff080000".unhex()
        assertTrue(P2PWire.isFrameStart(h, 0, h.size))
        val fh = P2PWire.parseFrameHeader(h, 0)
        assertEquals(1300, fh.commandId)
        assertEquals(12, fh.bytesToRead)
        assertEquals(255, fh.channel)
        assertEquals(8, fh.signCode)
        assertTrue(P2PWire.isMagicPrefix("585a59".unhex(), 0, 3))
    }

    @Test fun databaseAnswerParsing() {
        val text = "junk{\"mIntRet\":0,\"data\":[{\"table_name\":\"t\",\"payload\":[{\"a\":\"}{\\\"\"}]}]}tail"
        val r = DatabaseText.firstTableRows(text) as DatabaseText.Rows
        assertEquals("t", r.rows[0]["table_name"].str)
        assertTrue(DatabaseText.firstTableRows("{\"mIntRet\":-6006}") is DatabaseText.Refused)
        assertNull(DatabaseText.firstTableRows("{\"data\":[{\"a\":1}"))
        assertEquals(0, (DatabaseText.firstTableRows("{\"data\":\"[]\"}") as DatabaseText.Rows).rows.size)
    }

    @Test fun directBinary() {
        val b = P2PWire.directBinaryBody(1, "acct", 6)
        assertEquals(136, b.size)
        assertArrayEquals("0600000001000000".unhex(), b.copyOf(8))
        assertEquals("acct", b.cString(8))
    }

    @Test fun lenientBase64() {
        assertEquals("hello?", String(base64Lenient("aGVsbG8_")))
        assertEquals("hello?", String(base64Lenient("aGVsbG8/")))
        assertEquals("hi", String(base64Lenient("aGk")))
    }

    /** Remote path: vectors from the SDK's codec (fake id, key and addresses). */
    @Test fun remotePayloads() {
        val d = "TESTCAM-123456-ABCDE"
        assertEquals(
            listOf("10.1.2.3", "203.0.113.77", "198.51.100.9"),
            P2PWire.decodeCloudIps("EBGBFFBKLMIEHIIFENGLEHFKHAMGHKNDGMEHBECCBNJHLILLCBALCEOBGFLEJKKIAAMN:xyz"),
        )
        assertEquals(
            "5445535443414d000001e24041424344450000000002cbc31401a8c00000000000000000020501054b45594b45594b455900000000",
            P2PWire.lookupWithKeyPayload(d, "192.168.1.20", 50123, "KEYKEYKEY").hex(),
        )
        assertEquals("5445535443414d000001e24041424344450000004b45594b45594b455900000000", P2PWire.lookupWithKey2Payload(d, "KEYKEYKEY").hex())
        assertEquals(
            "5445535443414d000001e24041424344450000000002409c057100cb0000000000000000deadbeef",
            P2PWire.relayRequestPayload(d, "203.0.113.5", 40000, 0xDEADBEEFL).hex(),
        )
        assertEquals("010203045445535443414d000001e240414243444500000000000000", P2PWire.relayPacketPayload(0x01020304L, d).hex())
        val rec = P2PWire.encodeAddress("203.0.113.5", 40000)
        assertEquals("203.0.113.5" to 40000, P2PWire.readAddress(rec, 0))
    }
}
