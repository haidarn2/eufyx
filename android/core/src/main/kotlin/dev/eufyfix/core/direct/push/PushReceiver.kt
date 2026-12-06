package dev.eufyfix.core.direct.push

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.EufyCloud
import dev.eufyfix.core.direct.arr
import dev.eufyfix.core.direct.get
import dev.eufyfix.core.direct.jsonString
import dev.eufyfix.core.direct.long
import dev.eufyfix.core.direct.parseJsonOrNull
import dev.eufyfix.core.direct.str
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import okhttp3.OkHttpClient
import java.util.concurrent.TimeUnit

/** What a notification needs to know about the device a push is for. */
data class PushDevice(val sn: String, val name: String, val stationSn: String, val p2pDid: String?)

/**
 * Receives eufy's event pushes without Google Play: registers as eufy's Android app with Google (once; the
 * registration is kept in `credStore`), tells eufy the token, and holds the MCS connection. Each event push goes
 * to `onEvent`, with the device it's for when known. Duplicates (eufy often sends one event twice) are dropped.
 */
class PushReceiver(
    sessionStore: SessionStore,
    private val credStore: SessionStore,
    private val log: (String) -> Unit,
    private val onConnected: (Boolean) -> Unit = {},
    private val onEvent: (PushEvent, PushDevice?) -> Unit,
) {
    private val http = OkHttpClient.Builder().connectTimeout(15, TimeUnit.SECONDS).readTimeout(20, TimeUnit.SECONDS).build()
    private val cloud = EufyCloud(sessionStore, log, http)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    @Volatile private var mcs: McsClient? = null
    @Volatile private var devices: Map<String, PushDevice> = emptyMap()
    @Volatile private var devicesAt = 0L
    private val recent = LinkedHashMap<String, Long>()

    val connected: Boolean get() = mcs?.connected == true

    fun start() {
        scope.launch {
            var wait = 30_000L
            while (true) {
                try {
                    startOnce()
                    return@launch
                } catch (e: Exception) {
                    log("[push] start failed: ${e.message}; retrying in ${wait / 1000} s")
                    delay(wait)
                    wait = minOf(wait * 2, 600_000L)
                }
            }
        }
    }

    private suspend fun startOnce() {
        if (!cloud.loggedIn) throw PushException("not signed in")
        val saved = load()
        val creds = saved?.first ?: FcmRegistrar(http, log).register().also { save(it, emptyList()) }
        val ids = saved?.second ?: emptyList()
        // eufy wants the token on every start (the SDK does the same); harmless when it already has it.
        cloud.registerPushToken(creds.fcmToken)
        log("[push] token registered with eufy")
        refreshDevices()
        val c = McsClient(
            creds, ids, log,
            onIdsChanged = { save(creds, it) },
            onConnected = onConnected,
            onMessage = ::onMessage,
        )
        mcs = c
        c.start()
    }

    fun stop() {
        mcs?.stop()
        mcs = null
        scope.cancel()
    }

    /** The phone changed networks: the MCS socket is gone with the old one, so reconnect right away. */
    fun networkChanged() {
        mcs?.reconnectNow()
    }

    /** Forget the Google registration (sign-out). */
    fun forget() {
        stop()
        credStore.clear()
    }

    private fun onMessage(m: McsData) {
        log("[push] message: ${PushEvents.describe(m)}")
        val e = PushEvents.parse(m) ?: run {
            log("[push] message without an event (keys: ${m.appData.keys.joinToString()})")
            return
        }
        val key = "${e.deviceSn}:${e.code}:${e.uniqueId ?: e.sentMs / 10_000}"
        val now = System.currentTimeMillis()
        synchronized(recent) {
            recent.entries.removeAll { now - it.value > 30_000 }
            if (recent.containsKey(key)) return
            recent[key] = now
        }
        log("[push] event ${e.kind} (${e.code}) from ${e.deviceSn?.takeLast(4)}")
        scope.launch {
            var d = e.deviceSn?.let { devices[it] }
            if (d == null && now - devicesAt > 60_000) { runCatching { refreshDevices() }; d = e.deviceSn?.let { devices[it] } }
            onEvent(e, d ?: e.stationSn?.let { devices[it] })
        }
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

    private fun load(): Pair<PushCreds, List<String>>? {
        val j = parseJsonOrNull(credStore.load() ?: return null) ?: return null
        val c = j["creds"]
        val creds = PushCreds(
            fid = c["fid"].str ?: return null,
            androidId = c["androidId"].str ?: return null,
            securityToken = c["securityToken"].str ?: return null,
            fcmToken = c["fcmToken"].str ?: return null,
            createdAt = c["createdAt"].long ?: 0,
        )
        return creds to (j["persistentIds"].arr?.mapNotNull { it.str } ?: emptyList())
    }

    private fun save(c: PushCreds, ids: List<String>) {
        credStore.save(jsonString(mapOf(
            "creds" to mapOf("fid" to c.fid, "androidId" to c.androidId, "securityToken" to c.securityToken, "fcmToken" to c.fcmToken, "createdAt" to c.createdAt),
            "persistentIds" to ids.takeLast(200),
        )))
    }
}
