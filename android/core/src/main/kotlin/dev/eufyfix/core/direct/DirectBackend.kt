package dev.eufyfix.core.direct

import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.Lens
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
    internal val log: (String) -> Unit = {},
    http: OkHttpClient? = null,
    /** Keeps the HomeBases' DSK keys between runs (so a cold start away from home doesn't wait on the cloud). */
    private val remoteKeys: SessionStore? = null,
) : EufyBackend {
    val cloud = EufyCloud(store, log, http)

    /**
     * The cloud's cipher keys (what a P2P session's level-2 key is opened with), kept in [remoteKeys] under
     * [CIPHERS_KEY] beside the DSK keys, so the first connect after a start doesn't wait for the cloud. A kept key that
     * no longer fits is noticed by the session, which asks the cloud again.
     */
    private val heldCiphers = java.util.concurrent.ConcurrentHashMap<Int, CipherKeys>()
    private val cipherStore = object : Stations.CipherStore {
        override fun load(): Map<Int, CipherKeys> {
            val o = remoteKeys?.load()?.let { kotlinx.serialization.json.Json.parseToJsonElement(it) as? kotlinx.serialization.json.JsonObject }
            for ((id, v) in (o?.get(CIPHERS_KEY) as? kotlinx.serialization.json.JsonObject).orEmpty()) {
                val n = id.toIntOrNull() ?: continue
                val keys = CipherKeys(v["ecc"].str, v["rsa"].str)
                if (keys.ecc != null || keys.rsa != null) heldCiphers[n] = keys
            }
            return HashMap(heldCiphers)
        }

        override fun save(all: Map<Int, CipherKeys>) {
            heldCiphers.clear()
            heldCiphers.putAll(all)
            saveDskKeys()
        }
    }
    internal val stations = Stations(cloud, log, if (remoteKeys != null) cipherStore else null)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val listLock = Mutex()
    @Volatile private var infos: List<DeviceInfo> = emptyList()
    @Volatile private var fetchedAt = 0L
    internal val db by lazy { StationDb(this) }
    private val faceRoster by lazy { Faces(this) }
    private val locks by lazy { LockControl(this) }

    /** Whether a usable cached session is held (no network). */
    val loggedIn: Boolean get() = cloud.loggedIn

    override suspend fun devices(refresh: Boolean): List<Device> = io { deviceInfos(refresh).map { it.device } }

    /**
     * On/off switches the station confirmed but the cloud list doesn't show yet (the HomeBase reports the change in
     * its own time). Shown over the cloud value until the cloud agrees, the cloud value changes some other way (the
     * eufy app), or 10 minutes pass.
     */
    private class PowerOverride(val on: Boolean, val cloudAtWrite: Any?, val at: Long)
    private val powerOverrides = java.util.concurrent.ConcurrentHashMap<String, PowerOverride>()

    private fun withPower(list: List<DeviceInfo>): List<DeviceInfo> {
        if (powerOverrides.isEmpty()) return list
        val now = System.currentTimeMillis()
        return list.map { i ->
            val o = powerOverrides[i.sn] ?: return@map i
            val cloud = i.device.props["enabled"]
            if (cloud == o.on || cloud != o.cloudAtWrite || now - o.at > 600_000L) {
                powerOverrides.remove(i.sn, o)
                i
            } else i.withProps(i.device.props + ("enabled" to o.on))
        }
    }

    /** Renames the station confirmed, shown until the cloud list has them too (or 10 minutes pass). */
    private class NameOverride(val name: String, val at: Long)
    private val nameOverrides = java.util.concurrent.ConcurrentHashMap<String, NameOverride>()

    private fun withNames(list: List<DeviceInfo>): List<DeviceInfo> {
        if (nameOverrides.isEmpty()) return list
        val now = System.currentTimeMillis()
        return list.map { i ->
            val o = nameOverrides[i.sn] ?: return@map i
            if (i.device.name == o.name || now - o.at > 600_000L) { nameOverrides.remove(i.sn, o); i }
            else DeviceInfo(i.device.copy(name = o.name), i.raw, i.stationSn, i.channel, i.p2pDid, i.adminUserId, i.params)
        }
    }

    internal suspend fun deviceInfos(refresh: Boolean = false): List<DeviceInfo> = withNames(withPower(cloudInfos(refresh)))

    override suspend fun deviceDetails(sn: String): dev.eufyfix.core.api.StationDetails = io { StationInfo.details(info(sn)) }

    override suspend fun renameDevice(sn: String, name: String) = io {
        Control.rename(this, sn, name)
        nameOverrides[sn] = NameOverride(name.trim(), System.currentTimeMillis())
        log("[control ${sn.takeLast(4)}] renamed")
    }

    private suspend fun cloudInfos(refresh: Boolean): List<DeviceInfo> {
        if (!refresh && infos.isNotEmpty()) return infos
        return listLock.withLockCompat {
            if (!refresh && infos.isNotEmpty()) return@withLockCompat infos
            DeviceMapper.load(cloud).also { list ->
                infos = list; fetchedAt = System.currentTimeMillis()
                dev.eufyfix.core.api.HomeTime.setFrom(list.map { it.device })
                // Have each HomeBase's DSK key ready, so connecting from outside the LAN doesn't wait on it.
                // (Only stations: the cloud has keys for those, not for the cameras on them.)
                val stationSns = list.mapNotNull { it.stationSn }.toSet()
                for (d in list) if (d.sn in stationSns && d.p2pDid != null && dskKeys[d.sn].let { it == null || !it.usable || it.stale }) fetchDsk(d.sn, d.raw)
            }
        }
    }

    internal suspend fun info(sn: String): DeviceInfo {
        deviceInfos().firstOrNull { it.sn == sn }?.let { return it }
        return deviceInfos(refresh = true).firstOrNull { it.sn == sn } ?: throw NoSuchElementException("no device ${sn.takeLast(4)}")
    }

    internal suspend fun stationAddr(sn: String): Stations.StationAddr {
        val st = info(sn).stationSn
        val s = deviceInfos().firstOrNull { it.sn == st } ?: throw NoSuchElementException("station ${st.takeLast(4)} is not in the device list")
        val did = s.p2pDid ?: throw IllegalStateException("no P2P id for station ${st.takeLast(4)}")
        val admin = info(sn).adminUserId ?: s.adminUserId ?: cloud.session?.userId ?: throw IllegalStateException("no account id for ${st.takeLast(4)}")
        return Stations.StationAddr(st, did, DeviceMapper.freshestLanIp(s.raw), admin, cloudLookup(st, s.raw))
    }

    /** A station's DSK key, when it was fetched and when it expires (epoch ms; null = unknown). */
    private class Dsk(val key: String, val at: Long, val expires: Long?) {
        val usable get() = expires == null || System.currentTimeMillis() < expires - 600_000L
        val stale get() = System.currentTimeMillis() - at > 12 * 3600_000L
    }

    /** stationSn -> DSK key, loaded from [remoteKeys] on first use: a Keystore decrypt, kept off the main thread at start. */
    private val dskKeys by lazy { java.util.concurrent.ConcurrentHashMap<String, Dsk>().also { m ->
        runCatching {
            val o = remoteKeys?.load()?.let { kotlinx.serialization.json.Json.parseToJsonElement(it) as? kotlinx.serialization.json.JsonObject } ?: return@runCatching
            for ((sn, v) in o) {
                val key = v["key"].str ?: continue
                m[sn] = Dsk(key, v["at"]?.toPlain()?.toString()?.toDoubleOrNull()?.toLong() ?: 0L, v["expires"]?.toPlain()?.toString()?.toDoubleOrNull()?.toLong())
            }
        }
    } }

    private fun saveDskKeys() {
        val store = remoteKeys ?: return
        runCatching {
            val o = kotlinx.serialization.json.buildJsonObject {
                for ((sn, d) in dskKeys) put(sn, kotlinx.serialization.json.buildJsonObject {
                    put("key", kotlinx.serialization.json.JsonPrimitive(d.key))
                    put("at", kotlinx.serialization.json.JsonPrimitive(d.at))
                    d.expires?.let { put("expires", kotlinx.serialization.json.JsonPrimitive(it)) }
                })
                if (heldCiphers.isNotEmpty()) put(CIPHERS_KEY, kotlinx.serialization.json.buildJsonObject {
                    for ((id, k) in heldCiphers) put(id.toString(), kotlinx.serialization.json.buildJsonObject {
                        k.ecc?.let { put("ecc", kotlinx.serialization.json.JsonPrimitive(it)) }
                        k.rsa?.let { put("rsa", kotlinx.serialization.json.JsonPrimitive(it)) }
                    })
                })
            }
            store.save(o.toString())
        }
    }
    private val dskJobs = java.util.concurrent.ConcurrentHashMap<String, kotlinx.coroutines.Deferred<String?>>()
    // When the cloud last said it has no key for a station: asked again only after a minute, so address builds in
    // between don't each wait for it.
    private val dskMissAt = java.util.concurrent.ConcurrentHashMap<String, Long>()

    /**
     * How to reach the station from anywhere: its DSK key and the lookup servers its `app_conn` names. Null when
     * either is missing (then only the LAN works). A key kept from before is used until it expires (refreshed in
     * the background once it's 12 h old); without one, waits at most 3 s for the cloud.
     */
    private suspend fun cloudLookup(stationSn: String, raw: kotlinx.serialization.json.JsonObject): CloudLookup? {
        val conn = raw["app_conn"].str?.takeIf { it.isNotEmpty() } ?: raw["p2p_conn"].str?.takeIf { it.isNotEmpty() } ?: return null
        val servers = runCatching { P2PWire.decodeCloudIps(conn) }.getOrDefault(emptyList())
            .map { java.net.InetSocketAddress(it, P2PWire.CLOUD_LOOKUP_PORT) }
        if (servers.isEmpty()) return null
        val held = dskKeys[stationSn]?.takeIf { it.usable }
        if (held != null && held.stale) fetchDsk(stationSn, raw)
        if (held == null && dskMissAt[stationSn]?.let { System.currentTimeMillis() - it < 60_000 } == true) return null
        val key = held?.key
            ?: kotlinx.coroutines.withTimeoutOrNull(3_000) { fetchDsk(stationSn, raw).await() }
            ?: return null
        return CloudLookup(key, servers)
    }

    /** One fetch at a time per station; the result is cached even if the asker stopped waiting. */
    private fun fetchDsk(stationSn: String, raw: kotlinx.serialization.json.JsonObject): kotlinx.coroutines.Deferred<String?> =
        dskJobs.compute(stationSn) { _, cur ->
            if (cur != null && cur.isActive) cur else scope.async {
                try {
                    val got = cloud.dskKey(stationSn, raw["category"].str)
                    if (got != null) {
                        dskKeys[stationSn] = Dsk(got.first, System.currentTimeMillis(), got.second)
                        dskMissAt.remove(stationSn)
                        saveDskKeys()
                    } else dskMissAt[stationSn] = System.currentTimeMillis()
                    log("[remote] ${stationSn.takeLast(4)}: ${if (got != null) "reachable from outside the LAN (DSK key ready)" else "the cloud gave no DSK key: LAN only"}")
                    got?.first
                } catch (e: Exception) {
                    log("[remote] no DSK key for ${stationSn.takeLast(4)}: ${e.message}")
                    null
                }
            }
        }!!

    // An open session is used as it is: building the address first could wait up to 3 s on the cloud for a DSK key
    // (no key held), on every PTZ step or read.
    internal suspend fun controlSession(sn: String): P2PSession =
        stations.openControlSession(info(sn).stationSn) ?: stations.controlSession(stationAddr(sn))

    /** The camera's channel on its station: its HomeBase's, or (a camera that is its own station) its own, 0 when unstated. */
    internal suspend fun cameraChannel(sn: String): Int {
        val i = info(sn)
        if (!i.attached) return i.channel ?: 0
        return i.channel ?: throw IllegalStateException("no channel for ${sn.takeLast(4)}")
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

    /**
     * The phone switched networks (Wi-Fi <-> mobile data, another Wi-Fi): connect over the new one now (new requests
     * get new sessions), and let the old sessions, pinned to the old network, finish handing over (see
     * [Stations.retire]) rather than waiting 15 s for a heartbeat to give up.
     */
    override fun linkStalled(sn: String) {
        log("[backend] stream from ${sn.takeLast(4)} stalled: new sessions from here on")
        stations.retire("a stream stalled on it")
    }

    fun networkChanged() {
        stations.retire("the phone switched networks")
        resume()
    }

    override fun linkStats(sn: String): dev.eufyfix.core.api.LinkStats {
        val st = infos.firstOrNull { it.sn == sn }?.stationSn ?: sn
        val ss = stations.sessionsOf(st)
        return dev.eufyfix.core.api.LinkStats(
            route = route(sn),
            rttMs = ss.mapNotNull { it.rttMs }.minOrNull(),
            sessions = ss.size,
            datagrams = ss.sumOf { it.rxDatagrams },
            bytes = ss.sumOf { it.rxBytes },
            gaps = ss.sumOf { it.gapsSkipped },
        )
    }

    override fun sessions(sn: String): List<dev.eufyfix.core.api.SessionInfo> {
        val st = infos.firstOrNull { it.sn == sn }?.stationSn ?: sn
        return stations.sessionsOf(st).sortedBy { it.createdAtMs }.map { s ->
            dev.eufyfix.core.api.SessionInfo(
                label = s.label, path = s.path, peer = s.peer?.let { "${it.address.hostAddress}:${it.port}" },
                connectedAtMs = s.connectedAtMs, rttMs = s.rttMs, datagrams = s.rxDatagrams, bytes = s.rxBytes,
                gaps = s.gapsSkipped, level2 = s.hasLevel2Key,
            )
        }
    }

    override suspend fun stationDetails(sn: String): dev.eufyfix.core.api.StationDetails = io { StationInfo.details(info(info(sn).stationSn)) }

    override suspend fun storageInfo(sn: String, fresh: Boolean): dev.eufyfix.core.api.StorageInfo = io { StationInfo.storage(this, sn, fresh) }

    override fun connectStage(sn: String): dev.eufyfix.core.api.ConnectStage? {
        val st = infos.firstOrNull { it.sn == sn }?.stationSn ?: sn
        val (stage, path) = stations.connectStage(st) ?: return null
        return dev.eufyfix.core.api.ConnectStage(stage, path)
    }

    override fun route(sn: String): String? {
        val st = infos.firstOrNull { it.sn == sn }?.stationSn ?: sn
        return when (stations.path(st)) {
            "LAN" -> "local"
            "direct" -> "remote"
            "relay" -> "relay"
            else -> null
        }
    }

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

    override fun live(sn: String, sink: MediaSink, audio: Boolean, lens: Lens): StreamHandle {
        val handle = LiveHandle(audio)
        handle.job = scope.launch {
            try {
                val i = info(sn)
                if (i.device.kind != DeviceKind.CAMERA) throw UnsupportedOperationException("${sn.takeLast(4)} is not a camera")
                if (i.device.props["enabled"] == false) throw IllegalStateException("the camera is switched off")
                val channel = cameraChannel(sn)
                val t0 = System.currentTimeMillis()
                // A camera that is its own station streams over its one session, as the SDK does (no second session,
                // no spare: a battery camera would stay awake for it); a HomeBase camera gets a session of its own.
                val own = !i.attached
                val session = if (own) controlSession(sn) else stations.mediaSession(stationAddr(sn), "${sn.takeLast(4)}/live")
                log("[live ${sn.takeLast(4)}] ${if (own) "own" else "media"} session ready in ${System.currentTimeMillis() - t0} ms")
                if (handle.closed) { if (!own) session.close("live closed before it started"); return@launch }
                // Only the dual-lens S4 takes lens fields (and needs them: it remembers the last choice).
                val ls = LiveStream(session, channel, sink, handle.wantAudio, log, if (LiveStream.isDualLens(i.model)) lens else null, ownSession = own) {
                    // Let the stop be acknowledged before the session ends.
                    if (!own) scope.launch { delay(400); session.close("live stream ended") }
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

    override fun recordingUnderWay(sn: String, path: String?, atSec: Long, sink: MediaSink): StreamHandle =
        EventPlayback.openUnderWay(this, scope, sn, path, atSec, sink, log)

    override suspend fun continuousRanges(sn: String, fromSec: Long, toSec: Long): List<Range> =
        io { ContinuousPlayback.ranges(this, sn, fromSec, toSec) }

    override suspend fun events(sn: String, day: String): List<RecordedEvent> = io { db.events(sn, day) }

    override suspend fun events(sn: String, day: String, fresh: Boolean): List<RecordedEvent> = io { db.events(sn, day, fresh) }

    override suspend fun people(sn: String): Map<String, String> = io { db.people(sn) }

    override suspend fun faces(sn: String, fresh: Boolean): List<dev.eufyfix.core.api.Person> = io { faceRoster.list(sn, fresh) }

    override suspend fun facePicture(sn: String, personId: String): Picture? = io { faceRoster.picture(sn, personId) }

    override suspend fun setFavorite(sn: String, eventId: String, favorite: Boolean) = io { EventEdits.setFavorite(this, sn, eventId, favorite) }

    override suspend fun deleteEvents(sn: String, eventIds: List<String>): dev.eufyfix.core.api.DeleteResult = io { EventEdits.delete(this, sn, eventIds) }

    override suspend fun lockDoor(sn: String, lock: Boolean): dev.eufyfix.core.api.LockResult = io { locks.lockDoor(sn, lock) }

    override suspend fun autoLock(sn: String): dev.eufyfix.core.api.AutoLock = io { locks.autoLock(sn) }

    override suspend fun setAutoLock(sn: String, enabled: Boolean, delaySeconds: Int): dev.eufyfix.core.api.AutoLock = io { locks.setAutoLock(sn, enabled, delaySeconds) }

    override suspend fun latestPicture(sn: String): Picture? = io { db.latestPicture(sn) }

    override suspend fun eventPicture(sn: String, eventId: String): Picture? = io { db.eventPicture(sn, eventId) }

    override suspend fun snapshot(sn: String): Picture? = null

    override suspend fun ptz(sn: String, op: PtzOp) = io { Control.ptz(this, sn, op) }

    override suspend fun goToPreset(sn: String, preset: Int?, current: Int?): Int = io { Control.goToPreset(this, sn, preset, current) }

    override suspend fun ptzPresets(sn: String): List<dev.eufyfix.core.api.PtzPreset> = io { Control.presetList(this, sn) }

    override suspend fun presetPicture(sn: String, preset: Int): Picture? = io { Control.presetPicture(this, sn, preset) }

    override suspend fun ptzSettings(sn: String): dev.eufyfix.core.api.PtzSettings = io { Control.ptzSettings(info(sn).params) }

    override suspend fun calibratePtz(sn: String): dev.eufyfix.core.api.Calibration = io { Control.calibrate(this, sn) }

    /**
     * Store a setting the station just accepted in eufy's cloud copy too, as the eufy app does (see
     * [EufyCloud.uploadDevsParams]); otherwise a camera restart brings the old value back. In the background: a
     * failed upload never fails the change itself; it's logged and tried once more a little later.
     */
    @Volatile var storeSettingsInCloud = true

    private fun storeInCloud(sn: String, name: String, value: Any) {
        if (!storeSettingsInCloud) return
        scope.launch {
            try {
                val i = info(sn)
                val p = Control.cloudParam(name, value, i.model, i.attached, i.raw["device_type"].int, i.params.keys) ?: return@launch
                storeParamsInCloud(sn, name, listOf(p))
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                log("[control ${sn.takeLast(4)}] $name not stored in the cloud: ${e.message}")
            }
        }
    }

    /** [storeInCloud] for params already worked out (the camera settings' writes, [DeviceSettings.Plan.cloud]). */
    private fun storeParamsInCloud(sn: String, name: String, params: List<EufyCloud.CloudParam>) {
        if (!storeSettingsInCloud || params.isEmpty()) return
        scope.launch {
            try {
                val i = info(sn)
                for (attempt in 0..1) {
                    try {
                        cloud.uploadDevsParams(sn, i.stationSn, params)
                        log("[control ${sn.takeLast(4)}] $name stored in the cloud (param ${params.joinToString(",") { it.type.toString() }})")
                        return@launch
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        log("[control ${sn.takeLast(4)}] storing $name in the cloud failed${if (attempt == 0) ", trying again in 30 s" else " again; the camera has it, the cloud copy may not"}: ${e.message}")
                        if (attempt == 0) delay(30_000)
                    }
                }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                log("[control ${sn.takeLast(4)}] $name not stored in the cloud: ${e.message}")
            }
        }
    }

    override suspend fun cameraSettings(sn: String, fresh: Boolean): dev.eufyfix.core.api.CameraSettings? = io { DeviceSettings.read(this, sn, fresh) }

    override suspend fun setCameraSetting(sn: String, key: String, value: Int) = io {
        val plan = DeviceSettings.set(this, sn, key, value)
        storeParamsInCloud(sn, key, plan.cloud)
    }

    override suspend fun snooze(sn: String, minutes: Int): dev.eufyfix.core.api.Snooze? = io {
        val (plan, snooze) = DeviceSettings.snooze(this, sn, minutes)
        storeParamsInCloud(sn, "snooze", plan.cloud)
        snooze
    }

    override suspend fun wifiSignalTest(sn: String, first: (Int) -> Unit): Int = io { DeviceSettings.signalTest(this, sn, first) }

    override suspend fun activityZones(sn: String, fresh: Boolean): dev.eufyfix.core.api.ActivityZones? = io { DeviceSettings.zones(this, sn, fresh) }

    override suspend fun setActivityZones(sn: String, list: dev.eufyfix.core.api.ZoneList) = io {
        val plan = DeviceSettings.setZones(this, sn, list)
        storeParamsInCloud(sn, "activity zones", plan.cloud)
    }

    override suspend fun setProperty(sn: String, name: String, value: Any) = io {
        Control.setProperty(this, sn, name, value)
        storeInCloud(sn, name, value)
        if (name == "enabled") {
            val on = Control.asOn(value)
            val cloud = cloudInfos(false).firstOrNull { it.sn == sn }?.device?.props?.get("enabled")
            powerOverrides[sn] = PowerOverride(on, cloud, System.currentTimeMillis())
            log("[control ${sn.takeLast(4)}] switched ${if (on) "on" else "off"}")
        }
    }

    /** All network work runs off the caller's thread (Android forbids sockets on the main thread). */
    private suspend inline fun <T> io(crossinline block: suspend () -> T): T = kotlinx.coroutines.withContext(Dispatchers.IO) { block() }

    private companion object {
        /** The entry of the remote-keys store that holds the cipher keys (no station serial looks like it). */
        const val CIPHERS_KEY = "_ciphers"
    }

    override fun close() {
        stations.closeAll()
        runCatching { db.close() }
        scope.cancel()
    }
}
