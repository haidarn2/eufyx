package dev.eufyfix.core.api

// The contract between the app and a backend. The app only talks to [EufyBackend]; two implementations:
//  - the native one (`dev.eufyfix.core.direct`): eufy cloud + P2P straight to the HomeBase, no PC needed
//  - a client of the eufy-fix Node server (app module), kept as a fallback and for comparison.
//
// Times: epoch milliseconds unless the name says otherwise. Days are "yyyy-MM-dd" in the station's zone.

enum class DeviceKind { CAMERA, HOMEBASE, LOCK, OTHER }

enum class CameraState { ON, OFF, OFFLINE }

data class Device(
    val sn: String,
    val name: String,
    val model: String,
    val kind: DeviceKind,
    val stationSn: String?,
    val channel: Int?,
    val capabilities: Set<String>,
    /** Readable properties by SDK-style name (battery, wifiRssi, enabled, nightVision, …), primitive values. */
    val props: Map<String, Any?>,
) {
    val battery: Int? get() = (props["battery"] as? Number)?.toInt()
    val wifiRssi: Int? get() = (props["wifiRssi"] as? Number)?.toInt()
    val state: CameraState
        get() = when {
            (wifiRssi ?: 0) <= -100 -> CameraState.OFFLINE
            props["enabled"] == false -> CameraState.OFF
            else -> CameraState.ON
        }
    val hasPtz: Boolean get() = "ptz" in capabilities
}

enum class VideoCodec(val mime: String) { H264("video/avc"), H265("video/hevc") }

enum class AudioCodec { AAC_LC, AAC_ELD, G711A }

/** Receives a stream's media. Called on a background thread; implementations must not block for long. */
interface MediaSink {
    /** One complete access unit, Annex-B. A keyframe carries its parameter sets (VPS/SPS/PPS). */
    fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray)

    /**
     * One audio frame. AAC_LC: an ADTS frame (header included). AAC_ELD: one raw access unit (no ADTS).
     * G711A: A-law bytes, 8 kHz mono.
     */
    fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec = AudioCodec.AAC_LC) {}

    /** Before the first frame of a seek: drop anything queued from the old position. */
    fun onFlush() {}

    /** The stream ended (`error == null`: normally, e.g. the end of recorded footage). */
    fun onEnd(error: Throwable?) {}
}

interface StreamHandle : AutoCloseable {
    /** Live: nothing. Playback: change position (epoch ms); `hold` shows one frame and pauses. */
    fun seek(timestampMs: Long, hold: Boolean = false) {}
    fun setSpeed(speed: Int) {}
    fun setAudio(on: Boolean) {}
    fun pause() {}
    fun resume() {}
}

data class RecordedEvent(
    val id: String,
    val sn: String,
    /** "yyyy-MM-dd HH:mm:ss", station local time. */
    val start: String,
    val end: String,
    val startSec: Int, // seconds since the day's midnight
    val endSec: Int,
    /** "person" | "vehicle" | "pet" | "motion" */
    val types: List<String>,
)

/** The HomeBase link for the stats panel: across the open P2P sessions to the camera's station. */
data class LinkStats(
    /** "local" | "remote" | "relay" | null */
    val route: String?,
    /** Last heartbeat round trip, ms (measured every 5 s). */
    val rttMs: Int?,
    val sessions: Int,
    /** Datagrams / bytes received so far by those sessions. */
    val datagrams: Long,
    val bytes: Long,
    /** Holes in the incoming sequence that had to be skipped (lost packets). */
    val gaps: Long,
)

/**
 * How far reconnecting to a camera's station has got (since the last network switch).
 * `stage`: "looking" (LAN search / asking the lookup servers) | "punching" (has the HomeBase's address, trying a
 * direct path) | "relay" (connecting through a eufy relay) | "securing" (connected, getting the session key) |
 * "connected". `path`: "LAN" | "direct" | "relay" once connected.
 */
data class ConnectStage(val stage: String, val path: String?)

/** A stretch of 24/7 footage, unix seconds. */
data class Range(val startSec: Long, val endSec: Long)

data class Picture(val jpeg: ByteArray, /** "yyyy-MM-dd HH:mm:ss" station local, if known */ val takenAt: String?)

sealed interface PtzOp {
    data class Move(val direction: String) : PtzOp // "left" | "right" | "up" | "down"
    data class Zoom(val level: Int) : PtzOp
    data object Home : PtzOp
    data class Preview(val preset: Int) : PtzOp // moves to a preset WITHOUT overwriting it (never "goto" on the S4)
    data class Aim(val x: Double, val y: Double) : PtzOp // 0..1 in the wide lens
}

interface EufyBackend : AutoCloseable {
    suspend fun devices(refresh: Boolean = false): List<Device>

    fun live(sn: String, sink: MediaSink, audio: Boolean = true): StreamHandle

    /** 24/7 footage from `beginSec` (unix seconds). */
    fun playback(sn: String, beginSec: Long, sink: MediaSink, speed: Int = 1, audio: Boolean = true): StreamHandle

    /**
     * One event recording, downloaded from the HomeBase and delivered as frames with their recorded
     * timestamps (as fast as it arrives: the app paces it). For cameras without 24/7 footage.
     */
    fun eventPlayback(sn: String, eventId: String, sink: MediaSink): StreamHandle

    suspend fun continuousRanges(sn: String, fromSec: Long, toSec: Long): List<Range>

    /** That day's finished event recordings, oldest first. `day` = "yyyy-MM-dd". */
    suspend fun events(sn: String, day: String): List<RecordedEvent>

    /** The picture of the camera's latest event (what the eufy app's device list shows). */
    suspend fun latestPicture(sn: String): Picture?

    /**
     * How the app is reaching this camera's HomeBase right now: "local" (on the same network), "remote" (over the
     * internet, directly), "relay" (over the internet through a eufy relay), or null when not connected / unknown.
     */
    fun route(sn: String): String? = null

    /** Link numbers for the stats panel (null when the backend can't tell). */
    fun linkStats(sn: String): LinkStats? = null

    /** Progress of the newest connection to the camera's station since the last network switch (null: none yet). */
    fun connectStage(sn: String): ConnectStage? = null

    /** One event's picture (the station keeps a snapshot in each event's folder); null if there's none. */
    suspend fun eventPicture(sn: String, eventId: String): Picture? = null

    /** A fresh snapshot (wakes a battery camera). */
    suspend fun snapshot(sn: String): Picture? = null

    suspend fun ptz(sn: String, op: PtzOp)

    suspend fun setProperty(sn: String, name: String, value: Any)
}

// ---- Sign-in (the native backend; the server backend signs in on the PC) ----------------------------

sealed interface AuthState {
    data object SignedOut : AuthState
    data object Working : AuthState
    /** eufy wants a captcha: show `image` (PNG/JPEG bytes) and send the characters to [EufyAuth.captcha]. */
    data class NeedCaptcha(val image: ByteArray, val retry: Boolean) : AuthState
    /** A one-time code was sent (`method`: "email" | "sms" | …): send it to [EufyAuth.verify]. */
    data class NeedCode(val method: String?) : AuthState
    data class SignedIn(val email: String?) : AuthState
    data class Failed(val message: String) : AuthState
}

/** Where a signed-in session (tokens, keys) is kept between launches. */
interface SessionStore {
    fun load(): String?
    fun save(json: String)
    fun clear()
}

interface EufyAuth {
    /** From a saved session if there is one (no network sign-in). */
    suspend fun resume(): AuthState
    suspend fun signIn(email: String, password: String, country: String): AuthState
    suspend fun captcha(answer: String): AuthState
    suspend fun verify(code: String): AuthState
    suspend fun signOut()
}
