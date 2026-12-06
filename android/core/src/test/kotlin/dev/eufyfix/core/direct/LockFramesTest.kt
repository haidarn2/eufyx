package dev.eufyfix.core.direct

import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Vectors produced by @mega-yfue/eufy-sdk 0.6.0's own ff09 functions (`buildFf09Frame`, `buildFf09QueryFrame`,
 * `buildFf09SettingsFrame`, `assembleFf09Frame`, `decryptFf09Frame`, sliced out of its bundle and run under Node) with
 * dummy ids and fixed clocks/nonces. No real lock, account or key is involved.
 */
class LockFramesTest {
    private val admin = "0123456789abcdef0123456789abcdef01234567"
    private val sn = "T8506P00000000AB"
    private val id = LockFrames.Identity(admin, "0003", "tester", sn)

    @Test fun lockFrame() {
        val f = LockFrames.onOff(id, lock = true, unixSec = 1_700_000_000, nonce = 42)
        assertEquals(1_700_000_042L, f.keyTime)
        assertEquals(1_700_000_000L, f.seqNum)
        assertEquals(6018, f.apiCommand)
        assertEquals(
            "ff095a00030002402300bdd9aeaf86f7bffcaac7a9a61343a7bd1d07adc05e410a1f1a6540849a843520806632c428030d1586c048e20cc23aaaf95bb482de449b3b0c492ad9568616e0fddc6748ef439e09483dc36f8d04f244",
            f.lockPayloadHex,
        )
        assertEquals("6364656630313233343536376553f12a", LockFrames.key(admin, f.keyTime).hex())
        // The plaintext: direction byte 0 = lock.
        val plain = LockFrames.decrypt(f.lockPayloadHex, f.keyTime, admin, sn)
        assertEquals(
            "a10400f15365a22830313233343536373839616263646566303132333435363738396162636465663031323334353637a30100a406746573746572a502000300".padEnd(128, '0'),
            plain.hex(),
        )
    }

    @Test fun unlockFrame() {
        val f = LockFrames.onOff(id, lock = false, unixSec = 1_700_000_001, nonce = 7)
        assertEquals(1_700_000_007L, f.keyTime)
        assertEquals(
            "ff095a000300024023d601740ee0e87b7ec333786663379ae99d16be8f98be736c05f65760559cf308478071400012d0c999c9127439fdc8e1500aa604661e4217d81c6ea7be766739a0d31cdbcb86540fb580f9c14abda299d9",
            f.lockPayloadHex,
        )
        val plain = LockFrames.decrypt(f.lockPayloadHex, f.keyTime, admin, sn)
        // A3 01 01: unlock.
        assertEquals("a30101", plain.hex(6 + 42, 3))
    }

    @Test fun settingsFrames() {
        val get = LockFrames.getSettings(admin, sn, unixSec = 1_700_000_002, nonce = 99)
        assertEquals(1_700_000_099L, get.keyTime)
        assertEquals(6016, get.apiCommand)
        assertEquals(
            "ff094a0003000240355f96326484c87ab5c4362d1724b5b383e8247de926995515935f8ad54b512a4dbce947cd1c3a9537bb14df782f57886be8bf1da94fa41611470e41c4b36ea0da58",
            get.lockPayloadHex,
        )
        val set = LockFrames.setAutoLock(admin, sn, enabled = true, delaySeconds = 90, a7 = 0x0016, a8 = 0x0007, unixSec = 1_700_000_003, nonce = 5)
        assertEquals(6015, set.apiCommand)
        assertEquals(1_700_000_007L, set.keyTime)
        assertEquals(
            "ff096a0003000240342e95a4bec0bd86dce82235cc968fe731672eb1572a96c249af39f2d638e5a5c81b50b68596663c7c1a9df202e1ee518850dd4858c903475f5fcbead7367a8171bf189795442fecb7d52c1f43e8aabc4c4811eaabad46cd07f32cf969824e2da38c",
            set.lockPayloadHex,
        )
        // The schedule flag (A6) passes through when it is on.
        val withSchedule = LockFrames.setAutoLock(admin, sn, true, 90, 0x0016, 0x0007, 1_700_000_003, 5, schedule = true)
        val p = LockFrames.decrypt(withSchedule.lockPayloadHex, withSchedule.keyTime, admin, sn)
        val r = LockFrames.parseReply(byteArrayOf(0) + p)
        assertArrayEquals(byteArrayOf(1), r.fields[0xA6])
        assertArrayEquals(byteArrayOf(90, 0), r.fields[0xA5])
    }

    @Test fun replyFromTheLock() {
        val hex = "ff093a000300024835ebf99c002f4815e00ac89526b52bc3d01ce262974c57621026528d804fc8a2d01b4c6181b908b3a65298dd96171e9516a6"
        val keyTime = LockFrames.replyKeyTime("6553F163")!!
        assertEquals(1_700_000_099L, keyTime)
        val r = LockFrames.parseReply(LockFrames.decrypt(hex, keyTime, admin, sn))
        assertEquals(0, r.status)
        val a = LockFrames.autoLock(r)
        assertTrue(a.enabled)
        assertEquals(60, a.delaySeconds)
        assertFalse(a.schedule)
        assertEquals(22, a.a7) // [22, 0] as u16 LE
        assertEquals(7, a.a8)
        // A damaged frame is refused (checksum).
        val bad = hex.substring(0, hex.length - 2) + "00"
        assertTrue(runCatching { LockFrames.decrypt(bad, keyTime, admin, sn) }.isFailure)
        assertEquals(1_700_000_099L, LockFrames.replyKeyTime(1_700_000_099L))
        assertNull(LockFrames.replyKeyTime(null))
    }

    @Test fun envelopes() {
        val f = LockFrames.onOff(id, lock = true, unixSec = 1_700_000_000, nonce = 42)
        assertEquals(
            "{\"cmd\":1940,\"payload\":{\"apiCommand\":6018,\"lock_payload\":\"${f.lockPayloadHex}\",\"seq_num\":1700000000,\"time\":1700000042}}",
            jsonString(linkedMapOf("cmd" to 1940, "payload" to f.envelopePayload())),
        )
    }

    @Test fun stateAndNames() {
        assertEquals(true, LockFrames.lockedFromParam("4"))
        assertEquals(false, LockFrames.lockedFromParam(" 3"))
        assertNull(LockFrames.lockedFromParam("1"))
        assertNull(LockFrames.lockedFromParam(null))
        assertEquals(true, LockFrames.lockedFromPush(264))
        assertEquals(false, LockFrames.lockedFromPush(261))
        assertEquals(false, LockFrames.lockedFromPush(269))
        assertNull(LockFrames.lockedFromPush(513))
        assertEquals("Jos", LockFrames.cleanUsername("", "José"))
        assertEquals("eufyX", LockFrames.cleanUsername(null, "   "))
        assertTrue(runCatching { LockFrames.Identity(admin, "003", "x", sn) }.isFailure) // odd-length hex
    }

    @Test fun rsaGatewayKey() {
        val g = java.security.KeyPairGenerator.getInstance("RSA").apply { initialize(1024) }.generateKeyPair()
        val session = ByteArray(16) { (it * 7 + 1).toByte() }
        val enc = javax.crypto.Cipher.getInstance("RSA/ECB/PKCS1Padding").apply { init(javax.crypto.Cipher.ENCRYPT_MODE, g.public) }.doFinal(session)
        val gw = byteArrayOf(5, 0, 0, 0) + enc
        val pkcs8 = g.private.encoded
        val pem = "-----BEGIN PRIVATE KEY-----\n" + java.util.Base64.getMimeEncoder().encodeToString(pkcs8) + "\n-----END PRIVATE KEY-----"
        assertArrayEquals(session, GatewayRsa.sessionKey(gw, GatewayRsa.privateKey(pem)))
        // A PKCS#1 key ("RSA PRIVATE KEY") is wrapped back into the same PKCS#8.
        val algId = "300d06092a864886f70d0101010500".unhex()
        var at = -1
        for (i in 0 until pkcs8.size - algId.size) if (pkcs8.copyOfRange(i, i + algId.size).contentEquals(algId)) { at = i + algId.size; break }
        assertEquals(0x04, pkcs8[at].toInt() and 0xff)
        val lenBytes = (pkcs8[at + 1].toInt() and 0x7f)
        val len = (0 until lenBytes).fold(0) { acc, i -> (acc shl 8) or (pkcs8[at + 2 + i].toInt() and 0xff) }
        val inner = pkcs8.copyOfRange(at + 2 + lenBytes, at + 2 + lenBytes + len)
        assertArrayEquals(pkcs8, GatewayRsa.wrapPkcs1(inner))
        val pem1 = "-----BEGIN RSA PRIVATE KEY-----\n" + java.util.Base64.getMimeEncoder().encodeToString(inner) + "\n-----END RSA PRIVATE KEY-----"
        assertArrayEquals(session, GatewayRsa.sessionKey(gw, GatewayRsa.privateKey(pem1)))
        // Not type 2 / short separator / wrong length: no key.
        assertNull(GatewayRsa.unpadType2(byteArrayOf(0, 1) + ByteArray(30) { 1 }))
        assertNull(GatewayRsa.unpadType2(byteArrayOf(0, 2, 1, 1, 0) + ByteArray(16)))
        assertNull(GatewayRsa.unpadType2(byteArrayOf(0, 2) + ByteArray(10) { 9 } + byteArrayOf(0) + ByteArray(15)))
    }
}
