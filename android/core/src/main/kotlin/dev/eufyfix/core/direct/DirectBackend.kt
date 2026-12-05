package dev.eufyfix.core.direct

import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.Picture
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.Range
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.api.StreamHandle
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import okhttp3.OkHttpClient

/**
 * The native backend: eufy cloud HTTPS for the session and device list, P2P (UDP) straight to the HomeBase on the
 * LAN for everything else. Resumes a stored session ([SessionStore]); it never performs a password login by itself
 * (see [EufyCloud.login] for the explicit flow).
 *
 * Portions ported from @mega-yfue/eufy-sdk 0.6.0 (Apache-2.0); see NOTICE and PROTOCOL.md.
 */
class DirectBackend(
    store: SessionStore,
    private val log: (String) -> Unit = {},
    http: OkHttpClient? = null,
) : EufyBackend {
    val cloud = EufyCloud(store, log, http)
    internal val stations = Stations(cloud, log)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val listLock = Mutex()
    @Volatile private var infos: List<DeviceInfo> = emptyList()
    @Volatile private var fetchedAt = 0L
    internal val db by lazy { StationDb(this) }

    /** Whether a usable cached session is held (no network). */
    val loggedIn: Boolean get() = cloud.loggedIn

    override suspend fun devices(refresh: Boolean): List<Device> = io { deviceInfos(refresh).map { it.device } }

    internal suspend fun deviceInfos(refresh: Boolean = false): List<DeviceInfo> {
        if (!refresh && infos.isNotEmpty()) return infos
        return listLock.withLockCompat {
            if (!refresh && infos.isNotEmpty()) return@withLockCompat infos
            DeviceMapper.load(cloud).also { list ->
                infos = list; fetchedAt = System.currentTimeMillis()
                // Have each HomeBase's DSK key ready, so connecting from outside the LAN doesn't wait on it.
                // (Only stations: the cloud has keys for those, not for the cameras on them.)
                val stationSns = list.mapNotNull { it.stationSn }.toSet()
                for (d in list) if (d.sn in stationSns && d.p2pDid != null && !dskKeys.containsKey(d.sn)) fetchDsk(d.sn, d.raw)
            }
        }
    }

    internal suspend fun info(sn: String): DeviceInfo {
        deviceInfos().firstOrNull { it.sn == sn }?.let { return it }
        return deviceInfos(refresh = true).firstOrNull { it.sn == sn } ?: throw NoSuchElementException("no device $sn")
    }

    internal suspend fun stationAddr(sn: String): Stations.StationAddr {
        val st = info(sn).stationSn
        val s = deviceInfos().firstOrNull { it.sn == st } ?: throw NoSuchElementException("station $st is not in the device list")
        val did = s.p2pDid ?: throw IllegalStateException("no P2P id for station $st")
        val admin = info(sn).adminUserId ?: s.adminUserId ?: cloud.session?.userId ?: throw IllegalStateException("no account id for $st")
        return Stations.StationAddr(st, did, DeviceMapper.freshestLanIp(s.raw), admin, cloudLookup(st, s.raw))
    }

    /** stationSn -> (DSK key, when fetched). */
    private val dskKeys = java.util.concurrent.ConcurrentHashMap<String, Pair<String, Long>>()
    private val dskJobs = java.util.concurrent.ConcurrentHashMap<String, kotlinx.coroutines.Deferred<String?>>()

    /**
     * How to reach the station from anywhere: its DSK key (cached 12 h) and the lookup servers its `app_conn` names.
     * Null when either is missing (then only the LAN works). Waits at most 3 s for a key not fetched yet.
     */
    private suspend fun cloudLookup(stationSn: String, raw: kotlinx.serialization.json.JsonObject): CloudLookup? {
        val conn = raw["app_conn"].str?.takeIf { it.isNotEmpty() } ?: raw["p2p_conn"].str?.takeIf { it.isNotEmpty() } ?: return null
        val servers = runCatching { P2PWire.decodeCloudIps(conn) }.getOrDefault(emptyList())
            .map { java.net.InetSocketAddress(it, P2PWire.CLOUD_LOOKUP_PORT) }
        if (servers.isEmpty()) return null
        val key = dskKeys[stationSn]?.takeIf { System.currentTimeMillis() - it.second < 12 * 3600_000L }?.first
            ?: kotlinx.coroutines.withTimeoutOrNull(3_000) { fetchDsk(stationSn, raw).await() }
            ?: dskKeys[stationSn]?.first
            ?: return null
        return CloudLookup(key, servers)
    }

    /** One fetch at a time per station; the result is cached even if the asker stopped waiting. */
    private fun fetchDsk(stationSn: String, raw: kotlinx.serialization.json.JsonObject): kotlinx.coroutines.Deferred<String?> =
        dskJobs.compute(stationSn) { _, cur ->
            if (cur != null && cur.isActive) cur else scope.async {
                try {
                    cloud.dskKey(stationSn, raw["category"].str).also {
                        if (it != null) dskKeys[stationSn] = it to System.currentTimeMillis()
                        log("[remote] ${stationSn.takeLast(4)}: ${if (it != null) "reachable from outside the LAN (DSK key ready)" else "the cloud gave no DSK key: LAN only"}")
                    }
                } catch (e: Exception) {
                    log("[remote] no DSK key for ${stationSn.takeLast(4)}: ${e.message}")
                    null
                }
            }
        }!!

    internal suspend fun controlSession(sn: String): P2PSession = stations.controlSession(stationAddr(sn))

    internal suspend fun cameraChannel(sn: String): Int {
        val i = info(sn)
        if (!i.attached) throw UnsupportedOperationException("$sn is not attached to a HomeBase (only HomeBase cameras are supported)")
        return i.channel ?: throw IllegalStateException("no channel for $sn")
    }

    /**
     * Optional: connect to every HomeBase now (control session + one warm media session), so the first command and
     * the first live view skip the ~0.5 s P2P handshake. Safe to call repeatedly.
     */
    suspend fun warmUp(): Unit = io {
        val infos = deviceInfos()
        for (st in infos.filter { i -> infos.any { it.attached && it.stationSn == i.sn } }) {
            try {
                val addr = stationAddr(st.sn)
                stations.controlSession(addr)
                stations.prepareSpare(addr)
            } catch (e: Exception) {
                log("[backend] warm-up of ${st.sn.takeLast(4)} failed: ${e.message}")
            }
        }
    }

    /**
     * The app went to the background: drop the P2P sessions now. Android cuts a background app off the LAN
     * within seconds anyway, so keeping them only costs heartbeats and a reconnect storm later.
     */
    fun pause() = stations.closeSessions("the app went to the background")

    /** Back in front: reconnect the control sessions ahead of the first tap (no warm media session). */
    fun resume() {
        scope.launch {
            val infos = runCatching { deviceInfos() }.getOrNull() ?: return@launch
            for (st in infos.filter { i -> infos.any { it.attached && it.stationSn == i.sn } }) {
                runCatching { stations.controlSession(stationAddr(st.sn)) }
                    .onFailure { log("[backend] reconnect to ${st.sn.takeLast(4)} failed: ${it.message}") }
            }
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Live

    override fun live(sn: String, sink: MediaSink, audio: Boolean): StreamHandle {
        val handle = LiveHandle(audio)
        handle.job = scope.launch {
            try {
                val i = info(sn)
                if (i.device.kind != DeviceKind.CAMERA) throw UnsupportedOperationException("$sn is not a camera")
                if (i.device.props["enabled"] == false) throw IllegalStateException("the camera is switched off")
                val channel = cameraChannel(sn)
                val t0 = System.currentTimeMillis()
                val session = stations.mediaSession(stationAddr(sn), "${sn.takeLast(4)}/live")
                log("[live ${sn.takeLast(4)}] media session ready in ${System.currentTimeMillis() - t0} ms")
                if (handle.closed) { session.close("live closed before it started"); return@launch }
                val ls = LiveStream(session, channel, sink, handle.wantAudio, log) {
                    // Let the stop be acknowledged before the session ends.
                    scope.launch { delay(400); session.close("live stream ended") }
                }
                handle.stream = ls
                ls.start()
                if (handle.closed) ls.stop()
            } catch (e: Throwable) {
                log("[live ${sn.takeLast(4)}] failed to start: ${e.message ?: e}")
                if (!handle.closed) try { sink.onEnd(e) } catch (_: Exception) {}
            }
        }
        return handle
    }

    private class LiveHandle(@Volatile var wantAudio: Boolean) : StreamHandle {
        @Volatile var job: Job? = null
        @Volatile var stream: LiveStream? = null
        @Volatile var closed = false
        override fun setAudio(on: Boolean) { wantAudio = on; stream?.audio = on }
        override fun close() {
            if (closed) return
            closed = true
            stream?.stop() ?: job?.cancel()
        }
    }

    // ---------------------------------------------------------------------------------------------
    // Station database / playback (implemented in their own files)

    override fun playback(sn: String, beginSec: Long, sink: MediaSink, speed: Int, audio: Boolean): StreamHandle =
        ContinuousPlayback.open(this, scope, sn, beginSec, sink, speed, audio, log)

    override fun eventPlayback(sn: String, eventId: String, sink: MediaSink): StreamHandle =
        EventPlayback.open(this, scope, sn, eventId, sink, log)

    override suspend fun continuousRanges(sn: String, fromSec: Long, toSec: Long): List<Range> =
        io { ContinuousPlayback.ranges(this, sn, fromSec, toSec) }

    override suspend fun events(sn: String, day: String): List<RecordedEvent> = io { db.events(sn, day) }

    override suspend fun latestPicture(sn: String): Picture? = io { db.latestPicture(sn) }

    override suspend fun eventPicture(sn: String, eventId: String): Picture? = io { db.eventPicture(sn, eventId) }

    override suspend fun snapshot(sn: String): Picture? = null

    override suspend fun ptz(sn: String, op: PtzOp) = io { Control.ptz(this, sn, op) }

    override suspend fun setProperty(sn: String, name: String, value: Any) = io { Control.setProperty(this, sn, name, value) }

    /** All network work runs off the caller's thread (Android forbids sockets on the main thread). */
    private suspend inline fun <T> io(crossinline block: suspend () -> T): T = kotlinx.coroutines.withContext(Dispatchers.IO) { block() }

    override fun close() {
        stations.closeAll()
        scope.cancel()
    }
}
