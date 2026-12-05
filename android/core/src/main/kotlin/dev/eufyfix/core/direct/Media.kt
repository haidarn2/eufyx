package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.VideoCodec
import java.security.PrivateKey
import javax.crypto.Cipher

/**
 * Media framing shared by live, 24/7 playback and recording download (SDK `p2p/video.js`, `annexb.js`,
 * `audio-frame.js`, index.js ~19886–20390).
 *
 * Video frame (CMD 1300): a 22-byte header `[payloadLength u32][flags u8 (bit0 keyframe)][?][sequence u16]
 * [?2][width i16][height i16][timestamp: u32, or 6-byte epoch ms on HomeBase 3][?2]` then the body. On a HomeBase 3
 * live stream a keyframe carries a 129-byte ECIES envelope (our P-256 key) holding the 32-byte media key; every
 * frame body is AES-256-GCM (`tag @151`, `nonce @167`, ciphertext from 179, AAD "eufy security").
 * Audio frame (CMD 1301): a 16-byte header (`[len u32]`, codec id @5: 0 AAC-LC/ADTS, 2 G.711 A-law, 7 AAC-ELD),
 * sealed as `[tag 16 @16][nonce 12 @32][ciphertext @44]` with the same media key when the stream is encrypted.
 */
internal object VideoHeader {
    const val LEN = 22
    fun payloadLength(b: ByteArray) = b.u32le(0).toInt()
    fun keyframe(b: ByteArray) = (b[4].toInt() and 1) == 1
    fun sequence(b: ByteArray) = b.u16le(6)
    fun width(b: ByteArray) = b.i16le(10)
    fun height(b: ByteArray) = b.i16le(12)
    fun timestamp32(b: ByteArray) = b.u32le(14)
    /** The HomeBase 3's 6-byte stamp at offset 14: epoch milliseconds. */
    fun stamp48(b: ByteArray) = b.uleN(14, 6)
}

internal class VideoFrameDecoder(private val eccPrivate: PrivateKey) {
    var mediaKey: ByteArray? = null
        private set
    private val gcm: Cipher = Cipher.getInstance("AES/GCM/NoPadding")

    /** Decrypted Annex-B body of one frame, or null when it can't be opened (no key yet, bad tag). */
    fun decode(p: ByteArray): ByteArray? {
        if (p.size < VideoHeader.LEN) return null
        if (VideoHeader.keyframe(p)) {
            if (p.size < 22 + 129) return null
            val key = Crypto.eciesUnwrap(p, 22, 129, eccPrivate, verifyHmac = true, pkcs7 = true)
            if (key == null || key.size != 32) return null
            mediaKey = key
        }
        val key = mediaKey ?: return null
        if (p.size < 179) return null
        return Crypto.gcmOpen(key, p, 167, P2PSession.GCM_AAD, p, 151, p, 179, p.size - 179, gcm)
    }

    fun openAudio(frame: ByteArray): ByteArray? {
        val key = mediaKey ?: return null
        if (!Audio.isSealed(frame)) return null
        val n = frame.u32le(0).toInt()
        return Crypto.gcmOpen(key, frame, 32, P2PSession.GCM_AAD, frame, 16, frame, 44, n, gcm)
    }
}

internal object Audio {
    const val HEADER = 16
    fun codecOf(frame: ByteArray): AudioCodec? = if (frame.size <= 5) null else when (frame.u8(5)) {
        0 -> AudioCodec.AAC_LC
        2 -> AudioCodec.G711A
        7 -> AudioCodec.AAC_ELD
        else -> null
    }

    fun isSealed(frame: ByteArray): Boolean = frame.size >= 44 && frame.size.toLong() >= 44 + frame.u32le(0)

    /** The AudioSpecificConfig eufy's AAC-ELD needs (SDK `AAC_ELD_AUDIO_SPECIFIC_CONFIG`): 16 kHz mono, 480 samples. */
    val AAC_ELD_ASC: ByteArray = "f8f03000".unhex()
}

/** One complete video access unit. */
internal class AccessUnit(val keyframe: Boolean, val width: Int, val height: Int, val timestamp32: Long, val stamp48: Long, val data: ByteArray)

/**
 * Joins a unit the station split into fixed-size pieces (each piece's `payloadLength` equals `chunkBytes`; the last
 * is shorter) — 64,000 bytes on a HomeBase 2, 409,600 on a HomeBase 3 (measured on 24/7 channel 101), and reports
 * a unit whose tail never arrived (SDK `AccessUnitAssembler`).
 */
internal class AccessUnitAssembler(private val chunkSizes: IntArray, private val onDropped: (() -> Unit)? = null) {
    constructor(chunkBytes: Int, onDropped: (() -> Unit)? = null) : this(intArrayOf(chunkBytes), onDropped)

    private var openHeader: ByteArray? = null
    private val chunks = ArrayList<ByteArray>()
    private var carried = 0

    /** `decode` turns the frame (header included) into its clear Annex-B body. */
    fun push(frame: ByteArray, decode: (ByteArray) -> ByteArray?): AccessUnit? {
        if (frame.size < VideoHeader.LEN) { discard(); return null }
        val body = decode(frame)
        if (body == null || body.isEmpty()) { discard(); return null }
        val full = VideoHeader.payloadLength(frame).let { n -> chunkSizes.any { it == n } }
        val open = openHeader
        if (open != null && sameUnit(open, frame) && !beginsAccessUnit(body)) {
            chunks += body; carried += body.size
            if (full) return null
            val data = ByteArray(carried)
            var o = 0
            for (c in chunks) { System.arraycopy(c, 0, data, o, c.size); o += c.size }
            openHeader = null; chunks.clear(); carried = 0
            return unitOf(open, data)
        }
        discard()
        if (!beginsAccessUnit(body)) return null
        if (full) {
            openHeader = frame.copyOf(VideoHeader.LEN); chunks += body; carried = body.size
            return null
        }
        return unitOf(frame, body)
    }

    fun discard() {
        if (openHeader == null) return
        openHeader = null; chunks.clear(); carried = 0
        onDropped?.invoke()
    }

    private fun sameUnit(open: ByteArray, next: ByteArray): Boolean =
        VideoHeader.sequence(next) == VideoHeader.sequence(open) &&
            ((VideoHeader.timestamp32(next) - VideoHeader.timestamp32(open)) and 0xffffffffL) <= 100

    private fun unitOf(header: ByteArray, data: ByteArray): AccessUnit {
        val key = VideoHeader.keyframe(header)
        val codec = if (key) null else AnnexB.sniffCodec(data)
        return AccessUnit(
            keyframe = key || (codec != null && AnnexB.hasIdr(data, codec)),
            width = VideoHeader.width(header), height = VideoHeader.height(header),
            timestamp32 = VideoHeader.timestamp32(header), stamp48 = VideoHeader.stamp48(header), data = data,
        )
    }

    companion object {
        const val HB2_CHUNK = 64_000
        const val HB3_CHUNK = 409_600

        fun beginsAccessUnit(b: ByteArray): Boolean =
            b.size >= 4 && b[0] == 0.toByte() && b[1] == 0.toByte() && (b[2] == 1.toByte() || (b[2] == 0.toByte() && b[3] == 1.toByte()))
    }
}

internal object AnnexB {
    /** Offsets of NAL payloads (just after each 00 00 01 / 00 00 00 01 start code). */
    fun nalStarts(b: ByteArray, limit: Int = b.size): IntArray {
        val out = ArrayList<Int>()
        var i = 0
        val n = minOf(limit, b.size)
        while (i + 3 < n) {
            if (b[i] == 0.toByte() && b[i + 1] == 0.toByte()) {
                if (b[i + 2] == 1.toByte()) { out += i + 3; i += 3; continue }
                if (i + 4 < n && b[i + 2] == 0.toByte() && b[i + 3] == 1.toByte()) { out += i + 4; i += 4; continue }
            }
            i++
        }
        return out.toIntArray()
    }

    fun sniffCodec(b: ByteArray): VideoCodec? {
        for (p in nalStarts(b, minOf(b.size, 128))) {
            if (p > 64) break
            val x = b.u8(p)
            val hevc = (x shr 1) and 63
            if (hevc == 32 || hevc == 33 || hevc == 34) return VideoCodec.H265
            val avc = x and 31
            if (avc == 7 || avc == 8) return VideoCodec.H264
        }
        return null
    }

    fun hasIdr(b: ByteArray, codec: VideoCodec): Boolean {
        for (p in nalStarts(b)) {
            val x = b.u8(p)
            if (codec == VideoCodec.H265) {
                val t = (x shr 1) and 63
                if (t == 19 || t == 20) return true
            } else if ((x and 31) == 5) return true
        }
        return false
    }

    private fun startCodeBegin(b: ByteArray, payloadOff: Int): Int {
        val three = payloadOff - 3
        return if (three >= 1 && b[three - 1] == 0.toByte()) three - 1 else three
    }

    class ParamSets(val codec: VideoCodec, val vps: List<ByteArray>, val sps: List<ByteArray>, val pps: List<ByteArray>)

    /** VPS/SPS/PPS NAL units (without start codes) found in a unit. Only the leading NALs are scanned. */
    fun paramSets(b: ByteArray): ParamSets? {
        val codec = sniffCodec(b) ?: return null
        val starts = nalStarts(b, minOf(b.size, 4096))
        val vps = ArrayList<ByteArray>(); val sps = ArrayList<ByteArray>(); val pps = ArrayList<ByteArray>()
        for (k in starts.indices) {
            val s = starts[k]
            val e = if (k + 1 < starts.size) startCodeBegin(b, starts[k + 1]) else break
            if (e <= s) continue
            val x = b.u8(s)
            if (codec == VideoCodec.H265) {
                when ((x shr 1) and 63) { 32 -> vps += b.copyOfRange(s, e); 33 -> sps += b.copyOfRange(s, e); 34 -> pps += b.copyOfRange(s, e) }
            } else when (x and 31) { 7 -> sps += b.copyOfRange(s, e); 8 -> pps += b.copyOfRange(s, e) }
        }
        if (sps.isEmpty() && pps.isEmpty()) return null
        return ParamSets(codec, vps, sps, pps)
    }

    /** Prefix parameter sets (with 4-byte start codes) to a unit. */
    fun prefix(sets: ParamSets, unit: ByteArray): ByteArray {
        val all = sets.vps + sets.sps + sets.pps
        var n = unit.size
        for (x in all) n += 4 + x.size
        val out = ByteArray(n)
        var o = 0
        for (x in all) { out[o + 3] = 1; o += 4; System.arraycopy(x, 0, out, o, x.size); o += x.size }
        System.arraycopy(unit, 0, out, o, unit.size)
        return out
    }

    /** Displayed size from an SPS (H.264 or H.265), or null. */
    fun geometry(codec: VideoCodec, sps: ByteArray): Pair<Int, Int>? = try {
        if (codec == VideoCodec.H264) h264Geometry(sps) else h265Geometry(sps)
    } catch (e: Exception) {
        null
    }

    private class Rbsp(nal: ByteArray, headerBytes: Int) {
        private val bytes: ByteArray
        private var bit = 0
        init {
            val out = java.io.ByteArrayOutputStream(nal.size)
            var z = 0
            for (i in headerBytes until nal.size) {
                val x = nal[i].toInt() and 0xff
                if (x == 3 && z >= 2) { z = 0; continue }
                z = if (x == 0) z + 1 else 0
                out.write(x)
            }
            bytes = out.toByteArray()
        }
        fun u(n: Int): Int {
            var v = 0
            repeat(n) {
                val idx = bit shr 3
                if (idx >= bytes.size) throw IllegalStateException("short SPS")
                v = (v shl 1) or ((bytes[idx].toInt() shr (7 - (bit and 7))) and 1)
                bit++
            }
            return v
        }
        fun skip(n: Int) { repeat(n) { u(1) } }
        fun ue(): Int {
            var zeros = 0
            while (u(1) == 0) if (++zeros > 31) throw IllegalStateException("bad ue")
            return if (zeros == 0) 0 else (1 shl zeros) - 1 + u(zeros)
        }
        fun se(): Int { val c = ue(); return if (c % 2 == 0) -(c / 2) else (c + 1) / 2 }
        fun scalingList(n: Int) { var next = 8; var i = 0; while (i < n && next != 0) { next = (next + se() + 256) % 256; i++ } }
    }

    private val H264_CHROMA_PROFILES = setOf(100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135, 144)
    private val SUB = mapOf(0 to (1 to 1), 1 to (2 to 2), 2 to (2 to 1), 3 to (1 to 1))

    private fun h264Geometry(sps: ByteArray): Pair<Int, Int>? {
        val r = Rbsp(sps, 1)
        val profile = r.u(8); r.u(8); r.u(8); r.ue()
        var chroma = 1
        var separate = false
        if (profile in H264_CHROMA_PROFILES) {
            chroma = r.ue()
            if (chroma == 3) separate = r.u(1) == 1
            r.ue(); r.ue(); r.u(1)
            if (r.u(1) == 1) for (i in 0 until if (chroma != 3) 8 else 12) if (r.u(1) == 1) r.scalingList(if (i < 6) 16 else 64)
        }
        r.ue()
        val pocType = r.ue()
        if (pocType == 0) r.ue() else if (pocType == 1) { r.u(1); r.se(); r.se(); val c = r.ue(); repeat(c) { r.se() } }
        r.ue(); r.u(1)
        val wMbs = r.ue() + 1
        val hMap = r.ue() + 1
        val frameMbsOnly = r.u(1) == 1
        if (!frameMbsOnly) r.u(1)
        r.u(1)
        var cl = 0; var cr = 0; var ct = 0; var cb = 0
        if (r.u(1) == 1) { cl = r.ue(); cr = r.ue(); ct = r.ue(); cb = r.ue() }
        val (sw, sh) = SUB[if (separate) 0 else chroma] ?: return null
        val ff = if (frameMbsOnly) 1 else 2
        return (wMbs * 16 - sw * (cl + cr)) to (ff * hMap * 16 - sh * ff * (ct + cb))
    }

    private fun h265Geometry(sps: ByteArray): Pair<Int, Int>? {
        val r = Rbsp(sps, 2)
        r.u(4)
        val maxSub = r.u(3)
        r.u(1)
        r.skip(32); r.skip(32); r.skip(24); r.u(8)
        val pp = BooleanArray(maxSub); val lp = BooleanArray(maxSub)
        for (i in 0 until maxSub) { pp[i] = r.u(1) == 1; lp[i] = r.u(1) == 1 }
        if (maxSub > 0) for (i in maxSub until 8) r.u(2)
        for (i in 0 until maxSub) { if (pp[i]) { r.skip(32); r.skip(32); r.skip(24) }; if (lp[i]) r.u(8) }
        r.ue()
        val chroma = r.ue()
        if (chroma == 3) r.u(1)
        val w = r.ue(); val h = r.ue()
        var cl = 0; var cr = 0; var ct = 0; var cb = 0
        if (r.u(1) == 1) { cl = r.ue(); cr = r.ue(); ct = r.ue(); cb = r.ue() }
        val (sw, sh) = SUB[chroma] ?: return null
        return (w - sw * (cl + cr)) to (h - sh * (ct + cb))
    }
}
