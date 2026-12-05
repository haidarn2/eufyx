package dev.eufyfix.app

import android.content.Context
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import org.json.JSONArray
import org.json.JSONObject
import java.io.File

/**
 * The home screen as it was last seen: the device list (filesDir/home-devices.json) and each card's latest
 * picture (cacheDir/cards/<sn>.jpg + .txt with its time). Lets the home screen draw at once on launch, before
 * the cloud and the HomeBase answer; the fresh data then replaces it in place.
 */
class HomeCache(context: Context) {
    private val devicesFile = File(context.filesDir, "home-devices.json")
    private val cards = File(context.cacheDir, "cards").apply { mkdirs() }

    fun devices(): List<Device>? = try {
        val a = JSONArray(devicesFile.readText())
        (0 until a.length()).map { i ->
            val o = a.getJSONObject(i)
            val props = o.optJSONObject("props")?.let { p -> p.keys().asSequence().associateWith { k -> p.opt(k).takeIf { it != JSONObject.NULL } } } ?: emptyMap()
            Device(
                sn = o.getString("sn"), name = o.getString("name"), model = o.optString("model"),
                kind = DeviceKind.valueOf(o.getString("kind")),
                stationSn = o.optString("stationSn").ifEmpty { null },
                channel = if (o.has("channel")) o.getInt("channel") else null,
                capabilities = o.optJSONArray("capabilities")?.let { c -> (0 until c.length()).map { c.getString(it) }.toSet() } ?: emptySet(),
                props = props,
            )
        }
    } catch (_: Exception) { null }

    fun saveDevices(list: List<Device>) = runCatching {
        val a = JSONArray()
        for (d in list) a.put(JSONObject().apply {
            put("sn", d.sn); put("name", d.name); put("model", d.model); put("kind", d.kind.name)
            d.stationSn?.let { put("stationSn", it) }
            d.channel?.let { put("channel", it) }
            put("capabilities", JSONArray(d.capabilities.toList()))
            put("props", JSONObject().apply {
                for ((k, v) in d.props) if (v == null || v is Number || v is Boolean || v is String) put(k, v ?: JSONObject.NULL)
            })
        })
        write(devicesFile, a.toString().toByteArray())
    }

    /** (jpeg, takenAt) last shown for `sn`, or null. */
    fun picture(sn: String): Pair<ByteArray, String?>? = try {
        val jpg = File(cards, "$sn.jpg").readBytes()
        val at = File(cards, "$sn.txt").takeIf { it.exists() }?.readText()?.ifEmpty { null }
        jpg to at
    } catch (_: Exception) { null }

    fun pictureTime(sn: String): String? = File(cards, "$sn.txt").takeIf { it.exists() }?.readText()?.ifEmpty { null }

    fun savePicture(sn: String, jpeg: ByteArray, takenAt: String?) = runCatching {
        write(File(cards, "$sn.jpg"), jpeg)
        write(File(cards, "$sn.txt"), (takenAt ?: "").toByteArray())
    }

    fun clear() {
        devicesFile.delete()
        cards.listFiles()?.forEach { it.delete() }
    }

    private fun write(f: File, bytes: ByteArray) {
        val tmp = File(f.parentFile, f.name + ".tmp")
        tmp.writeBytes(bytes)
        if (!tmp.renameTo(f)) { f.writeBytes(bytes); tmp.delete() }
    }
}
