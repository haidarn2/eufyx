package dev.eufyfix.core.direct

import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.coroutineScope
import kotlinx.serialization.json.JsonObject

/** What the backend keeps about each device: the public [Device] plus the wire facts P2P needs. */
internal class DeviceInfo(
    val device: Device,
    val raw: JsonObject,
    /** The station whose P2P session carries this device (its parent HomeBase, or itself). */
    val stationSn: String,
    val channel: Int?,
    val p2pDid: String?,
    /** `member.admin_user_id`: the account id P2P commands carry. */
    val adminUserId: String?,
    val params: Map<Int, String>,
) {
    val sn get() = device.sn
    val model get() = device.model
    val attached get() = stationSn != device.sn

    fun withProps(props: Map<String, Any?>) = DeviceInfo(device.copy(props = props), raw, stationSn, channel, p2pDid, adminUserId, params)
}

internal object DeviceMapper {
    /** SDK `isPrivateIpv4`. */
    fun isPrivateIpv4(s: String): Boolean {
        val m = Regex("^(\\d{1,3})\\.(\\d{1,3})\\.(\\d{1,3})\\.(\\d{1,3})$").matchEntire(s) ?: return false
        val o = m.groupValues.drop(1).map { it.toInt() }
        if (o.any { it > 255 }) return false
        return o[0] == 10 || (o[0] == 172 && o[1] in 16..31) || (o[0] == 192 && o[1] == 168)
    }

    /** SDK `freshestLanIp`: the most recently updated private-IPv4 param, else `local_ip` / `ip_addr`. */
    fun freshestLanIp(raw: JsonObject): String? {
        var best: String? = null
        var bestTs = -1L
        for (p in raw["params"].arr ?: emptyList()) {
            val v = p["param_value"].str ?: continue
            if (!isPrivateIpv4(v)) continue
            val ts = p["update_time"].long ?: 0
            if (best == null || ts > bestTs) { best = v; bestTs = ts }
        }
        if (best != null) return best
        for (k in listOf("local_ip", "ip_addr")) raw[k].str?.let { if (isPrivateIpv4(it)) return it }
        return null
    }

    fun paramsOf(raw: JsonObject, into: MutableMap<Int, String> = LinkedHashMap(), stamps: MutableMap<Int, Long>? = null): MutableMap<Int, String> {
        for (p in raw["params"].arr ?: emptyList()) {
            val pt = p["param_type"].int ?: continue
            val v = p["param_value"] ?: continue
            if (v is kotlinx.serialization.json.JsonNull) continue
            into[pt] = v.str ?: v.toString()
            stamps?.put(pt, p["update_time"].long ?: 0)
        }
        return into
    }

    private val CLASS_BY_CODEC = mapOf("station" to DeviceKind.HOMEBASE, "camera" to DeviceKind.CAMERA, "lock" to DeviceKind.LOCK)

    fun toInfo(raw: JsonObject, params: Map<Int, String>): DeviceInfo {
        val sn = raw["device_sn"].str!!
        val model = raw["device_model"].str ?: ""
        val parent = raw["parent_sn"].str?.takeIf { it.isNotEmpty() }
        val station = parent ?: sn
        val channel = raw["device_channel"].int
        val codec = Properties.codecOf(model)
        val kind = CLASS_BY_CODEC[codec] ?: guessKind(model, parent, sn)
        val specCaps = Properties.specsFor(model)?.capabilities ?: emptySet()
        // "power": the card's on/off switch is offered (see Control.powerWire).
        val caps = if (kind == DeviceKind.CAMERA && Control.powerWire(model, station != sn, raw["device_type"].int) != null) specCaps + "power" else specCaps
        val name = raw["device_name"].str?.takeIf { it.isNotEmpty() } ?: raw["device_alias_name"].str?.takeIf { it.isNotEmpty() } ?: sn
        // The house's clock (a POSIX rule, e.g. "EST5EDT,M3.2.0,M11.1.0|…"): see HomeTime.
        val base = Properties.resolve(model, params) + ("timeZone" to raw["time_zone"].str?.takeIf { it.isNotBlank() })
        // A lock's bolt as the raw param ("4" locked, "3" unlocked; [Device.locked] reads it).
        val props = if (kind == DeviceKind.LOCK) base + ("lockState" to params[6000]) else base
        val dev = Device(
            sn = sn, name = name, model = model, kind = kind, stationSn = station,
            channel = channel, capabilities = caps, props = props,
        )
        return DeviceInfo(dev, raw, station, channel, raw["p2p_did"].str, raw["member"]["admin_user_id"].str, params)
    }

    private fun guessKind(model: String, parent: String?, sn: String): DeviceKind = when {
        model.startsWith("T8010") || model.startsWith("T8030") || model.startsWith("T8002") -> DeviceKind.HOMEBASE
        model.startsWith("T85") -> DeviceKind.LOCK
        parent != null && parent != sn -> DeviceKind.CAMERA
        else -> DeviceKind.OTHER
    }

    /**
     * The account's devices: `get_devs_list` records, each overlaid with its live param list
     * (`devicemanage/get_device_param_list`, as the SDK's `DeviceRegistry.record` does; owner-gated, so a refusal
     * just keeps the list's params).
     */
    suspend fun load(cloud: EufyCloud, overlay: Boolean = true): List<DeviceInfo> = coroutineScope {
        val recs = cloud.deviceRecords()
        recs.map { raw ->
            async {
                val params = paramsOf(raw)
                if (overlay) {
                    try {
                        val live = cloud.post("devicemanage", "/app/devicemanage/get_device_param_list", mapOf("device_sns" to listOf(raw["device_sn"].str)))
                        val list = live["params"].arr ?: live.arr
                        if (list != null) paramsOf(JsonObject(mapOf("params" to kotlinx.serialization.json.JsonArray(list))), params)
                    } catch (e: SessionExpiredException) {
                        throw e
                    } catch (_: Exception) {
                    }
                }
                toInfo(raw, params)
            }
        }.awaitAll()
    }
}
