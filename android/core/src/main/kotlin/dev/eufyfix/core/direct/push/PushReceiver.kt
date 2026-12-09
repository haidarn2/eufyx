package dev.eufyfix.core.direct.push

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.EufyCloud
import dev.eufyfix.core.direct.get
import dev.eufyfix.core.direct.str
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

/** What a notification needs to know about the device a push is for. */
data class PushDevice(val sn: String, val name: String, val stationSn: String, val p2pDid: String?)

/**
 * Turns eufy's pushes into events. The phone's own Google service delivers them (to the token given to eufy with
 * [register]); this reads each one ([accept]), finds the device it's for and fetches its picture. Duplicates (eufy
 * often sends one event twice) are dropped.
 */
class PushReceiver(sessionStore: SessionStore, private val log: (String) -> Unit) {
    private val http = OkHttpClient.Builder().connectTimeout(15, TimeUnit.SECONDS).readTimeout(20, TimeUnit.SECONDS).build()
    private val cloud = EufyCloud(sessionStore, log, http)
    @Volatile private var devices: Map<String, PushDevice> = emptyMap()
    @Volatile private var devicesAt = 0L
    private val recent = LinkedHashMap<String, Long>()

    val signedIn: Boolean get() = cloud.loggedIn

    /** Give eufy the token to send to (eufy keeps one per sign-in; sent again on each start, as the eufy app does). */
    suspend fun register(token: String) {
        if (!cloud.loggedIn) throw PushException("not signed in")
        cloud.registerPushToken(token)
        log("[push] token registered with eufy")
        runCatching { refreshDevices() }
    }

    /** The event a message carries and the device it's for; null when it isn't an event or is a duplicate. */
    suspend fun accept(m: PushMessage): Pair<PushEvent, PushDevice?>? {
        // Only the keys: the payload carries full serials, camera and people's names.
        log("[push] message (keys: ${m.appData.keys.joinToString()})")
        val e = PushEvents.parse(m) ?: run {
            log("[push] message without an event")
            return null
        }
        val key = "${e.deviceSn}:${e.code}:${e.uniqueId ?: e.sentMs / 10_000}"
        val now = System.currentTimeMillis()
        synchronized(recent) {
            recent.entries.removeAll { now - it.value > 30_000 }
            if (recent.containsKey(key)) return null
            recent[key] = now
        }
        log("[push] event ${e.kind} (${e.code}) from ${e.deviceSn?.takeLast(4)}")
        var d = e.deviceSn?.let { devices[it] }
        if (d == null && now - devicesAt > 60_000) { runCatching { refreshDevices() }; d = e.deviceSn?.let { devices[it] } }
        return e to (d ?: e.stationSn?.let { devices[it] })
    }

    /** The event's picture (eufy's thumbnail, unwrapped when encrypted), or null. */
    suspend fun picture(e: PushEvent, d: PushDevice?): ByteArray? {
        val url = e.pictureUrl ?: return null
        val raw = runCatching { cloud.downloadMedia(url) }.getOrNull() ?: return null
        val did = devices[d?.stationSn ?: e.stationSn ?: ""]?.p2pDid ?: d?.p2pDid
        return PushEvents.decodePicture(raw, did)
    }

    private suspend fun refreshDevices() {
        val recs = cloud.deviceRecords()
        val map = HashMap<String, PushDevice>()
        for (r in recs) {
            val sn = r["device_sn"].str ?: continue
            val name = r["device_name"].str?.takeIf { it.isNotEmpty() } ?: r["device_alias_name"].str?.takeIf { it.isNotEmpty() } ?: sn
            val station = r["parent_sn"].str?.takeIf { it.isNotEmpty() } ?: r["station_sn"].str?.takeIf { it.isNotEmpty() } ?: sn
            map[sn] = PushDevice(sn, name, station, r["p2p_did"].str)
        }
        devices = map
        devicesAt = System.currentTimeMillis()
    }
}
