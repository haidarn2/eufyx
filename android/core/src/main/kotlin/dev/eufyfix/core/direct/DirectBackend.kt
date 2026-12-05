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

    override suspend fun devices(refresh: Boolean): List<Device> = deviceInfos(refresh).map { it.device }

    internal suspend fun deviceInfos(refresh: Boolean = false): List<DeviceInfo> {
        if (!refresh && infos.isNotEmpty()) return infos
        return listLock.withLockCompat {
            if (!refresh && infos.isNotEmpty()) return@withLockCompat infos
            DeviceMapper.load(cloud).also { infos = it; fetchedAt = System.currentTimeMillis() }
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
        return Stations.StationAddr(st, did, DeviceMapper.freshestLanIp(s.raw), admin)
    }

    internal suspend fun controlSession(sn: String): P2PSession = stations.controlSession(stationAddr(sn))

    internal suspend fun cameraChannel(sn: String): Int {
        val i = info(sn)
        if (!i.attached) throw UnsupportedOperationException("$sn is not attached to a HomeBase (only HomeBase cameras are supported)")
        return i.channel ?: throw IllegalStateException("no channel for $sn")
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
                if (handle.closed) { session.close(); return@launch }
                val ls = LiveStream(session, channel, sink, handle.wantAudio, log) {
                    // Let the stop be acknowledged before the session ends.
                    scope.launch { delay(400); session.close() }
                }
                handle.stream = ls
                ls.start()
                if (handle.closed) ls.stop()
            } catch (e: Throwable) {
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
        ContinuousPlayback.ranges(this, sn, fromSec, toSec)

    override suspend fun events(sn: String, day: String): List<RecordedEvent> = db.events(sn, day)

    override suspend fun latestPicture(sn: String): Picture? = db.latestPicture(sn)

    override suspend fun snapshot(sn: String): Picture? = null

    override suspend fun ptz(sn: String, op: PtzOp) = Control.ptz(this, sn, op)

    override suspend fun setProperty(sn: String, name: String, value: Any) = Control.setProperty(this, sn, name, value)

    override fun close() {
        stations.closeAll()
        scope.cancel()
    }
}
