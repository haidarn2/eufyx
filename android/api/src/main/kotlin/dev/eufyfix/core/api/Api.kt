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
    /**
     * The eufyCam S4 (T8172): two lenses in one picture, and the pan/tilt extras built and measured on it alone
     * (go-anywhere aim, tracking, linkage, calibration, cruise, default angle). Other pan/tilt cameras get the pad,
     * zoom, turn speed and presets.
     */
    val dualLens: Boolean get() = model.startsWith("T8172")
    /** The HomeBase's time-zone rule (POSIX TZ), when the cloud record has one. */
    val timeZone: String? get() = props["timeZone"] as? String
    /** The camera can be switched on/off from the app (`setProperty(sn, "enabled", Boolean)`). */
    val canSwitchPower: Boolean get() = "power" in capabilities
    /** A lock's bolt as the cloud last heard it (param 6000: "4" locked, "3" unlocked); null = unknown / not a lock. */
    val locked: Boolean?
        get() = when ((props["lockState"] as? String)?.trim()) { "4" -> true; "3" -> false; else -> null }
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
    /** Marked as a favourite (the row's `has_lock`). */
    val favorite: Boolean = false,
    /** The station's person ids recognised in it (see [EufyBackend.faces]). */
    val personIds: List<String> = emptyList(),
)

/** A face the HomeBase knows: a named person, or a stranger it auto-named ("Stranger12"). */
data class Person(
    val id: String,
    /** As the HomeBase names it (null when it has none). */
    val name: String?,
    val stranger: Boolean,
    /** When a face of theirs was last added or updated, "yyyy-MM-dd HH:mm:ss" station time (null: unknown). */
    val lastSeen: String?,
    /** How many face pictures the HomeBase keeps for them. */
    val faces: Int,
    /** When each of those pictures was taken, newest first ("yyyy-MM-dd HH:mm:ss" station time). */
    val seenAt: List<String> = emptyList(),
)

/** What a delete did: the ids the station no longer lists, and those still there afterwards. */
data class DeleteResult(val deleted: List<String>, val remaining: List<String>, val code: Int?)

/** A lock's auto-lock setting as the lock reports it. */
data class AutoLock(val enabled: Boolean, val delaySeconds: Int)

/**
 * How a lock/unlock went: `confirmed` = the lock answered with status 0; `status` its answer (null = no answer, the
 * command may still have worked: check the state); `message` a line for the user.
 */
data class LockResult(val confirmed: Boolean, val status: Int?, val message: String)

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

/** One open P2P session to a station, for the HomeBase page. */
data class SessionInfo(
    /** What it's for, e.g. "1a2b" (control) or "1a2b/live". */
    val label: String,
    /** "LAN" | "direct" | "relay" | null (still connecting) */
    val path: String?,
    /** The station's address as this session reaches it ("host:port"; null before connecting). */
    val peer: String?,
    val connectedAtMs: Long,
    val rttMs: Int?,
    val datagrams: Long,
    val bytes: Long,
    val gaps: Long,
    /** Whether the session holds the level-2 (AES-GCM) key. */
    val level2: Boolean,
)

/** A station param as the cloud reports it. */
data class StationParam(
    val id: Int,
    /** The SDK's name for it (null when unknown). */
    val name: String?,
    /** As text; JSON-encoded params decoded (base64 undone), secrets inside them masked. */
    val value: String,
    /** When the cloud last saw it change (epoch seconds), if it says. */
    val updatedSec: Long?,
)

/** A station's cloud facts for the HomeBase page. Secrets (keys, passwords, P2P ids, account details) are left out. */
data class StationDetails(
    val sn: String,
    /** The device record's fields, nested objects flattened as "a.b", values as text (params not included). */
    val record: Map<String, String>,
    val params: List<StationParam>,
    /** The LAN address the app tries first (the freshest private IPv4 among the params, else the record's). */
    val lanIp: String?,
)

/** One storage device in a station (sizes in MB as the station reports them). */
data class StorageDisk(
    /** "emmc" | "hdd" | "removable" */
    val kind: String,
    val totalMb: Double?,
    /** Taken by recordings. */
    val videoMb: Double?,
    /** Space recordings can still use. */
    val freeMb: Double?,
    /** Kept for the system. */
    val systemMb: Double?,
    /** 1 or 2: healthy (eufy app's reading); other values: needs attention. */
    val health: Int?,
    val workStatus: Int?,
    /** HDD: `parted_status` (1 ready, 0 no disk, 2 formatting, 7 bad, …). */
    val partedStatus: Int?,
    /** Drive model, when the station names it. */
    val model: String?,
    /** Every field the station sent for this disk, as text. */
    val fields: Map<String, String>,
)

data class StorageInfo(val disks: List<StorageDisk>, /** the whole answer, flattened */ val raw: Map<String, String>)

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
    /** Save the current position into preset slot `preset` (0-based), overwriting it. Only ever on the user's explicit long-press. */
    data class SavePreset(val preset: Int) : PtzOp
    /** Delete a saved preset (after the user confirms). */
    data class DeletePreset(val preset: Int) : PtzOp
    /** Make a saved preset the home position (the camera takes the one it is parked on: move there first). */
    data class SetHomePreset(val preset: Int) : PtzOp
    /** How fast a step turns: 1 slow, 3 mid, 5 fast (1–5). */
    data class TurnSpeed(val speed: Int) : PtzOp
    /** Auto-tracking: the PTZ lens follows a person it detects. */
    data class Tracking(val on: Boolean) : PtzOp
    /** Bullet→PTZ linkage (dual-lens cameras): the PTZ lens turns to what the wide lens detects. */
    data class Linkage(val on: Boolean) : PtzOp
    /** Auto-cruise through the saved presets. */
    data class AutoCruise(val on: Boolean) : PtzOp
    /** Play the cruise route (the saved presets) once. Moves the camera. */
    data object CruiseOnce : PtzOp
    /** One 360° look around. Moves the camera. */
    data object LookAround : PtzOp
    /** Return to the default angle (home) after a while without moves. */
    data class DefaultAngle(val on: Boolean) : PtzOp
    /** How long without moves before it returns: 10, 20, 40, 60, 120 or 300 s. */
    data class DefaultAngleIdle(val seconds: Int) : PtzOp
}

/** A PTZ preset slot as the camera lists it (`id` 0-based; `zoom` the zoom it was saved with, 1–8). */
data class PtzPreset(val id: Int, val enabled: Boolean, val isDefault: Boolean, val zoom: Int)

/**
 * PTZ settings as the camera last reported them (its params); null = not reported, so the app shows the value last
 * set from here, else eufy's default.
 */
data class PtzSettings(
    val speed: Int? = null,
    val tracking: Boolean? = null,
    val linkage: Boolean? = null,
    val autoCruise: Boolean? = null,
    val defaultAngle: Boolean? = null,
    val idleSeconds: Int? = null,
)

/** How a pan/tilt calibration went: `done` = the camera reported it finished; `code` its result; `ms` how long. */
data class Calibration(val done: Boolean, val code: Int?, val ms: Long)

/**
 * What a dual-lens camera (the S4, T8172) sends live. The camera remembers the last choice for starts that don't
 * say, so every S4 start says. Other cameras ignore it. Ids are what the app stores.
 *  - BOTH: both lenses stacked (wide over PTZ, e.g. 1280×1440), the app crops or lays them out;
 *  - WIDE / PTZ: that lens alone (1280×720), the cheapest picture;
 *  - PIP_WIDE: the wide lens with the PTZ lens inset in its bottom-right corner ([PIP_INSET], thousandths);
 *  - PIP_PTZ: the PTZ lens with the wide lens inset top-left.
 */
enum class Lens(val id: String) {
    BOTH("both"), WIDE("wide"), PTZ("ptz"), PIP_WIDE("pip"), PIP_PTZ("pipptz");

    /** The wide lens fills the frame (a single-lens or PiP picture, not the stacked one). */
    val wideMain: Boolean get() = this == WIDE || this == PIP_WIDE
    /** The PTZ lens is somewhere in a non-stacked picture. */
    val showsPtz: Boolean get() = this == PTZ || this == PIP_WIDE || this == PIP_PTZ

    companion object {
        fun of(id: String?): Lens = entries.firstOrNull { it.id == id } ?: BOTH
        /** Where PIP_WIDE puts the PTZ lens: x0, y0, x1, y1 as fractions of the frame. */
        val PIP_INSET = floatArrayOf(0.65f, 0.65f, 1f, 1f)
    }
}

interface EufyBackend : AutoCloseable {
    suspend fun devices(refresh: Boolean = false): List<Device>

    /** `lens`: what a dual-lens camera sends (see [Lens]); other cameras ignore it. */
    fun live(sn: String, sink: MediaSink, audio: Boolean = true, lens: Lens = Lens.BOTH): StreamHandle

    /** 24/7 footage from `beginSec` (unix seconds). */
    fun playback(sn: String, beginSec: Long, sink: MediaSink, speed: Int = 1, audio: Boolean = true): StreamHandle

    /**
     * One event recording, downloaded from the HomeBase and delivered as frames with their recorded
     * timestamps (as fast as it arrives: the app paces it). For cameras without 24/7 footage.
     */
    fun eventPlayback(sn: String, eventId: String, sink: MediaSink): StreamHandle

    /**
     * An event recording still being written (a notification's, before the HomeBase lists it): from its start,
     * following it until it ends. `path` is the station's file when the notification gave it, else the recording
     * under way around `atSec` (unix seconds) is looked for. Ends with an error when there is none.
     */
    fun recordingUnderWay(sn: String, path: String?, atSec: Long, sink: MediaSink): StreamHandle =
        throw UnsupportedOperationException("not supported")

    suspend fun continuousRanges(sn: String, fromSec: Long, toSec: Long): List<Range>

    /** That day's finished event recordings, oldest first. `day` = "yyyy-MM-dd". */
    suspend fun events(sn: String, day: String): List<RecordedEvent>

    /** The same, read again from the station now (not a cached answer): e.g. for an event that just happened. */
    suspend fun events(sn: String, day: String, fresh: Boolean): List<RecordedEvent> = events(sn, day)

    /** The people the camera's HomeBase recognises: person id -> name (empty when unknown). */
    suspend fun people(sn: String): Map<String, String> = emptyMap()

    /** The faces the device's HomeBase knows (named people and strangers), read-only; `fresh` skips the cache. */
    suspend fun faces(sn: String, fresh: Boolean = false): List<Person> = emptyList()

    /** A person's newest face picture from the HomeBase (null when there's none). */
    suspend fun facePicture(sn: String, personId: String): Picture? = null

    /** Mark or unmark an event as a favourite. Only on the user's explicit tap. */
    suspend fun setFavorite(sn: String, eventId: String, favorite: Boolean): Unit = throw UnsupportedOperationException("favourites aren't available")

    /** Delete event recordings from the HomeBase (not 24/7 footage). Only after the user confirms. */
    suspend fun deleteEvents(sn: String, eventIds: List<String>): DeleteResult = throw UnsupportedOperationException("deleting isn't available")

    /** Lock (`lock` = true) or unlock a smart lock. Only on the user's confirmed request. */
    suspend fun lockDoor(sn: String, lock: Boolean): LockResult = throw UnsupportedOperationException("locks aren't available")

    /** A lock's auto-lock setting, asked from the lock itself (opens a short session to it); null when unsupported. */
    suspend fun autoLock(sn: String): AutoLock? = null

    /** Change a lock's auto-lock (read-modify-write on the lock); returns the setting read back. Only on the user's request. */
    suspend fun setAutoLock(sn: String, enabled: Boolean, delaySeconds: Int): AutoLock = throw UnsupportedOperationException("auto-lock isn't available")

    /** The picture of the camera's latest event (what the eufy app's device list shows). */
    suspend fun latestPicture(sn: String): Picture?

    /**
     * How the app is reaching this camera's HomeBase right now: "local" (on the same network), "remote" (over the
     * internet, directly), "relay" (over the internet through a eufy relay), or null when not connected / unknown.
     */
    fun route(sn: String): String? = null

    /** Link numbers for the stats panel (null when the backend can't tell). */
    fun linkStats(sn: String): LinkStats? = null

    /**
     * A stream from the camera's station stopped arriving although its connection looks up (seen after a Wi-Fi
     * roam between mesh nodes: the HomeBase stops answering on the existing sessions). Drop them so the next
     * stream starts on a fresh one.
     */
    fun linkStalled(sn: String) {}

    /** Progress of the newest connection to the camera's station since the last network switch (null: none yet). */
    fun connectStage(sn: String): ConnectStage? = null

    /** The open P2P sessions to this device's station (empty when the backend can't tell). */
    fun sessions(sn: String): List<SessionInfo> = emptyList()

    /** A station's cloud record and params for the HomeBase page (null when the backend can't tell). Read-only. */
    suspend fun stationDetails(sn: String): StationDetails? = null

    /** A camera's (or any device's) own cloud record and params, for its details page; secrets left out. */
    suspend fun deviceDetails(sn: String): StationDetails? = null

    /** Rename a camera (the HomeBase passes the new name on to eufy's cloud). */
    suspend fun renameDevice(sn: String, name: String): Unit = throw UnsupportedOperationException("renaming isn't available")

    /** A station's storage (eMMC / hard drive), asked over P2P (`fresh`: skip the 30 s cache). Read-only; null when not supported. */
    suspend fun storageInfo(sn: String, fresh: Boolean = false): StorageInfo? = null

    /** One event's picture (the station keeps a snapshot in each event's folder); null if there's none. */
    suspend fun eventPicture(sn: String, eventId: String): Picture? = null

    /** A fresh snapshot (wakes a battery camera). */
    suspend fun snapshot(sn: String): Picture? = null

    suspend fun ptz(sn: String, op: PtzOp)

    /** Move to preset `preset` (null: home) at the zoom it was saved with; returns that zoom (1–8). */
    suspend fun goToPreset(sn: String, preset: Int?, current: Int? = null): Int { ptz(sn, preset?.let { PtzOp.Preview(it) } ?: PtzOp.Home); return 1 }

    /** The camera's preset slots (read-only query); empty when the backend can't list them. */
    suspend fun ptzPresets(sn: String): List<PtzPreset> = emptyList()

    /** The picture the camera keeps for a saved preset (read-only); null when there's none. */
    suspend fun presetPicture(sn: String, preset: Int): Picture? = null

    /** PTZ settings as the camera reports them (read-only). */
    suspend fun ptzSettings(sn: String): PtzSettings = PtzSettings()

    /** Re-home the pan/tilt motors: the camera sweeps for up to a minute. Only on the user's confirmed request. */
    suspend fun calibratePtz(sn: String): Calibration = throw UnsupportedOperationException("calibration isn't available")

    /**
     * Change a device setting and wait until the station confirms it. `nightVision` (Int), `enabled` (Boolean: switch
     * a camera on/off, where [Device.canSwitchPower]).
     */
    suspend fun setProperty(sn: String, name: String, value: Any)

    // Camera settings and notifications (CameraSettings.kt). Writes run only on the user's change on the camera page.

    /** The camera's settings page; `fresh` asks the HomeBase for its param table again first. Null: not offered. */
    suspend fun cameraSettings(sn: String, fresh: Boolean = false): CameraSettings? = null

    /** Change one [CameraSetting] (by key) and wait until the station confirms it. */
    suspend fun setCameraSetting(sn: String, key: String, value: Int): Unit = throw UnsupportedOperationException("settings can't be changed here")

    /** Snooze the camera's notifications for [minutes] (0 = cancel the snooze); returns the snooze now in force. */
    suspend fun snooze(sn: String, minutes: Int): Snooze? = throw UnsupportedOperationException("snooze isn't available")

    /** Wi-Fi signal test (read-only): the camera's measured signal in dBm, after ~11 s; `first` gets the quick answer. */
    suspend fun wifiSignalTest(sn: String, first: (Int) -> Unit = {}): Int = throw UnsupportedOperationException("the signal test isn't available")

    /** The camera's activity zones (ActivityZones.kt); `fresh` asks the HomeBase for its param table again. Null: not offered. */
    suspend fun activityZones(sn: String, fresh: Boolean = false): ActivityZones? = null

    /** Replace one list of activity zones (an empty list watches the whole picture) and wait until the station confirms it. */
    suspend fun setActivityZones(sn: String, list: ZoneList): Unit = throw UnsupportedOperationException("activity zones can't be changed here")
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
