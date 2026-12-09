package dev.eufyfix.core.direct.push

import dev.eufyfix.core.direct.get
import dev.eufyfix.core.direct.int
import dev.eufyfix.core.direct.obj
import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.str
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.security.MessageDigest
import java.util.Base64

/** A eufy push, normalized (see the SDK's `normalizePushEvent`). */
data class PushEvent(
    val deviceSn: String?,
    val stationSn: String?,
    /** eufy's event code (3101 motion, 3102 person, 3103 ring, ...). */
    val code: Int?,
    /** "motion" | "person" | "ring" | "pet" | "vehicle" | "sound" | "crying" | "package" | "stranger" | "alarm" | "other" */
    val kind: String,
    val pictureUrl: String?,
    val uniqueId: String?,
    val sentMs: Long,
    /** Station cipher id for an encrypted picture, if given. */
    val cipher: Int?,
    /** The message's own text when eufy put one in (title/content), else null. */
    val title: String?,
    val body: String?,
    /** A recognised face: the station's person id, and the name if the push carries one. */
    val personId: String? = null,
    val personName: String? = null,
    /** The station's id for the recording this event made (the HomeBase lists it under the same id). */
    val recordId: String? = null,
    /** The camera's name as eufy sent it. */
    val deviceName: String? = null,
    /** The recording's file on the station (`/zx/…/CameraNN/…/<start>.zxvideo`), when the push carries it. */
    val filePath: String? = null,
)

/** One push as Google delivered it: eufy's key/value pairs, Google's id for it, and when it was sent (ms). */
class PushMessage(val appData: Map<String, String>, val messageId: String?, val sentMs: Long?)

object PushEvents {
    /** Parse a push into an event; null when it isn't one of eufy's event pushes. */
    fun parse(m: PushMessage): PushEvent? {
        val levels = ArrayList<JsonObject>()
        val top = LinkedHashMap<String, JsonElement>()
        for ((k, v) in m.appData) {
            if (k == "payload") decodePayload(v)?.let { top[k] = it } else top[k] = JsonPrimitive(v)
        }
        var cur: JsonElement? = JsonObject(top)
        while (cur is JsonObject) {
            levels += cur
            val next = cur["payload"]
            cur = when {
                next is JsonObject -> next
                next is JsonPrimitive && next.isString -> parseJsonOrNull(next.content)?.obj
                else -> null
            }
        }
        if (levels.isEmpty()) return null
        val p = levels.last()
        fun deepest(key: String): String? = levels.asReversed().firstNotNullOfOrNull { it[key].str?.takeIf { s -> s.isNotBlank() } }
        val code = (p["event_type"] ?: p["a"]).int
        val device = deepest("device_sn") ?: p["s"].str
        val station = deepest("station_sn")
        if (device == null && station == null) return null
        return PushEvent(
            deviceSn = device,
            stationSn = station,
            code = code,
            kind = kindOf(code),
            pictureUrl = (p["pic_url"] ?: p["thumbnail"]).str?.takeIf { it.isNotBlank() },
            uniqueId = p["unique_id"].str,
            sentMs = m.sentMs ?: System.currentTimeMillis(),
            cipher = (p["cipher"] ?: p["k"]).int,
            title = deepest("title"),
            body = deepest("content") ?: deepest("body"),
            personId = deepest("person_id")?.takeIf { it != "0" && it != "-1" },
            // eufy sends the recognised person's name as nick_name (with person_id); "Someone has been spotted" otherwise.
            personName = deepest("nick_name") ?: deepest("person_name") ?: deepest("face_name"),
            recordId = p["record_id"]?.let { (it as? JsonPrimitive)?.content }?.takeIf { it.isNotBlank() && it != "0" },
            deviceName = p["name"].str?.takeIf { it.isNotBlank() },
            filePath = deepest("file_path")?.takeIf { it.endsWith(".zxvideo") },
        )
    }

    /** The message as text for the log: the innermost payload, picture URLs cut at their query, long values trimmed. */
    fun describe(m: PushMessage): String {
        val parts = ArrayList<String>()
        for ((k, v) in m.appData) {
            val text = if (k == "payload") decodePayload(v)?.toString() ?: v else v
            parts += "$k=" + text
                .replace(Regex("(https?://[^\\s\"?]+)\\?[^\\s\"]*"), "$1?…")
                .let { if (it.length > 1500) it.take(1500) + "…" else it }
        }
        return parts.joinToString(" ")
    }

    /** base64 of NUL-terminated JSON. */
    private fun decodePayload(v: String): JsonElement? = try {
        val raw = Base64.getDecoder().decode(v.trim())
        val end = raw.indexOf(0).let { if (it < 0) raw.size else it }
        parseJsonOrNull(String(raw, 0, end, Charsets.UTF_8))
    } catch (_: Exception) {
        parseJsonOrNull(v)
    }

    fun kindOf(code: Int?): String = when (code) {
        3101, 14, 3306, 3308 -> "motion"
        3102, 3111 -> "person"
        3112 -> "stranger"
        3103 -> "ring"
        3104 -> "crying"
        3105 -> "sound"
        3106, 3108, 3109, 3110 -> "pet"
        3107 -> "vehicle"
        3301, 3302, 3304 -> "package"
        10, 16 -> "alarm"
        else -> "other"
    }

    // ---- push pictures --------------------------------------------------------------------------

    private const val V1_PREFIX = "eufysecurity"

    /** Unwrap a v1-encrypted push picture (first 256 bytes after the header are AES-128-ECB); others as they are. */
    fun decodePicture(data: ByteArray, p2pDid: String?): ByteArray {
        if (p2pDid == null || data.size < 41) return data
        if (String(data, 0, 12, Charsets.ISO_8859_1) != V1_PREFIX) return data
        return try {
            val serial = String(data, 13, 16, Charsets.ISO_8859_1)
            val code = String(data, 30, 10, Charsets.ISO_8859_1)
            val other = data.copyOfRange(41, data.size)
            val n = minOf(256, other.size - other.size % 16)
            val key = imageKey(serial, p2pDid, code).toByteArray(Charsets.UTF_8).copyOf(16)
            val c = javax.crypto.Cipher.getInstance("AES/ECB/NoPadding")
            c.init(javax.crypto.Cipher.DECRYPT_MODE, javax.crypto.spec.SecretKeySpec(key, "AES"))
            val dec = c.doFinal(other, 0, n)
            System.arraycopy(dec, 0, other, 0, n)
            other
        } catch (_: Exception) {
            data
        }
    }

    private fun idSuffix(p2pDid: String): Int {
        val m = Regex("^[A-Z]+-(\\d+)-[A-Z]+$").find(p2pDid) ?: return 0
        val d = m.groupValues[1]
        if (d.length < 6) return 0
        val n1 = d[0].digitToInt(); val n2 = d[1].digitToInt(); val n3 = d[3].digitToInt(); val n4 = d[5].digitToInt()
        var r = n1 + n2 + n3
        if (n3 < 5) r += n3
        return r + n4
    }

    private fun hex(b: ByteArray) = b.joinToString("") { "%02x".format(it) }
    private fun md5(s: String) = hex(MessageDigest.getInstance("MD5").digest(s.toByteArray()))
    private fun sha256(s: String) = MessageDigest.getInstance("SHA-256").digest(s.toByteArray())

    private fun imageKey(serial: String, p2pDid: String, code: String): String {
        var nr = serial.last().digitToInt(16)
        nr = (nr + 10) % 10
        val baseCode = serial.substring(nr) + idSuffix(p2pDid)
        val seed = md5("${1000 - idSuffix(p2pDid)}${Regex("^\\s*\\d+").find(code.substring(2))?.value?.trim()?.toLong() ?: 0}").uppercase()
        val h = sha256("01$baseCode$seed").map { it.toInt() and 0xFF }.toIntArray()
        val start = h[10]
        for (i in 0 until 32) {
            val byte = h[i]
            val fixed = if (i < 31) h[i + 1] else start
            if (i == 31 || (i and 1) != 0) {
                h[10] = fixed
                if (126 < byte || 126 < h[10]) {
                    h[i] = if (byte < h[10] || byte - h[10] == 0) h[10] - byte else byte - h[10]
                }
            } else if (byte < 125 || fixed < 125) {
                h[i] = fixed + byte
            }
        }
        // Buffer.from(array) keeps the low byte of each entry.
        return h.copyOfRange(16, 32).joinToString("") { "%02X".format(it and 0xFF) }
    }
}
