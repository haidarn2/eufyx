package dev.eufyfix.core.direct

/**
 * The `ff09` frame a eufy smart lock takes inside the `1940` TRANSFER_PAYLOAD pass-through (SDK
 * `transport/ff09.ts`: `buildFf09Frame`, `buildFf09QueryFrame`, `buildFf09SettingsFrame`, `decryptFf09Frame`,
 * `parseFf09SettingsResponse`; eufy's T8506 plugin builds the same TLV in `getOperateLockBlePayloadData`).
 *
 * Frame: `ff 09 | size u16 LE | 03 00 02 | u16 BE (0x4000 | code) | ciphertext | xor of every byte before`.
 * Plaintext: TLV fields tagged 0xA1, 0xA2, … (`tag | len | bytes`), zero-padded to 16 bytes, then AES-128-CBC with
 * PKCS#7 (so a full padding block follows). Key = ASCII(last 12 chars of the owner's admin id) ‖ u32 BE(keyTime);
 * IV = the lock's serial, zero-padded to 16. keyTime = unix seconds OR a small random nonce (as the app does); it
 * travels in the clear as the envelope's `time` so the lock can derive the same key.
 *
 * Pure functions: unit-tested against vectors produced by the SDK's own code with dummy keys.
 */
internal object LockFrames {
    /** Envelope `apiCommand`s. */
    const val API_ON_OFF = 6018
    const val API_GET_SETTINGS = 6016
    const val API_SET_SETTINGS = 6015

    /** Inner frame codes. */
    const val CODE_ON_OFF = 35
    const val CODE_GET_SETTINGS = 53
    const val CODE_SET_SETTINGS = 52

    /** The P2P command the frame rides in (inside a 1350 SET_PAYLOAD envelope). */
    const val CMD_TRANSFER_PAYLOAD = 1940

    class Frame(val apiCommand: Int, val lockPayloadHex: String, val keyTime: Long, val seqNum: Long) {
        /** The envelope's `payload` object, keys in the SDK's order (`ff09TransferPayload`). */
        fun envelopePayload(): Map<String, Any?> = linkedMapOf(
            "apiCommand" to apiCommand, "lock_payload" to lockPayloadHex, "seq_num" to seqNum, "time" to keyTime,
        )
    }

    /** Who acts: the lock owner's member record and the name the lock logs the action under. */
    class Identity(val adminUserId: String, val shortUserId: String, val username: String, val deviceSn: String) {
        init {
            require(adminUserId.length >= 12) { "the owner's admin id is too short" }
            require(deviceSn.isNotEmpty() && deviceSn.length <= 16) { "the lock serial must be 1–16 characters" }
            require(Regex("^([0-9a-fA-F]{2})+$").matches(shortUserId)) { "short_user_id must be an even-length hex string" }
            require(username.isNotEmpty()) { "no user name" }
        }
    }

    /** `unixSec | nonce` (nonce 0..99, as the app randomises the low bits). */
    fun keyTime(unixSec: Long, nonce: Int): Long = (unixSec or nonce.toLong()) and 0xffffffffL

    /** The lock logs the action under this name: ASCII only (the frame carries it as ASCII), 32 characters at most. */
    fun cleanUsername(vararg candidates: String?): String {
        for (c in candidates) {
            val s = c?.filter { it.code in 0x20..0x7e }?.trim()?.take(32)
            if (!s.isNullOrEmpty()) return s
        }
        return "eufyX"
    }

    fun tlv(fields: List<ByteArray>): ByteArray {
        val out = java.io.ByteArrayOutputStream()
        var tag = 0xA1
        for (f in fields) {
            require(f.size <= 255) { "TLV field too long" }
            out.write(tag++)
            out.write(f.size)
            out.write(f)
        }
        return out.toByteArray()
    }

    private fun u32le(v: Long) = ByteArray(4).also { it.put32le(0, v and 0xffffffffL) }
    private fun u16le(v: Int) = ByteArray(2).also { it.put16le(0, v and 0xffff) }

    fun key(adminUserId: String, keyTime: Long): ByteArray =
        adminUserId.takeLast(12).toByteArray(Charsets.US_ASCII) + ByteArray(4).also { it.put32be(0, keyTime and 0xffffffffL) }

    fun iv(deviceSn: String): ByteArray = deviceSn.toByteArray(Charsets.US_ASCII).copyOf(16)

    /** Encrypt `plain` (already TLV) and frame it (SDK `assembleFf09Frame`). */
    fun assemble(code: Int, apiCommand: Int, plain: ByteArray, adminUserId: String, deviceSn: String, keyTime: Long, seqNum: Long): Frame {
        val ct = Crypto.aesCbcEncrypt(key(adminUserId, keyTime), iv(deviceSn), Crypto.zeroPad16(plain))
        val size = 2 + 2 + 3 + 2 + ct.size + 1
        val out = ByteArray(size)
        out[0] = 0xFF.toByte(); out[1] = 0x09
        out.put16le(2, size)
        out[4] = 3; out[5] = 0; out[6] = 2
        out.put16be(7, 0x4000 or code)
        System.arraycopy(ct, 0, out, 9, ct.size)
        var x = 0
        for (i in 0 until size - 1) x = x xor (out[i].toInt() and 0xff)
        out[size - 1] = x.toByte()
        return Frame(apiCommand, out.hex(), keyTime, seqNum and 0xffffffffL)
    }

    /** Lock (`lock` = true, direction byte 0) or unlock (direction byte 1): SDK `buildFf09Frame`. */
    fun onOff(id: Identity, lock: Boolean, unixSec: Long, nonce: Int, seqNum: Long = unixSec): Frame {
        val plain = tlv(listOf(
            u32le(unixSec),
            id.adminUserId.toByteArray(Charsets.US_ASCII),
            byteArrayOf(if (lock) 0 else 1),
            id.username.toByteArray(Charsets.US_ASCII),
            id.shortUserId.unhex(),
        ))
        return assemble(CODE_ON_OFF, API_ON_OFF, plain, id.adminUserId, id.deviceSn, keyTime(unixSec, nonce), seqNum)
    }

    /** Read the lock's settings (auto-lock among them): SDK `buildFf09QueryFrame`. */
    fun getSettings(adminUserId: String, deviceSn: String, unixSec: Long, nonce: Int, seqNum: Long = unixSec): Frame {
        val plain = tlv(listOf(u32le(unixSec), adminUserId.toByteArray(Charsets.US_ASCII)))
        return assemble(CODE_GET_SETTINGS, API_GET_SETTINGS, plain, adminUserId, deviceSn, keyTime(unixSec, nonce), seqNum)
    }

    /**
     * Write the auto-lock block: SDK `buildFf09SettingsFrame` / eufy's `smartLockSetParamsDataParse` case 0:
     * A3 setting type 0 (auto-lock), A4 on/off, A5 delay (s, u16 LE), A6 the auto-lock schedule on/off, A7/A8 the
     * schedule's start/end, A9 0. The SDK always writes A6 = 0; eufy's script writes the current schedule flag, so
     * [schedule] carries the lock's own value (read back from its GET reply) and A7/A8 likewise pass through unchanged.
     */
    fun setAutoLock(adminUserId: String, deviceSn: String, enabled: Boolean, delaySeconds: Int, a7: Int, a8: Int, unixSec: Long, nonce: Int, seqNum: Long = unixSec, schedule: Boolean = false): Frame {
        val plain = tlv(listOf(
            u32le(unixSec),
            adminUserId.toByteArray(Charsets.US_ASCII),
            byteArrayOf(0),
            byteArrayOf(if (enabled) 1 else 0),
            u16le(delaySeconds),
            byteArrayOf(if (schedule) 1 else 0),
            u16le(a7),
            u16le(a8),
            byteArrayOf(0),
        ))
        return assemble(CODE_SET_SETTINGS, API_SET_SETTINGS, plain, adminUserId, deviceSn, keyTime(unixSec, nonce), seqNum)
    }

    /** Check and open a frame the lock sent back (SDK `decryptFf09Frame`); throws when it isn't a valid one. */
    fun decrypt(lockPayloadHex: String, keyTime: Long, adminUserId: String, deviceSn: String): ByteArray {
        val buf = lockPayloadHex.unhex()
        require(buf.size >= 10 && buf[0] == 0xFF.toByte() && buf[1] == 0x09.toByte()) { "not an ff09 frame" }
        require(buf.u16le(2) == buf.size) { "ff09 frame size mismatch" }
        var x = 0
        for (i in 0 until buf.size - 1) x = x xor (buf[i].toInt() and 0xff)
        require(x == (buf[buf.size - 1].toInt() and 0xff)) { "ff09 frame failed its checksum" }
        return Crypto.aesCbcDecrypt(key(adminUserId, keyTime), iv(deviceSn), buf, 9, buf.size - 10)
    }

    /** A reply's plaintext: the status byte (0 = done) and its TLV fields by tag (SDK `parseFf09SettingsResponse`). */
    class Reply(val status: Int, val fields: Map<Int, ByteArray>)

    fun parseReply(plain: ByteArray): Reply {
        require(plain.isNotEmpty()) { "empty reply" }
        val fields = LinkedHashMap<Int, ByteArray>()
        var i = 1
        while (i + 2 <= plain.size) {
            val tag = plain.u8(i)
            if (tag == 0) break
            val len = plain.u8(i + 1)
            if (i + 2 + len > plain.size) break
            fields[tag] = plain.copyOfRange(i + 2, i + 2 + len)
            i += 2 + len
        }
        return Reply(plain.u8(0), fields)
    }

    /** The auto-lock part of a settings reply (tags a1 enabled, a2 delay s, a3 schedule on, a4/a5 schedule start/end). */
    class AutoLockBlock(val enabled: Boolean, val delaySeconds: Int, val schedule: Boolean, val a7: Int, val a8: Int)

    fun autoLock(r: Reply): AutoLockBlock {
        fun f(tag: Int, n: Int) = r.fields[tag]?.takeIf { it.size >= n } ?: throw IllegalStateException("the lock's settings reply has no field ${tag.toString(16)}")
        return AutoLockBlock(
            enabled = f(0xA1, 1).u8(0) != 0,
            delaySeconds = f(0xA2, 2).u16le(0),
            schedule = (r.fields[0xA3]?.firstOrNull()?.toInt() ?: 0) != 0,
            a7 = f(0xA4, 2).u16le(0),
            a8 = f(0xA5, 2).u16le(0),
        )
    }

    /** A reply's `time`: a hex string on the wire (e.g. "6553F163"), a number in some captures. */
    fun replyKeyTime(raw: Any?): Long? = when (raw) {
        is Number -> raw.toLong() and 0xffffffffL
        is String -> raw.trim().takeIf { it.isNotEmpty() }?.let { it.toLongOrNull(16) }
        else -> null
    }

    /** Lock state from param 6000: "4" locked, "3" unlocked, anything else unknown (SDK `nativeState`). */
    fun lockedFromParam(raw: String?): Boolean? = when (raw?.trim()) {
        "4" -> true
        "3" -> false
        else -> null
    }

    /** Lock push codes (SDK `LockPushEvent`): 262–268 locked, 257–261 and 269 unlocked; null for other codes. */
    fun lockedFromPush(code: Int?): Boolean? = when (code) {
        null -> null
        in 262..268 -> true
        in 257..261, 269 -> false
        else -> null
    }
}
