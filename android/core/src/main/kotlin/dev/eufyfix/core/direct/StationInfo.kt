package dev.eufyfix.core.direct

import dev.eufyfix.core.api.StationDetails
import dev.eufyfix.core.api.StationParam
import dev.eufyfix.core.api.StorageDisk
import dev.eufyfix.core.api.StorageInfo
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.util.Base64
import java.util.concurrent.ConcurrentHashMap

/**
 * What the HomeBase page shows, all read-only:
 *  - [details]: the station's cloud device record and params (from the device list the backend already holds),
 *    with anything secret left out;
 *  - [storage]: its eMMC / hard drive usage, asked over P2P the way the eufy app's HomeBase 3 plugin does
 *    (`get_storage_info` v2): 1350 envelope `{cmd: 1307 APP_CMD_DISHMRG_NOTIFY, payload: {cmd: 11001
 *    APP_CMD_DISKINFO, version: 0, mChannel: 255}}`, answered by a notify whose `body` holds `emmc_info` /
 *    `hdd_info` / `move_disk_info` (parsed like the plugin's `get_storage_info_parse_payload__v1`).
 */
internal object StationInfo {
    private const val DISHMRG_NOTIFY = 1307
    private const val DISKINFO = 11001

    // ---- secrets ---------------------------------------------------------------------------------

    /** Never shown, wherever they appear (param names, record keys, keys inside JSON values). */
    private val SECRET = listOf("pwd", "passw", "secret", "token", "dsk", "wipn", "setup_code", "setup_id", "cipher", "private", "_key", "key_", "aes", "email", "phone")

    /** Record fields also left out: P2P ids and server lists, account details, signed URLs. */
    private val RECORD_HIDDEN = listOf("avatar", "nick", "user_id", "cover_path", "url")
    private val RECORD_HIDDEN_KEYS = setOf("params", "member", "p2p_conn", "app_conn", "permission")

    fun isSecret(key: String): Boolean { val k = key.lowercase(); return SECRET.any { it in k } }

    private fun hiddenInRecord(key: String): Boolean {
        val k = key.lowercase()
        return isSecret(k) || k in RECORD_HIDDEN_KEYS || k.endsWith("_did") || k.endsWith("did_list") || RECORD_HIDDEN.any { it in k }
    }

    /** The same JSON with every secret-looking key's value masked. */
    fun redact(e: JsonElement): JsonElement = when (e) {
        is JsonObject -> JsonObject(e.mapValues { (k, v) -> if (isSecret(k)) JsonPrimitive("•••") else redact(v) })
        is JsonArray -> JsonArray(e.map { redact(it) })
        else -> e
    }

    // ---- cloud details ---------------------------------------------------------------------------

    fun details(info: DeviceInfo): StationDetails {
        val stamps = HashMap<Int, Long>()
        for (p in info.raw["params"].arr ?: emptyList()) {
            val pt = p["param_type"].int ?: continue
            p["update_time"].long?.takeIf { it > 0 }?.let { stamps[pt] = it }
        }
        val specs = Properties.specsFor(info.model)
        val params = info.params.keys.sorted().mapNotNull { id ->
            val def = ParamTables.dictionary[id]
            val name = def?.name ?: specs?.byParam?.get(id)?.first?.name
            if (name != null && isSecret(name)) return@mapNotNull null
            StationParam(id, name, paramText(info.params.getValue(id), def?.encoding), stamps[id])
        }
        val record = LinkedHashMap<String, String>()
        flatten(info.raw, "", record)
        return StationDetails(info.sn, record, params, DeviceMapper.freshestLanIp(info.raw))
    }

    /** A param's text: JSON-encoded ones decoded (and their secrets masked). */
    fun paramText(raw: String, encoding: String?): String {
        val t = raw.trim()
        val json: JsonElement? = when {
            encoding == "base64+json" -> runCatching { parseJsonOrNull(String(Base64.getDecoder().decode(t), Charsets.UTF_8)) }.getOrNull()
            encoding == "json" || t.startsWith("{") || t.startsWith("[") -> parseJsonOrNull(t)
            else -> null
        }
        return if (json != null && json !is JsonPrimitive) redact(json).toString() else raw
    }

    /** Record fields as text, nested objects as "a.b"; arrays kept as (redacted) JSON. */
    fun flatten(o: JsonObject, prefix: String, into: MutableMap<String, String>) {
        for ((k, v) in o) {
            if (hiddenInRecord(k)) continue
            val key = if (prefix.isEmpty()) k else "$prefix.$k"
            when (v) {
                is JsonNull -> {}
                is JsonObject -> flatten(v, key, into)
                is JsonArray -> if (v.isNotEmpty()) into[key] = redact(v).toString().let { if (it.length > 600) it.take(600) + "…" else it }
                is JsonPrimitive -> v.str?.takeIf { it.isNotEmpty() }?.let { into[key] = it }
            }
        }
    }

    // ---- storage over P2P ------------------------------------------------------------------------

    private class Cached(val at: Long, val info: StorageInfo)
    private val cache = ConcurrentHashMap<String, Cached>()

    suspend fun storage(b: DirectBackend, sn: String, fresh: Boolean = false): StorageInfo {
        val info = b.info(sn)
        val st = info.stationSn
        if (!fresh) cache[st]?.let { if (System.currentTimeMillis() - it.at < 30_000) return it.info }
        val s = b.controlSession(st)
        val body = b.db.queued(st) {
            if (!s.hasLevel2Key) s.awaitLevel2(8_000)
            val done = CompletableDeferred<JsonObject>()
            val l: (P2PFrame) -> Unit = { f ->
                val j = f.json
                if (j != null) findStorageBody(j)?.let { done.complete(it) }
                else if (f.commandId == Cmd.SET_PAYLOAD && f.channel == 255) s.resultCode(f)?.let { code ->
                    if (code != 0) done.completeExceptionally(IllegalStateException("the HomeBase refused the storage query ($code)"))
                }
            }
            s.frameListeners += l
            try {
                val payload = linkedMapOf<String, Any?>("cmd" to DISKINFO, "version" to 0, "mChannel" to 255)
                if (s.hasLevel2Key) {
                    if (!s.sendControlLevel2(DISHMRG_NOTIFY, 255, payload, mValue3 = 0)) throw IllegalStateException("not connected to the HomeBase")
                } else s.sendSetPayloadLevel1(DISHMRG_NOTIFY, payload, 255)
                withTimeoutOrNull(10_000) { done.await() } ?: throw IllegalStateException("the HomeBase didn't answer the storage query")
            } finally {
                s.frameListeners -= l
            }
        }
        return parseStorage(body, info.model).also { cache[st] = Cached(System.currentTimeMillis(), it) }
    }

    /** The object holding `emmc_info` / `hdd_info` / `move_disk_info`, wherever it sits in a notify (JSON strings opened). */
    fun findStorageBody(e: JsonElement, depth: Int = 0): JsonObject? {
        if (depth > 5) return null
        return when (e) {
            is JsonObject -> if (DISKS.any { it.first in e }) e else e.values.firstNotNullOfOrNull { findStorageBody(it, depth + 1) }
            is JsonArray -> e.firstNotNullOfOrNull { findStorageBody(it, depth + 1) }
            is JsonPrimitive -> e.str?.trim()?.takeIf { it.startsWith("{") && "_info" in it }?.let { parseJsonOrNull(it) }?.let { findStorageBody(it, depth + 1) }
        }
    }

    private val DISKS = listOf("emmc_info" to "emmc", "hdd_info" to "hdd", "move_disk_info" to "removable")

    /** Plugin `get_storage_info_parse_payload__v1`'s arithmetic, per disk. */
    fun parseStorage(body: JsonObject, model: String?): StorageInfo {
        val bodyVersion = body["body_version"].int ?: 1
        val disks = DISKS.mapNotNull { (field, kind) ->
            val d = body[field].obj ?: return@mapNotNull null
            fun n(k: String) = d[k].double
            val size = n("disk_size")
            if (size == null || size <= 0) return@mapNotNull null
            var total: Double
            var free: Double?
            var system: Double?
            val video = n("video_used") ?: n("disk_used")?.takeIf { kind == "removable" }
            when (kind) {
                "emmc" -> if (bodyVersion == 2) {
                    total = size
                    system = n("video_size")?.let { size - it }
                    free = n("video_size")?.let { it - (n("video_used") ?: 0.0) }
                } else {
                    total = if (model?.startsWith("T8030") == true && (n("video_size") ?: 0.0) > 0) n("video_size")!! else size
                    system = 0.1 * total
                    free = maxOf(0.0, total - system - (n("video_used") ?: 0.0))
                }
                "hdd" -> {
                    total = n("disk_size_1024")?.takeIf { it > 0 } ?: size
                    val vs = n("video_size") ?: 0.0
                    val sys = (n("system_size") ?: 0.0) + (n("system_size_data") ?: 0.0)
                    val frac = if (vs > 0) 1 - ((n("video_used") ?: 0.0) + sys) / vs else 1.0
                    free = (total * frac).coerceIn(0.0, total)
                    system = sys.takeIf { it > 0 }
                }
                else -> {
                    total = size
                    free = n("disk_used")?.let { (size - it).coerceAtLeast(0.0) }
                    system = null
                }
            }
            val fields = LinkedHashMap<String, String>()
            for ((k, v) in d) if (!isSecret(k) && v !is JsonNull) fields[k] = v.str ?: redact(v).toString()
            StorageDisk(
                kind = kind, totalMb = total, videoMb = video, freeMb = free, systemMb = system,
                health = d["health"].int, workStatus = d["work_status"].int, partedStatus = d["parted_status"].int,
                model = d["device_module"].str?.trim()?.takeIf { it.isNotEmpty() }, fields = fields,
            )
        }
        val raw = LinkedHashMap<String, String>()
        flattenAll(body, "", raw)
        return StorageInfo(disks, raw)
    }

    private fun flattenAll(o: JsonObject, prefix: String, into: MutableMap<String, String>) {
        for ((k, v) in o) {
            if (isSecret(k)) continue
            val key = if (prefix.isEmpty()) k else "$prefix.$k"
            when (v) {
                is JsonNull -> {}
                is JsonObject -> flattenAll(v, key, into)
                is JsonArray -> into[key] = redact(v).toString()
                is JsonPrimitive -> into[key] = v.str ?: v.toString()
            }
        }
    }
}
