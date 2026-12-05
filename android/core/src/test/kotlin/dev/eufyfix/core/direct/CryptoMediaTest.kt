package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.VideoCodec
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** ECIES / media vectors from the SDK (tools/vectors.mjs): fixed fake keys, synthetic frames. */
class CryptoMediaTest {
    private val peerPriv = Crypto.ecPrivate("07".repeat(32).unhex())
    private val envelope = (
        "027135fa4fd93a09dce98bbf681b4bfcf50e7c0d6354e62afb0bff2a3429617865" +
            "03030303030303030303030303030303" +
            "017d181b97c7d480ef43dbaaf638bba40da86156614f491b53adea2e7369440e93ec658160d496d5da5511d1896b8663" +
            "66c9f64e309e36cab94aed031d4763ca4c1f46654f24a325c4aac55b82d0c525"
        ).unhex()
    private val mediaKey = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff".unhex()

    @Test fun eciesUnwrapSdkEnvelope() {
        // Exercises compressed-point decoding, the eufy KDF, the HMAC check and PKCS#7 removal.
        assertEquals(129, envelope.size)
        assertArrayEquals(mediaKey, Crypto.eciesUnwrap(envelope, 0, envelope.size, peerPriv, verifyHmac = true, pkcs7 = true))
        val bad = envelope.copyOf().also { it[100] = (it[100].toInt() xor 1).toByte() }
        assertNull(Crypto.eciesUnwrap(bad, 0, bad.size, peerPriv, verifyHmac = true, pkcs7 = true))
    }

    @Test fun level2KeyFromGatewayInfo() {
        val gw = "8b000000".unhex() + envelope
        assertEquals(0x8b, gw.u16le(0))
        assertArrayEquals(mediaKey, Crypto.eciesUnwrap(gw, 4, 129, peerPriv)!!.copyOf(32))
    }

    @Test fun eciesRoundTrip() {
        val peer = Crypto.generateEc()
        val env = Crypto.eciesWrap(mediaKey, peer.publicKey)
        assertEquals(129, env.size)
        assertArrayEquals(mediaKey, Crypto.eciesUnwrap(env, 0, env.size, peer.privateKey, verifyHmac = true, pkcs7 = true))
    }

    @Test fun gcmRoundTrip() {
        val nonce = Crypto.randomBytes(12)
        val (tag, ct) = Crypto.gcmSeal(mediaKey, nonce, P2PSession.GCM_AAD, "hello".toByteArray())
        val frame = tag + nonce + ByteArray(4) + ct
        assertEquals("hello", String(Crypto.gcmOpen(mediaKey, frame, 16, P2PSession.GCM_AAD, frame, 0, frame, 32, ct.size)!!))
    }

    @Test fun hb3KeyframeDecodes() {
        val frame = (
            "bf00000001004d000000800ae00bf60d1a3fa2010000" + envelope.hex() +
                "c150f76e89349d848f6a90e6fbf1e321" + "050505050505050505050505" +
                "28f1a056bf1f64bbe3b7d446cab44938502a8b55a096f84d8c885ed41a4dfd43a74a"
            ).unhex()
        assertTrue(VideoHeader.keyframe(frame))
        assertEquals(2688, VideoHeader.width(frame))
        assertEquals(3040, VideoHeader.height(frame))
        assertEquals(1796355001846L, VideoHeader.stamp48(frame))
        val d = VideoFrameDecoder(peerPriv)
        assertEquals("00000001400c01ffff016000000300b0000003000003005dac0900000001aabbccdd", d.decode(frame)!!.hex())
        assertArrayEquals(mediaKey, d.mediaKey)
    }

    @Test fun assemblerJoinsSplitUnits() {
        val pieces = listOf(
            "1000000001000900000000000000e80300000000000000000001656565656565656565656565",
            "0500000001000900000000000000e8030000000000006666666666",
            "0600000000000a000000000000002a04000000000000000001410000",
        ).map { it.unhex() }
        val a = AccessUnitAssembler(16)
        val units = pieces.mapNotNull { p -> a.push(p) { it.copyOfRange(22, 22 + VideoHeader.payloadLength(it)) } }
        assertEquals(2, units.size)
        assertTrue(units[0].keyframe)
        assertEquals("000000016565656565656565656565656666666666", units[0].data.hex())
        assertFalse(units[1].keyframe)
        assertEquals("000001410000", units[1].data.hex())
        // A unit whose tail never arrives is dropped when the next unit begins.
        var dropped = 0
        val b = AccessUnitAssembler(16) { dropped++ }
        assertNull(b.push(pieces[0]) { it.copyOfRange(22, 38) })
        assertNotNull(b.push(pieces[2]) { it.copyOfRange(22, 28) })
        assertEquals(1, dropped)
    }

    @Test fun spsGeometryAndParamSets() {
        // SPS of ffmpeg testsrc encodes (libx264 960x1080, libx265 2688x3040).
        val avc = "67f40020919b281e0113f1380880000003008000000f078c18cb".unhex()
        val hevc = "4201010408000003009e0800000300009690002a04005f0b2cacd24995e02dc08080010000030001000003000f08".unhex()
        assertEquals(960 to 1080, AnnexB.geometry(VideoCodec.H264, avc))
        assertEquals(2688 to 3040, AnnexB.geometry(VideoCodec.H265, hevc))
        val unit = "00000001".unhex() + avc + "0000000168ce3880".unhex() + "0000000165888400".unhex()
        assertEquals(VideoCodec.H264, AnnexB.sniffCodec(unit))
        assertTrue(AnnexB.hasIdr(unit, VideoCodec.H264))
        val sets = AnnexB.paramSets(unit)!!
        assertArrayEquals(avc, sets.sps[0])
        assertEquals("68ce3880", sets.pps[0].hex())
        assertEquals("00000001" + avc.hex() + "0000000168ce3880" + "0000000141", AnnexB.prefix(sets, "0000000141".unhex()).hex())
    }

    @Test fun audioCodecIds() {
        assertEquals(AudioCodec.AAC_LC, Audio.codecOf(ByteArray(16)))
        assertEquals(AudioCodec.AAC_ELD, Audio.codecOf(ByteArray(16).also { it[5] = 7 }))
        assertEquals(AudioCodec.G711A, Audio.codecOf(ByteArray(16).also { it[5] = 2 }))
        assertEquals("f8f03000", Audio.AAC_ELD_ASC.hex())
    }
}
