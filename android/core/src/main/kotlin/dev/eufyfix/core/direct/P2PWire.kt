package dev.eufyfix.core.direct

/**
 * P2P datagram and command framing (SDK `p2p/codec.js`, index.js ~16114–16480). Pure functions, unit-tested.
 *
 * Datagram: `[0xF1, type][len u16 BE][payload]`. A DATA payload is `[0xD1, dataType][seq u16 BE]` then one or more
 * frames `"XZYH"[cmd u16 LE][len u32 LE][version][?][channel][signCode][type][?]` + body (16-byte frame header).
 * Outbound command bodies are `[len u16 LE][0 0][magic 2][channel][signCode][streamId][0]` + data.
 */
internal object P2PWire {
    val MAGIC = "XZYH".toByteArray()

    // Request message types
    val LOCAL_LOOKUP = byteArrayOf(0xF1.toByte(), 0x30)
    val CHECK_CAM = byteArrayOf(0xF1.toByte(), 0x41)
    val PING = byteArrayOf(0xF1.toByte(), 0xE0.toByte())
    val PONG = byteArrayOf(0xF1.toByte(), 0xE1.toByte())
    val DATA = byteArrayOf(0xF1.toByte(), 0xD0.toByte())
    val ACK = byteArrayOf(0xF1.toByte(), 0xD1.toByte())
    val END = byteArrayOf(0xF1.toByte(), 0xF0.toByte())

    // Response message types (second byte)
    const val R_LOCAL_LOOKUP_RESP = 0x41
    const val R_LOOKUP_ADDR = 0x40
    const val R_CAM_ID = 0x42
    const val R_CAM_ADDR = 0x43
    const val R_PING = 0xE0
    const val R_PONG = 0xE1
    const val R_DATA = 0xD0
    const val R_ACK = 0xD1
    const val R_END = 0xF0

    const val DT_DATA = 0
    const val DT_VIDEO = 1
    const val DT_CONTROL = 2
    const val DT_BINARY = 3

    const val LOCAL_LOOKUP_PORT = 32108
    const val FRAME_HEADER = 16

    fun frameMessage(type: ByteArray, payload: ByteArray? = null): ByteArray {
        val n = payload?.size ?: 0
        val out = ByteArray(4 + n)
        out[0] = type[0]; out[1] = type[1]; out.put16be(2, n)
        if (payload != null) System.arraycopy(payload, 0, out, 4, n)
        return out
    }

    /** The 16-byte padded-string form the device id and paths use. */
    fun stringWithLength(s: String, chunk: Int = 128): ByteArray {
        val b = s.toByteArray()
        val size = if (b.size < chunk) chunk else (b.size + chunk - 1) / chunk * chunk
        return b.copyOf(size)
    }

    /** "ABCDEFG-123456-XYZAB" → [prefix pad 8][number u32 BE][suffix pad 8]. */
    fun p2pDidToBuffer(did: String): ByteArray {
        val a = did.split("-")
        val out = ByteArray(20)
        System.arraycopy(stringWithLength(a[0], 8), 0, out, 0, 8)
        out.put32be(8, a[1].toLong())
        System.arraycopy(stringWithLength(a[2], 8), 0, out, 12, 8)
        return out
    }

    fun checkCamPayload(did: String): ByteArray = p2pDidToBuffer(did) + byteArrayOf(0, 0, 0)

    /** The level-1 (AES-128-ECB) key: the station serial's last 7 chars + 9 chars of the DID from its first '-'. */
    fun level1Key(stationSn: String, did: String): ByteArray {
        val i = did.indexOf('-')
        return (stationSn.takeLast(7) + did.substring(i, minOf(did.length, i + 9))).toByteArray()
    }

    fun commandHeader(seq: Int, commandType: Int, dataType: Int = DT_DATA): ByteArray {
        val h = ByteArray(10)
        h[0] = 0xD1.toByte(); h[1] = dataType.toByte(); h.put16be(2, seq)
        System.arraycopy(MAGIC, 0, h, 4, 4)
        h.put16le(8, commandType)
        return h
    }

    fun rawCommandPayload(data: ByteArray, channel: Int, signCode: Int = 0, magic0: Int = 1, magic1: Int = 0, streamId: Int = 0): ByteArray {
        val out = ByteArray(10 + data.size)
        out.put16le(0, data.size)
        out[4] = magic0.toByte(); out[5] = magic1.toByte()
        out[6] = channel.toByte(); out[7] = signCode.toByte()
        out[8] = streamId.toByte()
        System.arraycopy(data, 0, out, 10, data.size)
        return out
    }

    fun voidCommandPayload(channel: Int = 255): ByteArray = byteArrayOf(0, 0, 0, 0, 1, 0, channel.toByte(), 0, 0, 0)

    /** A string payload, AES-128-ECB (level 1) when `key` is given. */
    fun stringCommandPayload(value: String, channel: Int, key: ByteArray?, encType: Int = 1): ByteArray {
        val raw = value.toByteArray()
        val data = if (key != null) Crypto.aesEcb(true, key, Crypto.zeroPad16(raw)) else raw
        return rawCommandPayload(data, channel, if (key != null) encType else 0)
    }

    fun intStringCommandPayload(value: Int, valueSub: Int, str: String, channel: Int, key: ByteArray?, encType: Int = 1): ByteArray {
        val body = ByteArray(8).also { it.put32le(0, valueSub.toLong() and 0xffffffffL); it.put32le(4, value.toLong() and 0xffffffffL) } +
            (if (str.isEmpty()) ByteArray(0) else stringWithLength(str))
        val data = if (key != null) Crypto.aesEcb(true, key, Crypto.zeroPad16(body)) else body
        return rawCommandPayload(data, channel, if (key != null) encType else 0)
    }

    fun stringPairCommandPayload(a: String, b: String, channel: Int, key: ByteArray?, encType: Int = 1): ByteArray {
        val body = ByteArray(5) + stringWithLength(a) + stringWithLength(b)
        val data = if (key != null) Crypto.aesEcb(true, key, Crypto.zeroPad16(body)) else body
        return rawCommandPayload(data, channel, if (key != null) encType else 0)
    }

    /** `[channel u32?][value u32][account_id → 128]` (SDK `buildDirectBinaryBody`). */
    fun directBinaryBody(value: Int, accountId: String, channel: Int?): ByteArray {
        require(accountId.isNotEmpty()) { "control command requires a non-empty account_id" }
        val off = if (channel != null) 4 else 0
        val body = ByteArray(off + 4 + 128)
        if (channel != null) body.put32le(0, channel.toLong())
        body.put32le(off, value.toLong() and 0xffffffffL)
        val a = accountId.take(128).toByteArray(Charsets.US_ASCII)
        System.arraycopy(a, 0, body, off + 4, a.size)
        return body
    }

    fun ackPayload(dataType: Int, seq: Int): ByteArray = byteArrayOf(0xD1.toByte(), dataType.toByte(), 0, 1, (seq ushr 8).toByte(), seq.toByte())

    class FrameHeader(val commandId: Int, val bytesToRead: Int, val version: Int, val channel: Int, val signCode: Int, val type: Int)

    fun parseFrameHeader(b: ByteArray, off: Int): FrameHeader = FrameHeader(
        commandId = b.u16le(off + 4),
        bytesToRead = b.u32le(off + 6).toInt(),
        version = b.u8(off + 10),
        channel = b.u8(off + 12),
        signCode = b.u8(off + 13),
        type = b.u8(off + 14),
    )

    fun isFrameStart(b: ByteArray, off: Int, len: Int): Boolean =
        len >= 4 && b[off] == MAGIC[0] && b[off + 1] == MAGIC[1] && b[off + 2] == MAGIC[2] && b[off + 3] == MAGIC[3]

    /** True when the (short) bytes are a prefix of "XZYH" — a frame header cut by the datagram boundary. */
    fun isMagicPrefix(b: ByteArray, off: Int, len: Int): Boolean {
        for (i in 0 until minOf(len, 4)) if (b[off + i] != MAGIC[i]) return false
        return true
    }
}

/** Command ids used here (SDK `CommandType` / `P2P_ENVELOPE`). */
internal object Cmd {
    const val START_REALTIME_MEDIA = 1003
    const val STOP_REALTIME_MEDIA = 1004
    const val DOWNLOAD_VIDEO = 1024
    const val GATEWAYINFO = 1100
    const val CAMERA_INFO = 1103
    const val STREAM_KEEPALIVE = 1139
    const val GET_DEVICE_PING = 1152
    const val VIDEO_FRAME = 1300
    const val AUDIO_FRAME = 1301
    const val DOWNLOAD_FINISH = 1304
    const val DATABASE = 1306
    const val DATABASE_IMAGE = 1308
    const val SET_PAYLOAD = 1350
    const val NOTIFY_PAYLOAD = 1351
    const val CONTROL_PAYLOAD = 1700
    const val START_LIVE = 1000
}
