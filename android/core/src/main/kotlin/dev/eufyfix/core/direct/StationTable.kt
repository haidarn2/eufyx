package dev.eufyfix.core.direct

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.util.concurrent.ConcurrentHashMap

/**
 * The station's own param table: a `1103` (CAMERA_INFO) frame on channel 255 that a HomeBase pushes on every P2P
 * session once the level-2 key is up (answering the SDK's `STATION_TABLE_QUERY`, research/probes-2.md Q9):
 *
 * ```
 * {params: [{dev_type, param_type, param_value}],            // dev_type = the camera's channel; 255 = the HomeBase
 *  db_bypass_str: [{channel, device_sn, param_type, param_value}], // param_value base64 (twice for 9269, 2730 …)
 *  main_sw_version, sec_sw_version, hb_bind_type, app_cloud_encrypt}
 * ```
 *
 * `params` values are plain text ("120", "196623", ""); `db_bypass_str` values are decoded here (base64, and once more
 * when the text is itself base64 of JSON). A bypass entry wins over a plain one for the same (channel, param).
 */
internal class StationTable(
    /** channel → param id → value as text. */
    val channels: Map<Int, Map<Int, String>>,
) {
    fun of(channel: Int): Map<Int, String> = channels[channel].orEmpty()

    /** A copy with [value] for (channel, param): what a write the station confirmed changed. */
    fun with(channel: Int, param: Int, value: String): StationTable =
        StationTable(channels + (channel to (of(channel) + (param to value))))

    companion object {
        /** The table from a `1103` frame's JSON, or null when it isn't one (no `params` list). */
        fun parse(json: JsonElement?): StationTable? {
            val o = json as? JsonObject ?: return null
            val params = o["params"] as? JsonArray ?: return null
            val out = HashMap<Int, HashMap<Int, String>>()
            for (e in params) {
                val ch = e["dev_type"].int ?: continue
                val type = e["param_type"].int ?: continue
                out.getOrPut(ch) { HashMap() }[type] = text(e["param_value"]) ?: continue
            }
            for (e in (o["db_bypass_str"] as? JsonArray).orEmpty()) {
                val ch = e["channel"].int ?: continue
                val type = e["param_type"].int ?: continue
                val raw = text(e["param_value"]) ?: continue
                out.getOrPut(ch) { HashMap() }[type] = decodeBypass(raw)
            }
            return StationTable(out)
        }

        private fun text(v: JsonElement?): String? = when (v) {
            null -> null
            is JsonPrimitive -> v.str
            else -> v.toString()
        }

        /** Base64 text → its plain text; again when that is base64 of JSON (9269, 2730 …). Left as is if not base64. */
        fun decodeBypass(raw: String): String {
            var t = raw.trim()
            for (round in 0..1) {
                if (t.isEmpty() || t.startsWith("{") || t.startsWith("[")) break
                if (round == 1 && !(t.length % 4 == 0 && B64.matches(t))) break
                val dec = runCatching { String(base64Lenient(t), Charsets.UTF_8) }.getOrNull() ?: break
                if (dec.isEmpty() || dec.any { it.code < 0x20 && it != '\n' && it != '\r' && it != '\t' }) break
                // Only take the second round when it opens up JSON (a plain "1234" is valid base64 too).
                if (round == 1 && !(dec.trimStart().startsWith("{") || dec.trimStart().startsWith("["))) break
                t = dec.trim()
            }
            return t
        }

        private val B64 = Regex("^[A-Za-z0-9+/]+=*$")
    }
}

/** The last param table each station sent (by station serial), with the values our own confirmed writes changed. */
internal class StationTables {
    private val tables = ConcurrentHashMap<String, StationTable>()
    private val waiters = java.util.concurrent.CopyOnWriteArrayList<Pair<String, kotlinx.coroutines.CompletableDeferred<StationTable>>>()

    operator fun get(stationSn: String): StationTable? = tables[stationSn]

    fun put(stationSn: String, t: StationTable) {
        tables[stationSn] = t
        for (w in waiters) if (w.first == stationSn) w.second.complete(t)
    }

    /** Note a value the station confirmed (shown until the next table arrives). */
    fun update(stationSn: String, channel: Int, param: Int, value: String) {
        tables.computeIfPresent(stationSn) { _, t -> t.with(channel, param, value) }
    }

    /** The next table from [stationSn] (call before asking for one). */
    fun next(stationSn: String): kotlinx.coroutines.CompletableDeferred<StationTable> =
        kotlinx.coroutines.CompletableDeferred<StationTable>().also { d ->
            val w = stationSn to d
            waiters += w
            d.invokeOnCompletion { waiters -= w }
        }

    /** A frame listener for a session to [stationSn]: keeps every `1103` table it carries. */
    fun listener(stationSn: String): (P2PFrame) -> Unit = { f ->
        if (f.commandId == Cmd.CAMERA_INFO) StationTable.parse(f.json)?.let { put(stationSn, it) }
    }
}
