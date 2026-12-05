package dev.eufyfix.core.direct.push

import java.io.ByteArrayOutputStream

/** Just enough protobuf for Google's check-in and MCS messages (no generated code, no runtime dependency). */
internal class ProtoWriter {
    private val out = ByteArrayOutputStream()

    fun varint(v: Long) {
        var x = v
        while (true) {
            if (x and 0x7FL.inv() == 0L) { out.write(x.toInt()); return }
            out.write(((x and 0x7F) or 0x80).toInt())
            x = x ushr 7
        }
    }

    private fun tag(field: Int, wire: Int) = varint(((field shl 3) or wire).toLong())

    fun int(field: Int, v: Long) { tag(field, 0); varint(v) }
    fun bool(field: Int, v: Boolean) = int(field, if (v) 1 else 0)
    fun fixed64(field: Int, v: Long) {
        tag(field, 1)
        for (i in 0 until 8) out.write(((v ushr (8 * i)) and 0xFF).toInt())
    }
    fun bytes(field: Int, b: ByteArray) { tag(field, 2); varint(b.size.toLong()); out.write(b) }
    fun string(field: Int, s: String) = bytes(field, s.toByteArray(Charsets.UTF_8))
    fun message(field: Int, build: ProtoWriter.() -> Unit) = bytes(field, ProtoWriter().apply(build).toByteArray())

    fun toByteArray(): ByteArray = out.toByteArray()
}

/** A decoded message: field number -> values (varints/fixed as Long, length-delimited as ByteArray). */
internal class ProtoMessage(private val fields: Map<Int, List<Any>>) {
    fun long(f: Int): Long? = fields[f]?.firstOrNull() as? Long
    fun bytes(f: Int): ByteArray? = fields[f]?.firstOrNull() as? ByteArray
    fun string(f: Int): String? = bytes(f)?.toString(Charsets.UTF_8)
    fun message(f: Int): ProtoMessage? = bytes(f)?.let { parse(it) }
    fun messages(f: Int): List<ProtoMessage> = fields[f].orEmpty().mapNotNull { (it as? ByteArray)?.let(::parse) }

    companion object {
        fun parse(b: ByteArray): ProtoMessage {
            val m = HashMap<Int, MutableList<Any>>()
            var i = 0
            fun varint(): Long {
                var r = 0L
                var shift = 0
                while (true) {
                    val x = b[i++].toInt() and 0xFF
                    r = r or ((x and 0x7F).toLong() shl shift)
                    if (x and 0x80 == 0) return r
                    shift += 7
                    require(shift < 64) { "bad varint" }
                }
            }
            while (i < b.size) {
                val key = varint()
                val field = (key ushr 3).toInt()
                val v: Any = when ((key and 7).toInt()) {
                    0 -> varint()
                    1 -> { var r = 0L; for (k in 0 until 8) r = r or ((b[i + k].toLong() and 0xFF) shl (8 * k)); i += 8; r }
                    2 -> { val n = varint().toInt(); require(n >= 0 && i + n <= b.size) { "bad length" }; b.copyOfRange(i, i + n).also { i += n } }
                    5 -> { var r = 0L; for (k in 0 until 4) r = r or ((b[i + k].toLong() and 0xFF) shl (8 * k)); i += 4; r }
                    else -> throw IllegalArgumentException("unsupported wire type ${key and 7}")
                }
                m.getOrPut(field) { ArrayList() } += v
            }
            return ProtoMessage(m)
        }
    }
}
