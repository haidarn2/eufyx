package dev.eufyfix.core.direct

// Small byte helpers used by the wire code. Little-endian unless the name says BE.

internal fun ByteArray.u8(at: Int): Int = this[at].toInt() and 0xff
internal fun ByteArray.u16le(at: Int): Int = u8(at) or (u8(at + 1) shl 8)
internal fun ByteArray.u16be(at: Int): Int = (u8(at) shl 8) or u8(at + 1)
internal fun ByteArray.i16le(at: Int): Int = u16le(at).toShort().toInt()
internal fun ByteArray.u32le(at: Int): Long =
    (u8(at).toLong()) or (u8(at + 1).toLong() shl 8) or (u8(at + 2).toLong() shl 16) or (u8(at + 3).toLong() shl 24)
internal fun ByteArray.i32le(at: Int): Int = u32le(at).toInt()
internal fun ByteArray.u32be(at: Int): Long =
    (u8(at).toLong() shl 24) or (u8(at + 1).toLong() shl 16) or (u8(at + 2).toLong() shl 8) or u8(at + 3).toLong()

/** Unsigned little-endian integer of `width` bytes (≤ 7). */
internal fun ByteArray.uleN(at: Int, width: Int): Long {
    var v = 0L
    for (i in width - 1 downTo 0) v = (v shl 8) or u8(at + i).toLong()
    return v
}

internal fun ByteArray.put16le(at: Int, v: Int) {
    this[at] = v.toByte(); this[at + 1] = (v ushr 8).toByte()
}
internal fun ByteArray.put16be(at: Int, v: Int) {
    this[at] = (v ushr 8).toByte(); this[at + 1] = v.toByte()
}
internal fun ByteArray.put32le(at: Int, v: Long) {
    for (i in 0 until 4) this[at + i] = (v ushr (8 * i)).toByte()
}
internal fun ByteArray.put32be(at: Int, v: Long) {
    for (i in 0 until 4) this[at + i] = (v ushr (8 * (3 - i))).toByte()
}

private val HEX = "0123456789abcdef".toCharArray()

internal fun ByteArray.hex(off: Int = 0, len: Int = size - off): String {
    val sb = StringBuilder(len * 2)
    for (i in off until off + len) {
        val b = this[i].toInt() and 0xff
        sb.append(HEX[b ushr 4]).append(HEX[b and 15])
    }
    return sb.toString()
}

internal fun String.unhex(): ByteArray {
    val s = if (length % 2 == 1) "0$this" else this
    return ByteArray(s.length / 2) { i -> ((Character.digit(s[2 * i], 16) shl 4) or Character.digit(s[2 * i + 1], 16)).toByte() }
}

internal fun concat(vararg parts: ByteArray): ByteArray {
    var n = 0
    for (p in parts) n += p.size
    val out = ByteArray(n)
    var o = 0
    for (p in parts) {
        System.arraycopy(p, 0, out, o, p.size); o += p.size
    }
    return out
}

internal fun ByteArray.startsWith(prefix: ByteArray, at: Int = 0): Boolean {
    if (size - at < prefix.size) return false
    for (i in prefix.indices) if (this[at + i] != prefix[i]) return false
    return true
}

/** Text up to the first NUL (UTF-8). */
internal fun ByteArray.cString(off: Int = 0, len: Int = size - off): String {
    var end = off
    val lim = off + len
    while (end < lim && this[end] != 0.toByte()) end++
    return String(this, off, end - off, Charsets.UTF_8)
}

/** Mask a secret for logs: never print tokens/keys. */
internal fun mask(s: String?): String = if (s.isNullOrEmpty()) "∅" else "***(${s.length})"

private val SERIAL_RE = Regex("\\bT8[0-9A-Za-z]{10}([0-9A-Za-z]{4})\\b")
private val IPV4_RE = Regex("\\b\\d{1,3}\\.\\d{1,3}\\.\\d{1,3}\\.(\\d{1,3})\\b")

/** Text for logcat: serials cut to their last 4, IPv4 addresses to their last part. Release builds log too. */
fun scrubIds(s: String?): String = (s ?: "").replace(SERIAL_RE, "…$1").replace(IPV4_RE, "x.x.x.$1")

/** Base64 the way Node's `Buffer.from(s, "base64")` reads it: either alphabet, padding optional, junk skipped. */
internal fun base64Lenient(s: String): ByteArray {
    val sb = StringBuilder(s.length + 3)
    for (c in s) when (c) {
        in 'A'..'Z', in 'a'..'z', in '0'..'9', '+', '/' -> sb.append(c)
        '-' -> sb.append('+')
        '_' -> sb.append('/')
        '=' -> break
    }
    while (sb.length % 4 != 0) {
        if (sb.length % 4 == 1) sb.setLength(sb.length - 1) else sb.append('=')
    }
    return java.util.Base64.getDecoder().decode(sb.toString())
}
