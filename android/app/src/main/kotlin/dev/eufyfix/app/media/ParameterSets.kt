package dev.eufyfix.app.media

import dev.eufyfix.core.api.VideoCodec

/** Annex-B helpers: pull the parameter sets out of a keyframe for MediaCodec's codec-specific data. */
object ParameterSets {
    private val START = byteArrayOf(0, 0, 0, 1)

    /** (offset, length) of each NAL payload (after its start code). */
    fun nals(au: ByteArray, limit: Int = au.size): List<IntArray> {
        val out = ArrayList<IntArray>(8)
        var i = 0
        var start = -1
        while (i + 3 <= limit) {
            if (au[i].toInt() == 0 && au[i + 1].toInt() == 0 && au[i + 2].toInt() == 1) {
                if (start >= 0) {
                    var end = i
                    if (end > start && au[end - 1].toInt() == 0) end-- // 4-byte start code
                    out += intArrayOf(start, end - start)
                }
                start = i + 3
                i += 3
                continue
            }
            i++
        }
        if (start in 0 until limit) out += intArrayOf(start, limit - start)
        return out
    }

    fun nalType(codec: VideoCodec, first: Byte): Int =
        if (codec == VideoCodec.H265) (first.toInt() shr 1) and 0x3f else first.toInt() and 0x1f

    /**
     * csd buffers for MediaFormat: H.265 → [VPS+SPS+PPS]; H.264 → [SPS, PPS]. Each NAL keeps a start code.
     * Empty if the keyframe carries none (the decoder then reads them in-band).
     */
    fun csd(codec: VideoCodec, au: ByteArray): List<ByteArray> {
        // Parameter sets sit at the front of the unit; don't scan a whole 4K picture for them.
        val all = nals(au, minOf(au.size, 4096))
        fun withStart(n: IntArray) = START + au.copyOfRange(n[0], n[0] + n[1])
        return if (codec == VideoCodec.H265) {
            val ps = all.filter { it[1] > 0 && nalType(codec, au[it[0]]) in 32..34 }
            if (ps.isEmpty()) emptyList() else listOf(ps.fold(ByteArray(0)) { acc, n -> acc + withStart(n) })
        } else {
            val sps = all.firstOrNull { it[1] > 0 && nalType(codec, au[it[0]]) == 7 }
            val pps = all.firstOrNull { it[1] > 0 && nalType(codec, au[it[0]]) == 8 }
            if (sps == null || pps == null) emptyList() else listOf(withStart(sps), withStart(pps))
        }
    }
}
