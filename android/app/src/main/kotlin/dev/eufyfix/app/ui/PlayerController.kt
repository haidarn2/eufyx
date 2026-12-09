package dev.eufyfix.app.ui

import kotlinx.coroutines.flow.first
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.asImageBitmap
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.media.RealtimeSink
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.Lens
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.StreamHandle
import dev.eufyfix.core.api.RecordedEvent
import dev.eufyfix.core.direct.scrubIds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import java.time.LocalDate
import java.time.ZoneId

/**
 * The player's logic: one view where the right edge of today's timeline is live and everything left of it is the
 * recordings. Which stream runs, the day being browsed, autoplay, seeking, and switching between live and a
 * recording without the picture going blank (the outgoing stream stays on screen until the incoming one has a
 * picture: [StreamPlayer.handover]). Compose state, so the screen recomposes from it.
 */
class PlayerController(val model: AppModel, val sn: String, private val scope: CoroutineScope) {
    val player = StreamPlayer().apply { muted = model.settings.muted }
    val device get() = model.device(sn)

    /** What the view is showing (or headed to): "live" (the live edge) or "playback" (a recording, behind live). */
    var tab by mutableStateOf("live")
        private set
    /** Live can be shown: the camera is on (an off or offline camera has only its recordings). */
    val canLive: Boolean get() = device?.state.let { it == null || it == CameraState.ON }
    /** A short note that comes and goes on its own (e.g. why it went live instead of a time not saved yet). */
    var hint by mutableStateOf<String?>(null)
        private set
    private var hintJob: Job? = null

    fun showHint(text: String) {
        hint = text
        hintJob?.cancel()
        hintJob = scope.launch { kotlinx.coroutines.delay(3_500); hint = null }
    }

    /**
     * A switch between kinds of stream under way, make before break: "live" | "cont" | "clip" until its first
     * picture (the outgoing stream stays on screen meanwhile).
     */
    var pending by mutableStateOf<String?>(null)
        private set
    /** The kind of stream on screen: "live" | "cont" | "clip" | null. */
    private var onScreen: String? = null
    private var switchSeq = 0
    /** "both" | "wide" | "ptz" | "pip" | "pipptz" (see Lens): what the S4 sends live; recordings are cropped by it. */
    var lens by mutableStateOf(model.settings.lensView(sn))
        private set
    /** A dual-lens camera (the S4): live takes the lens choice at the stream (see Lens). */
    val dualLens: Boolean get() = device?.dualLens == true
    var muted by mutableStateOf(model.settings.muted)
        private set
    var message by mutableStateOf<String?>(null)
    /** How the HomeBase is reached right now: "local" | "remote" | "relay" | null (see EufyBackend.route). */
    var route by mutableStateOf<String?>(null)
        private set
    /** Reconnecting after a network switch where it shows (the new network's kind: "wifi" | "cellular" | ...). */
    var switching by mutableStateOf<String?>(null)
        private set
    /** While [switching]: how far the reconnect has got (polled from the backend). */
    var switchStage by mutableStateOf<dev.eufyfix.core.api.ConnectStage?>(null)
        private set
    private var stageJob: kotlinx.coroutines.Job? = null

    private fun showSwitch(kind: String?) {
        switching = kind
        stageJob?.cancel()
        if (kind == null) return
        stageJob = scope.launch {
            while (true) {
                switchStage = runCatching { model.backend.connectStage(sn) }.getOrNull()
                kotlinx.coroutines.delay(150)
            }
        }
    }

    var nightVision by mutableStateOf((device?.props?.get("nightVision") as? Number)?.toInt())
        private set

    // ---- playback state ----
    var day: LocalDate by mutableStateOf(dev.eufyfix.core.api.HomeTime.today())
        private set
    var ranges by mutableStateOf<List<Pair<Int, Int>>>(emptyList())
        private set
    var events by mutableStateOf<List<RecordedEvent>>(emptyList())
        private set
    /** Change or drop (null) events in the day's list (a favourite set or an event deleted from the menu). */
    fun updateEvents(f: (RecordedEvent) -> RecordedEvent?) { events = events.mapNotNull(f) }
    /** The days either side of [day] (so the timeline scrolls on past midnight); null until loaded. */
    var prevDay by mutableStateOf<DaySpan?>(null)
        private set
    var nextDay by mutableStateOf<DaySpan?>(null)
        private set
    private var adjacentJob: Job? = null
    var loading by mutableStateOf(false)
        private set
    var mode by mutableStateOf<String?>(null) // null | "cont" | "clip"
        private set
    var clip by mutableStateOf<RecordedEvent?>(null)
        private set
    var paused by mutableStateOf(false)
        private set
    var speed by mutableStateOf(model.settings.playbackSpeed)
        private set
    /** Timeline zoom: seconds shown across its width (the playhead sits in the middle). */
    var span by mutableStateOf(3 * 3600f)
    /** Clips: play the next one when one ends. */
    /** When a clip ends: "next" | "loop" | "stop" (see Settings.clipEnd). */
    var clipEnd by mutableStateOf(model.settings.clipEnd)
        private set

    /** The camera records 24/7 (see AppModel.recordsContinuously). */
    val continuous: Boolean get() = model.recordsContinuously(sn)
    /**
     * Playback as a day timeline (24/7 footage to scrub through), else as the day's events as a list of clips. A
     * camera without 24/7 gets the clip list, unless the day being shown does hold 24/7 footage after all.
     */
    val timelineView: Boolean get() = continuous || ranges.isNotEmpty()

    private var autoplay: Any? = null // true | "latest" | event id
    private var loadJob: Job? = null

    // The house's clock, not the phone's: recordings are filed by the HomeBase's days (see HomeTime).
    private val zone: ZoneId get() = dev.eufyfix.core.api.HomeTime.zone
    fun dayStartSec(d: LocalDate = day) = d.atStartOfDay(zone).toEpochSecond()
    fun isToday() = day == dev.eufyfix.core.api.HomeTime.today()
    fun covered(sec: Int) = ranges.any { sec >= it.first && sec < it.second }
    /** Now, in seconds since the shown day's midnight. */
    fun nowSec(nowMs: Long = System.currentTimeMillis()) = ((nowMs / 1000) - dayStartSec()).toInt()

    /**
     * Today, a camera recording 24/7: where the stretch the HomeBase hasn't saved yet starts (it runs to now), i.e.
     * the end of the last 24/7 range, when that's recent (further back it's a gap in the recording, not a wait).
     */
    fun pendingFrom(now: Int = nowSec()): Int? {
        if (!isToday()) return null
        val end = ranges.lastOrNull()?.second ?: return null
        return end.takeIf { now - it in 0..PENDING_MAX_S }
    }

    /**
     * Where the recording being shown is (seconds of the day): the picture's time, or, mid-switch from live (live's
     * picture still on screen), where it's going.
     */
    fun headSec(st: StreamPlayer.State): Int? {
        val seeking = st.seekingTo
        // A 24/7 seek under way: where it's going, until a picture from there is on screen. The picture's clock
        // would show the stream being left: from live, "now" for a moment between the recording taking over and
        // its first picture.
        if (seeking != null && tab == "playback" && (mode == "cont" || pending == "cont")) return ((seeking / 1000) - dayStartSec()).toInt()
        if (st.handingOver && pending == "clip") clip?.let { return it.startSec }
        // Left live for the past, live's picture still up and the switch not under way yet (the player's state lags
        // the tap by a frame): where it's going. Live's own clock would put the playhead on "now" for a moment.
        if (tab == "playback" && onScreen == "live") return seeking?.let { ((it / 1000) - dayStartSec()).toInt() } ?: clip?.startSec ?: aimSec
        // No picture yet (an event or a time just opened, the day still loading): where it's headed, not "now".
        return playheadSec(st.positionMs) ?: seeking?.let { ((it / 1000) - dayStartSec()).toInt() } ?: aimSec
    }

    /** Opened at an event or a time: where playback is headed until it has a picture (the timeline shows it). */
    private var aimSec: Int? = null

    /** How far behind live the picture is (seconds), today; null when live or on another day. */
    fun behindSec(st: StreamPlayer.State, nowMs: Long = System.currentTimeMillis()): Int? {
        if (tab == "live" || !isToday()) return null
        val at = st.seekingTo?.let { ((it / 1000) - dayStartSec()).toInt() } ?: headSec(st) ?: return null
        return (nowSec(nowMs) - at).coerceAtLeast(0)
    }

    fun open(startTab: String, event: RecordedEvent?, at: Long? = null, record: String? = null, path: String? = null) {
        wantRecord = record
        wantPath = path
        model.playerOpen = true
        watchLive()
        watchClips()
        watchCatchUp()
        watchContHealth()
        watchToday()
        scope.launch {
            while (true) {
                route = model.backend.route(sn)
                kotlinx.coroutines.delay(1000)
            }
        }
        // The phone switched networks: the stream's path is gone; restart it over the new one, same spot.
        scope.launch {
            var seen = model.networkEpoch.value
            model.networkEpoch.collect { n ->
                if (n == seen) return@collect
                seen = n
                if (backgrounded) return@collect
                val kind = model.networkKind
                if (tab == "live") {
                    // Make before break: the current stream plays on (its session is pinned to the old network)
                    // until the new one, over the new network, has a picture. Only if that takes a while (the old
                    // network is already gone, e.g. leaving Wi-Fi) does the switch show.
                    liveHandover()
                    kotlinx.coroutines.delay(1500)
                    if (player.state.value.handingOver) {
                        showSwitch(kind)
                        kotlinx.coroutines.withTimeoutOrNull(30_000) { player.state.first { !it.handingOver } }
                        showSwitch(null)
                    }
                } else {
                    // The HomeBase serves one 24/7 stream at a time (a new one replaces the old), so carry on from the
                    // same spot over the new network, showing the switch (not a "seek") until the picture is back.
                    showSwitch(kind)
                    onBackground()
                    onForeground()
                    kotlinx.coroutines.withTimeoutOrNull(30_000) {
                        player.state.first { (it.phase == StreamPlayer.Phase.PLAYING && it.seekingTo == null) || it.phase == StreamPlayer.Phase.ERROR || it.phase == StreamPlayer.Phase.IDLE }
                    }
                    showSwitch(null)
                }
            }
        }
        if (startTab == "playback" && at != null) showPlaybackAt(at)
        else if (startTab == "playback") showPlayback(event) else showLive()
    }

    fun close() {
        model.playerOpen = false
        stopPlayback()
        player.release()
    }

    private var resumeAt: Int? = null
    private var resumePaused = false
    private var backgrounded = false

    /** The app went to the background: stop streaming (battery, camera wake-ups, Wi-Fi). */
    fun onBackground() {
        if (backgrounded) return
        backgrounded = true
        // Where to pick up again: the picture on screen, else where a seek or start was headed, else the last
        // known spot. (Waking past the lock screen runs start/stop/start quickly; a stream still connecting from
        // the first start has no position yet, and must not erase the one we had.)
        resumeAt = if (tab == "playback") {
            val st = player.state.value
            val headed = st.seekingTo?.let { ((it / 1000) - dayStartSec()).toInt() }
            // (Mid-switch from live, the picture on screen is still live's: where it was headed is the place.)
            (if (st.handingOver) headed else null) ?: playheadSec(st.positionMs) ?: headed ?: resumeAt
        } else null
        resumePaused = tab == "playback" && paused
        stopPlayback()
    }

    /** Back in front: Live picks up the live stream again, Playback continues where it was. */
    fun onForeground() {
        if (!backgrounded) return
        backgrounded = false
        if (tab == "live") return showLive()
        // A day that loaded (or was loading) while away still has its start to make.
        if (autoplay != null) { if (!loading) maybeAutoplay(); return }
        val sec = resumeAt ?: return
        val clipThere = events.firstOrNull { sec in it.startSec..it.endSec }
        when {
            covered(sec) -> seekTo(sec, hold = resumePaused)
            clipThere != null -> playClip(clipThere)
            // It had reached the stretch not saved yet: carry on live.
            canLive && pendingFrom()?.let { sec >= it } == true -> showLive()
        }
    }

    // ---- live -----------------------------------------------------------------------------

    /** Live from scratch (opening the player, back from the background, trying again after it failed). */
    fun showLive() {
        stopPlayback()
        tab = "live"
        message = null
        retries.clear()
        startLive()
        showToday(afterPicture = true)
    }

    /**
     * To the live edge from wherever the view is: the recording on screen stays until live has a picture. `band`:
     * asked for a moment in the stretch that isn't saved yet (say so).
     */
    fun goLive(band: Boolean = false) {
        picked = null
        if (!canLive) {
            message = if (device?.state == CameraState.OFFLINE) "Live isn't available: the camera is offline." else "Live isn't available: the camera is off."
            return
        }
        if (band) pendingFrom()?.let { showHint(pendingMessage(nowSec() - it)) }
        val st = player.state.value
        if (tab == "live") {
            // Already live: tapping LIVE after the stream failed tries again.
            if (pending == null && (st.phase == StreamPlayer.Phase.ERROR || st.phase == StreamPlayer.Phase.ENDED || st.phase == StreamPlayer.Phase.IDLE)) showLive()
            return
        }
        message = null
        retries.clear()
        tab = "live"
        mode = null
        clip = null
        paused = false
        resumeAt = null
        // Whatever playback was still queued (a day loading to autoplay, a recording being waited for) is moot now.
        autoplay = null
        if (waitingForEvent) { loadJob?.cancel(); waitingForEvent = false; loading = false }
        showToday()
        when {
            // Still on its way to a recording, live still on screen: just stay.
            onScreen == "live" && st.handingOver -> cancelSwitch()
            hasPicture(st) -> switchStream("live", 1, null, ::openLive) { startLive() }
            else -> startLive()
        }
    }

    private fun openLive(sink: MediaSink) = model.backend.live(sn, sink, audio = true, lens = Lens.of(lens))

    private fun startLive() = direct("live") { player.play(open = ::openLive) }

    /** A fresh live stream taking over from the current one (network switch, stall): the picture stays meanwhile. */
    private fun liveHandover() {
        switchSeq++
        pending = null
        onScreen = "live"
        player.handover(open = ::openLive)
    }

    /** A picture on screen to keep while the next stream opens. */
    private fun hasPicture(st: StreamPlayer.State) =
        onScreen != null && st.width > 0 && (st.phase == StreamPlayer.Phase.PLAYING || st.phase == StreamPlayer.Phase.ENDED)

    /** Start a stream the plain way (the screen waits for it), ending any switch under way. */
    private fun direct(kind: String, start: () -> Unit) {
        switchSeq++
        pending = null
        onScreen = kind
        start()
    }

    private fun cancelSwitch() {
        switchSeq++
        pending = null
        player.cancelHandover()
    }

    /**
     * Make before break: open the `kind` of stream beside the one on screen and switch on its first picture. If it
     * fails (or shows nothing for a while), `fallback` starts it the plain way.
     */
    private fun switchStream(kind: String, speed: Int, seekingTo: Long?, open: (MediaSink) -> StreamHandle, fallback: () -> Unit) {
        val seq = ++switchSeq
        pending = kind
        android.util.Log.d("eufy-app", "switch: ${onScreen ?: "nothing"} -> $kind")
        player.handover(speed = speed, seekingTo = seekingTo, onResult = { ok ->
            scope.launch {
                if (seq != switchSeq) return@launch
                if (ok) { pending = null; onScreen = kind }
                else { android.util.Log.d("eufy-app", "switch to $kind failed; starting it afresh"); fallback() }
            }
        }, open = open)
        scope.launch {
            kotlinx.coroutines.delay(SWITCH_TIMEOUT_MS)
            if (seq == switchSeq && pending == kind && player.state.value.handingOver && !backgrounded) {
                android.util.Log.d("eufy-app", "switch to $kind: no picture after ${SWITCH_TIMEOUT_MS / 1000} s; starting it afresh")
                fallback()
            }
        }
    }

    /** The view is on today (the live edge is there): load it if another day is shown. */
    private var loadedDay: LocalDate? = null

    private var todayJob: Job? = null

    /** `afterPicture`: live is starting: let it have the link to itself until its first picture (or a few seconds). */
    private fun showToday(afterPicture: Boolean = false) {
        val today = dev.eufyfix.core.api.HomeTime.today()
        if (day == today && loadedDay == today) return
        todayJob?.cancel()
        day = today
        autoplay = null
        loadedDay = today
        if (!afterPicture) return loadDay()
        ranges = emptyList()
        events = emptyList()
        prevDay = null
        nextDay = null
        todayJob = scope.launch {
            kotlinx.coroutines.withTimeoutOrNull(4_000) { player.state.first { it.phase == StreamPlayer.Phase.PLAYING } }
            if (day == today && loadJob?.isActive != true) loadDay()
        }
    }

    // Live reconnects on its own when the stream drops (Wi-Fi hiccup, HomeBase hang-up): at most 5 tries a
    // minute, backing off 1, 2, 4… s, like the web player.
    private val retries = ArrayDeque<Long>()
    private var watchJob: Job? = null

    /** Times live recovered from a stall by moving to a fresh session (for the stats panel). */
    var recoveries by mutableStateOf(0)
        private set
    private var stallJob: Job? = null

    /**
     * Live video stopped arriving while the stream still counts as up: after a Wi-Fi roam between mesh nodes the
     * HomeBase goes quiet on the existing sessions (re-asserting the stream on them didn't help; a fresh one
     * shows a picture at once). After 2.5 s without video, drop the station's sessions and hand over to a new
     * stream; the frozen picture stays until it has one.
     */
    private fun watchStalls() {
        stallJob?.cancel()
        stallJob = scope.launch {
            var lastRecoveryMs = 0L
            while (true) {
                kotlinx.coroutines.delay(500)
                if (tab != "live" || onScreen != "live" || backgrounded || switching != null) continue
                val st = player.state.value
                if (st.phase != StreamPlayer.Phase.PLAYING || st.handingOver) continue
                val last = player.lastVideoNs
                if (last == 0L) continue
                val quietMs = (System.nanoTime() - last) / 1_000_000
                val now = System.currentTimeMillis()
                if (quietMs < 2_500 || now - lastRecoveryMs < 8_000) continue
                lastRecoveryMs = now
                recoveries++
                android.util.Log.d("eufy-app", "live: no video for $quietMs ms; moving to a fresh session")
                runCatching { model.backend.linkStalled(sn) }
                liveHandover()
                // Taking a while (the HomeBase or Wi-Fi still settling): say so over the frozen picture.
                kotlinx.coroutines.delay(2_500)
                if (player.state.value.handingOver) {
                    message = "Reconnecting…"
                    kotlinx.coroutines.withTimeoutOrNull(30_000) { player.state.first { !it.handingOver } }
                    if (message == "Reconnecting…") message = null
                }
            }
        }
    }

    private fun watchLive() {
        watchStalls()
        watchJob?.cancel()
        watchJob = scope.launch {
            // Once per change of phase (not on every size/handover update while in ERROR, which would burn retries).
            player.state.distinctUntilChanged { a, b -> a.phase == b.phase }.collect { st ->
                if (tab != "live" || backgrounded) return@collect
                if (st.phase != StreamPlayer.Phase.ERROR && st.phase != StreamPlayer.Phase.ENDED) return@collect
                if (st.handingOver) return@collect // its replacement is on the way
                val now = System.currentTimeMillis()
                while (retries.isNotEmpty() && now - retries.first() > 60_000) retries.removeFirst()
                if (retries.size >= 5) {
                    message = "The live stream keeps dropping (${st.error ?: "ended"}). Tap LIVE to try again."
                    return@collect
                }
                retries.addLast(now)
                message = "Reconnecting…"
                kotlinx.coroutines.delay(1000L shl (retries.size - 1).coerceAtMost(4))
                val p = player.state.value
                if (tab == "live" && !backgrounded && !p.handingOver && (p.phase == StreamPlayer.Phase.ERROR || p.phase == StreamPlayer.Phase.ENDED)) { startLive(); message = null }
                else if (message == "Reconnecting…") message = null
            }
        }
    }

    fun toggleMute() {
        muted = !muted
        model.settings.muted = muted
        player.setAudio(!muted)
    }

    fun chooseLens(v: String) {
        if (v == lens) return
        lens = v
        model.settings.setLensView(sn, v)
        // Live on the S4 the camera sends the lens chosen: a stream asking for the new one takes over, the picture
        // on screen staying until it has its first one. (Recordings hold both lenses: just cropped differently.)
        if (tab == "live" && dualLens && !backgrounded && pending == null) {
            val st = player.state.value
            if (onScreen == "live" && hasPicture(st)) liveHandover() else if (onScreen == "live") startLive()
        }
    }

    /** The aim crosshair's look, and a counter that bumps each time an aim is sent (the crosshair pulses). */
    var crosshair by mutableStateOf(CrosshairStyle.of(model.settings.crosshair))
        private set
    var aimSent by mutableStateOf(0)
        private set

    fun chooseCrosshair(s: CrosshairStyle) {
        crosshair = s
        model.settings.crosshair = s.name
    }

    /**
     * Moves are held back while the camera is busy: storing a preset (the S4 stores it a few seconds late, and a move
     * before then saves the NEW position) or calibrating.
     */
    private var ptzLockUntil = 0L
    private var ptzLockReason = ""

    fun lockPtz(ms: Long, reason: String) {
        ptzLockUntil = System.currentTimeMillis() + ms
        ptzLockReason = reason
    }

    fun unlockPtz() { ptzLockUntil = 0L }

    /** True (and says so) while moves are held back. */
    fun ptzLocked(): Boolean {
        val left = ptzLockUntil - System.currentTimeMillis()
        if (left <= 0) return false
        message = "Hold still: the camera is $ptzLockReason (${(left + 999) / 1000} s)…"
        scope.launch { kotlinx.coroutines.delay(3_000); if (message?.startsWith("Hold still") == true) message = null }
        return true
    }

    /** Turn the PTZ lens to (x, y), 0..1 of the wide lens. */
    fun aimAt(x: Float, y: Float) {
        if (ptzLocked()) return
        aimSent++
        ptz(PtzOp.Aim(x.toDouble().coerceIn(0.0, 1.0), y.toDouble().coerceIn(0.0, 1.0)))
    }

    /** Save the current position into preset slot `i` (the user's long-press); `done(true)` once the camera confirms. */
    fun savePreset(i: Int, done: (Boolean) -> Unit) = scope.launch {
        val ok = try { model.backend.ptz(sn, PtzOp.SavePreset(i)); true } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) { message = "Couldn't save preset ${i + 1}: ${e.message}"; false }
        if (ok) lockPtz(10_000, "still storing the preset")
        done(ok)
        if (ok) {
            presetSlots = (presetSlots ?: emptySet()) + i
            kotlinx.coroutines.delay(2_000) // the camera stores the slot's picture with it
            loadPresetPicture(i)
        }
    }

    /** The preset slots in use (null: not read yet), and each one's picture, for the pad's tiles. */
    var presetSlots by mutableStateOf<Set<Int>?>(null)
        private set
    val presetPictures = androidx.compose.runtime.mutableStateMapOf<Int, androidx.compose.ui.graphics.ImageBitmap>()
    private var presetsLoaded = false
    /** The slots and their pictures are being read (a slot with no picture yet shows a spinner, not "Empty"). */
    var presetsLoading by mutableStateOf(false)
        private set
    private val presetDir get() = java.io.File(model.getApplication<android.app.Application>().cacheDir, "presets").apply { mkdirs() }
    private fun presetFile(i: Int) = java.io.File(presetDir, "${sn.hashCode().toUInt()}_$i.jpg")

    /** Once per visit: the pictures saved last time at once, then the camera's list and fresh pictures, one at a time. */
    fun loadPresets() {
        if (presetsLoaded) return
        presetsLoaded = true
        presetsLoading = true
        scope.launch {
            try {
                kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) {
                    for (i in 0..3) presetFile(i).takeIf { it.exists() }?.readBytes()?.let { decodePreset(it) }?.let { presetPictures[i] = it }
                }
                val list = try { model.backend.ptzPresets(sn) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { return@launch }
                val used = list.filter { it.enabled }.map { it.id }.toSet()
                presetSlots = used
                for (i in 0..3) if (i !in used) { presetPictures.remove(i); presetFile(i).delete() }
                for (i in used.sorted()) loadPresetPicture(i)
            } finally {
                presetsLoading = false
            }
        }
    }

    private suspend fun loadPresetPicture(i: Int) {
        val jpeg = try { model.backend.presetPicture(sn, i)?.jpeg } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { null } ?: return
        val bmp = kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.Default) { decodePreset(jpeg) } ?: return
        presetPictures[i] = bmp
        kotlinx.coroutines.withContext(kotlinx.coroutines.Dispatchers.IO) { runCatching { presetFile(i).writeBytes(jpeg) } }
    }

    private fun decodePreset(jpeg: ByteArray): androidx.compose.ui.graphics.ImageBitmap? =
        android.graphics.BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size)?.asImageBitmap()

    /** The PTZ lens's optical zoom (1–8×) as last set here (the camera doesn't report it). */
    var ptzZoom by mutableStateOf(model.settings.ptzZoom(sn).coerceIn(1, 8))
        private set
    private var zoomSend: Job? = null
    /** [ptzZoom] was set this session (not just the value saved last time; the camera may have moved since). */
    private var zoomKnown = false
    /** The last [goToPreset] was taken by the camera (false while it's under way, or after it failed). */
    var presetMoved = false
        private set

    /** Shown at once; sent once the taps pause (150 ms), so quick taps make one move. */
    fun zoomPtz(level: Int) {
        val z = level.coerceIn(1, 8)
        if (z == ptzZoom) return
        ptzZoom = z
        zoomKnown = true
        model.settings.setPtzZoom(sn, z)
        zoomSend?.cancel()
        zoomSend = scope.launch {
            kotlinx.coroutines.delay(150)
            try { model.backend.ptz(sn, PtzOp.Zoom(z)) } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) { message = "Zoom: ${e.message}" }
        }
    }

    /**
     * Whether the PTZ lens is turned away from home, as far as this phone knows: the camera can't be asked where it
     * points, so this follows the moves made here (kept per camera across visits). Home clears it.
     */
    var ptzAway by mutableStateOf(sn in model.settings.ptzAwayCameras)
        private set

    fun markPtzAway(away: Boolean) {
        if (ptzAway == away) return
        ptzAway = away
        val set = model.settings.ptzAwayCameras
        model.settings.ptzAwayCameras = if (away) set + sn else set - sn
    }

    /** A preset (null: home): the camera moves there and takes the zoom it was saved with, and the zoom rail shows it. */
    fun goToPreset(preset: Int?): Job? {
        if (ptzLocked()) return null
        zoomSend?.cancel()
        presetMoved = false
        return scope.launch {
            try {
                val z = model.backend.goToPreset(sn, preset, if (zoomKnown) ptzZoom else null).coerceIn(1, 8)
                ptzZoom = z
                zoomKnown = true
                presetMoved = true
                markPtzAway(preset != null)
                model.settings.setPtzZoom(sn, z)
            } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) { message = "PTZ: ${e.message}" }
        }
    }

    fun ptz(op: PtzOp) = scope.launch {
        if (op is PtzOp.Move && ptzLocked()) return@launch
        try {
            model.backend.ptz(sn, op)
            when (op) {
                is PtzOp.Move, is PtzOp.Aim -> markPtzAway(true)
                PtzOp.Home -> markPtzAway(false)
                else -> {}
            }
        } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (e: Exception) { message = "PTZ: ${e.message}" }
    }

    /** The live view resolution setting (eufy's options for this model), read when the menu opens; null: none. */
    var resolution by mutableStateOf<dev.eufyfix.core.api.CameraSetting?>(null)
        private set

    fun loadResolution() = scope.launch {
        runCatching { model.backend.cameraSettings(sn, false) }.getOrNull()
            ?.settings?.firstOrNull { it.key == "liveResolution" }?.let { resolution = it }
    }

    /** Only on the user's pick in the menu; the stream adapts on its own (eufy's app doesn't restart it either). */
    fun setResolution(v: Int) {
        val prev = resolution ?: return
        resolution = prev.copy(value = v)
        scope.launch {
            try {
                model.backend.setCameraSetting(sn, "liveResolution", v)
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                resolution = prev
                message = "Couldn't change the resolution: ${e.message}"
            }
        }
    }

    fun setNightVision(v: Int) {
        val prev = nightVision
        nightVision = v
        scope.launch {
            try {
                model.backend.setProperty(sn, "nightVision", v)
            } catch (e: Exception) {
                nightVision = prev
                message = "Couldn't change night vision: ${e.message}"
            }
        }
    }

    // ---- playback -------------------------------------------------------------------------

    fun showPlayback(event: RecordedEvent? = null) {
        stopPlayback()
        resumeAt = null
        tab = "playback"
        message = null
        day = event?.let { runCatching { LocalDate.parse(it.start.take(10)) }.getOrNull() } ?: dev.eufyfix.core.api.HomeTime.today()
        aimSec = event?.startSec
        autoplay = event?.id ?: true
        span = if (event != null) 1800f else 3 * 3600f
        loadDay()
    }

    /** Playback at a moment (unix seconds): the event that starts there if there is one, else the 24/7 footage. */
    /** From a notification: the recording it's about, by the station's id (matched before the time). */
    private var wantRecord: String? = null
    /** From a notification: the recording's file on the HomeBase, when the push named it. */
    private var wantPath: String? = null

    fun showPlaybackAt(atSec: Long) {
        stopPlayback()
        resumeAt = null
        tab = "playback"
        message = null
        day = java.time.Instant.ofEpochSecond(atSec).atZone(zone).toLocalDate()
        aimSec = (atSec - dayStartSec()).toInt()
        autoplay = atSec
        span = 1800f
        loadDay()
    }

    fun setDay(d: LocalDate, auto: Any? = null) {
        if (d > dev.eufyfix.core.api.HomeTime.today()) return
        stopPlayback()
        resumeAt = null
        tab = "playback"
        message = null
        day = d
        aimSec = (auto as? SeekAt)?.sec
        autoplay = auto
        loadDay()
    }

    /** A day's 24/7 footage (seconds of that day). */
    private suspend fun rangesOf(d: LocalDate): List<Pair<Int, Int>> {
        val from = dayStartSec(d)
        val to = minOf(from + DAY, System.currentTimeMillis() / 1000)
        if (to <= from) return emptyList()
        return model.backend.continuousRanges(sn, from, to).map { r -> Pair((r.startSec - from).toInt().coerceAtLeast(0), (r.endSec - from).toInt().coerceAtMost(DAY)) }.filter { it.second > it.first }
    }

    /** The days either side, for the timeline (after the day itself: the HomeBase answers one thing at a time). */
    private fun loadAdjacent() {
        adjacentJob?.cancel()
        val d = day
        adjacentJob = scope.launch {
            if (prevDay == null) {
                val p = d.minusDays(1)
                val rg = orEmpty { rangesOf(p) }
                val ev = orEmpty { model.backend.events(sn, p.toString()) }
                if (day == d) prevDay = DaySpan(rg, ev)
            }
            if (nextDay == null && d < dev.eufyfix.core.api.HomeTime.today()) {
                val n = d.plusDays(1)
                val rg = orEmpty { rangesOf(n) }
                val ev = orEmpty { model.backend.events(sn, n.toString()) }
                if (day == d) nextDay = DaySpan(rg, ev)
            }
        }
    }

    /**
     * The timeline came to rest in the day before or after (seconds of the current day, < 0 or >= a day): that day
     * becomes the one shown, and it plays from there, the picture staying up until the new place arrives.
     */
    private fun crossDay(sec: Int) {
        val forward = sec >= DAY
        val d = if (forward) day.plusDays(1) else day.minusDays(1)
        if (d > dev.eufyfix.core.api.HomeTime.today()) return
        val at = if (forward) sec - DAY else sec + DAY
        val cur = DaySpan(ranges, events)
        val adj = if (forward) nextDay else prevDay
        resumeAt = null
        message = null
        day = d
        // What's already known about it shows straight away; it's read again fresh.
        if (forward) { nextDay = null; prevDay = cur } else { prevDay = null; nextDay = cur }
        autoplay = SeekAt(at)
        loadDay(prefill = adj, keepAdjacent = true)
    }

    /** A list, or an empty one when it fails (but a cancelled caller stops, rather than writing an empty day). */
    private suspend fun <T> orEmpty(block: suspend () -> List<T>): List<T> = try { block() } catch (e: kotlinx.coroutines.CancellationException) { throw e } catch (_: Exception) { emptyList() }

    /** Autoplay: the timeline's resting place on a day just scrolled into. */
    private data class SeekAt(val sec: Int)

    private fun loadDay(prefill: DaySpan? = null, keepAdjacent: Boolean = false) {
        loadJob?.cancel()
        todayJob?.cancel()
        waitingForEvent = false
        val d = day
        loadedDay = d
        loading = true
        ranges = prefill?.ranges ?: emptyList()
        events = prefill?.events ?: emptyList()
        if (!keepAdjacent) { prevDay = null; nextDay = null }
        loadJob = scope.launch {
            val evD = async { runCatching { model.backend.events(sn, d.toString()) } }
            val rgD = async { runCatching { rangesOf(d) } }
            val rg = rgD.await()
            ranges = rg.getOrDefault(emptyList())
            if (rg.isSuccess) rangesAt = System.currentTimeMillis()
            if (ranges.isNotEmpty()) model.learnContinuous(sn, true)
            val ev = evD.await()
            events = ev.getOrDefault(emptyList())
            loading = false
            if (ev.isFailure && rg.isFailure) { if (tab == "playback") message = "Couldn't load this day: ${ev.exceptionOrNull()?.message}" }
            else if (events.isEmpty() && ranges.isEmpty() && autoplay == null && tab == "playback") message = "Nothing recorded on this day."
            maybeAutoplay()
            loadAdjacent()
        }
    }

    private fun maybeAutoplay() {
        // In the background nothing starts; it runs when the app comes back (onForeground).
        if (backgrounded) return
        val a = autoplay ?: return
        autoplay = null
        // Went live meanwhile: only a day scrolled into (which can start from live) still plays.
        if (tab != "playback" && a !is SeekAt) return
        when {
            a is SeekAt -> seekNear(a.sec)
            a is String && a != "latest" -> {
                val e = events.firstOrNull { it.id == a }
                if (e != null) playEvent(e) else message = "That event isn't on the HomeBase any more."
            }
            a == "latest" -> events.lastOrNull()?.let { playEvent(it) } ?: ranges.lastOrNull()?.let { seekTo(it.second - 60) }
            a is Long -> {
                // From a notification: the event that started around then (eufy's push comes a few seconds in).
                val e = wantRecord?.let { r -> events.firstOrNull { it.id == r } }
                    ?: events.filter { kotlin.math.abs(it.startSec - (a - dayStartSec())) <= 90 }
                        .minByOrNull { kotlin.math.abs(it.startSec - (a - dayStartSec())) }
                val sec = ((a - dayStartSec()) - 10).toInt().coerceAtLeast(0)
                when {
                    e != null -> playEvent(e)
                    timelineView && covered(sec) -> seekTo(sec)
                    // Not in the list yet: the HomeBase lists an event only once it has finished recording. Play the
                    // file while it is written (as the eufy app does); without one, wait for the list.
                    else -> playUnderWay(a)
                }
            }
            // Today: start ~10 minutes ago (or 10 minutes before the end of the footage before then, if there's a gap).
            ranges.isNotEmpty() && isToday() -> {
                val t = ((System.currentTimeMillis() / 1000) - dayStartSec()).toInt() - 600
                val r = ranges.lastOrNull { it.first <= t }
                seekTo(
                    when {
                        r == null -> ranges.first().first
                        t < r.second -> t
                        else -> maxOf(r.first, r.second - 600)
                    },
                )
            }
            ranges.isNotEmpty() -> seekTo(ranges.first().first)
            // Clips start from the newest (what just happened), a 24/7 camera's day from its first event.
            events.isNotEmpty() -> playClip(if (timelineView) events.first() else events.last())
            else -> findLatestDay()
        }
    }

    /**
     * A notification's recording that is still being written: from its start at once, following it as it grows
     * ([dev.eufyfix.core.api.EufyBackend.recordingUnderWay]). Shown as a clip; once it has ended, the day is read
     * again so the finished event (same id) takes its place in the list. No recording found: wait for the list
     * as before ([waitForEventAt]).
     */
    private fun playUnderWay(atSec: Long) {
        val path = wantPath
        val startEpoch = path?.let { Regex("""/(\d{14})\.zxvideo$""").find(it)?.groupValues?.get(1) }?.let {
            runCatching { dev.eufyfix.core.api.HomeTime.epoch(java.time.LocalDateTime.parse(it, java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss"))) }.getOrNull()
        } ?: (atSec - 5)
        val startSec = (startEpoch - dayStartSec()).toInt()
        val nowSec = ((System.currentTimeMillis() / 1000) - dayStartSec()).toInt()
        val e = RecordedEvent(wantRecord ?: "", sn, clock24(startSec), clock24(nowSec), startSec, maxOf(nowSec, startSec + 1), listOf("motion"))
        aimSec = e.startSec
        autoplay = null
        tab = "playback"
        mode = "clip"
        clip = e
        paused = false
        message = null
        val open = { sink: MediaSink ->
            val rt = RealtimeSink(object : MediaSink by sink {
                override fun onEnd(error: Throwable?) {
                    if (error is NoSuchElementException) scope.launch { if (clip === e) { clip = null; mode = null; waitForEventAt(atSec) } }
                    else sink.onEnd(error)
                }
            })
            val inner = model.backend.recordingUnderWay(sn, path, atSec, rt)
            object : StreamHandle by inner {
                override fun close() { rt.close(); inner.close() }
                override fun pause() { rt.paused = true; inner.pause() }
                override fun resume() { rt.paused = false; inner.resume() }
            }
        }
        val fresh = { direct("clip") { player.play(1, open = open) } }
        if (onScreen == "live" && hasPicture(player.state.value)) switchStream("clip", 1, null, open) { if (clip === e) fresh() } else fresh()
        // Once it has played out, the finished event (listed now) replaces the stand-in, so replay and the list work.
        scope.launch {
            player.state.first { clip !== e || it.phase == StreamPlayer.Phase.ENDED || it.phase == StreamPlayer.Phase.ERROR }
            if (clip !== e) return@launch
            kotlinx.coroutines.delay(1_500)
            val fresh2 = runCatching { model.backend.events(sn, day.toString(), fresh = true) }.getOrNull() ?: return@launch
            if (clip !== e) return@launch
            events = fresh2
            (fresh2.firstOrNull { it.id == e.id && e.id.isNotEmpty() } ?: fresh2.lastOrNull { it.startSec in (e.startSec - 3)..(e.startSec + 3) })
                ?.let { clip = it }
        }
    }

    private fun clock24(sec: Int): String {
        val t = java.time.Instant.ofEpochSecond(dayStartSec() + sec).atZone(dev.eufyfix.core.api.HomeTime.zone).toLocalDateTime()
        return t.format(java.time.format.DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm:ss"))
    }

    /** A notification's recording is being looked for (see [waitForEventAt]); going live cancels it. */
    private var waitingForEvent = false

    private fun waitForEventAt(atSec: Long) {
        message = "Finding the recording…"
        loadJob?.cancel()
        waitingForEvent = true
        loadJob = scope.launch {
            try { repeat(6) {
                if (it > 0) kotlinx.coroutines.delay(3_000) // first look right away: a recording under way is listed too
                if (tab != "playback" || backgrounded) return@launch
                val fresh = runCatching { model.backend.events(sn, day.toString(), fresh = true) }.getOrNull() ?: return@repeat
                events = fresh
                val rel = atSec - dayStartSec()
                val e = wantRecord?.let { r -> fresh.firstOrNull { it.id == r } }
                    ?: fresh.filter { kotlin.math.abs(it.startSec - rel) <= 90 }.minByOrNull { kotlin.math.abs(it.startSec - rel) }
                if (e != null) { message = null; playEvent(e); return@launch }
            }
            message = "That recording isn't on the HomeBase (yet)."
            } finally { waitingForEvent = false }
        }
    }

    private fun findLatestDay() = scope.launch {
        val from = day
        for (i in 1..14) {
            val d = dev.eufyfix.core.api.HomeTime.today().minusDays(i.toLong())
            val ev = runCatching { model.backend.events(sn, d.toString()) }.getOrNull() ?: continue
            // (Another day picked meanwhile: the search is no longer wanted.)
            if (tab != "playback" || day != from) return@launch
            if (ev.isNotEmpty()) {
                setDay(d, auto = "latest")
                message = "Nothing recorded today. Showing ${dayLabel(d)}, the most recent day with recordings."
                return@launch
            }
        }
        if (tab == "playback" && day == from) message = "Nothing recorded in the last two weeks."
    }

    /** Seconds since midnight of the picture on screen, for the playhead and clock. */
    fun playheadSec(positionMs: Long): Int? = when (mode) {
        "cont" -> if (positionMs > 0) ((positionMs / 1000) - dayStartSec()).toInt() else null
        // Clip frames carry the recording's own clock: epoch ms from the HomeBase, else ms from the clip's start.
        "clip" -> clip?.let { if (positionMs > 1_000_000_000_000L) ((positionMs / 1000) - dayStartSec()).toInt() else it.startSec + (positionMs / 1000).toInt() }
        else -> null
    }

    fun tap(sec: Int) {
        picked = null
        if (!isToday() || sec < System.currentTimeMillis() / 1000 - dayStartSec()) {
            if (covered(sec)) return seekTo(sec)
            events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }?.let { return playClip(it) }
            message = "Nothing recorded at ${clock12(sec)}."
        } else message = "That hasn't happened yet."
    }

    /** The event just tapped in a list: highlighted at once, before its picture arrives (null once it has, or after
     *  going elsewhere). */
    var picked by mutableStateOf<String?>(null)

    fun playEvent(e: RecordedEvent) {
        picked = e.id
        if (covered(e.startSec)) seekTo(e.startSec - 2) else playClip(e)
    }

    /**
     * 24/7 from `sec` of the day: in the running stream if there is one, else a new one (from live: opened beside
     * it, live staying on screen until the recording has a picture). Today, in the stretch not saved yet: live.
     */
    fun seekTo(sec: Int, hold: Boolean = false) {
        autoplay = null
        aimSec = sec
        if (canLive) pendingFrom()?.let { if (sec >= it) return goLive(band = true) }
        val ms = (dayStartSec() + sec.coerceAtLeast(0)) * 1000L
        message = null
        // Paused by the user and now seeking to play: the stream is told to carry on too (as the web app does), or it
        // would show the one frame and stay paused under a button that says it's playing.
        val unpause = paused && !hold
        paused = hold
        val st = player.state.value
        val streaming = st.phase == StreamPlayer.Phase.PLAYING || st.phase == StreamPlayer.Phase.CONNECTING
        android.util.Log.d("eufy-app", "seekTo ${clock12(sec, seconds = true)} on-screen=$onScreen pending=$pending phase=${st.phase}")
        tab = "playback"
        clip = null
        targetMs = ms
        targetHold = hold
        if (pending == "cont" && st.handingOver) {
            // Still opening the recording (from live): it starts from the new time instead.
            mode = "cont"
            player.seek(ms, hold)
            return
        }
        if (onScreen == "cont" && streaming) {
            if (pending != null) cancelSwitch() // e.g. on its way to live: stay in this stream
            mode = "cont"
            if (unpause) player.resume()
            player.seek(ms, hold)
            return
        }
        mode = "cont"
        val open = { sink: MediaSink -> model.backend.playback(sn, ms / 1000, sink, speed = speed, audio = !muted).also { if (hold) it.seek(ms, true) } }
        if (onScreen == "live" && hasPicture(st)) switchStream("cont", speed, ms, open) {
            // The switch didn't work out: start the recording the plain way, from the latest place asked for.
            val at = targetMs
            val h = targetHold
            direct("cont") { player.play(speed, seekingTo = at) { sink -> model.backend.playback(sn, at / 1000, sink, speed = speed, audio = !muted).also { if (h) it.seek(at, true) } } }
        } else direct("cont") { player.play(speed, seekingTo = ms, open = open) }
    }

    /** The last 24/7 time asked for (and whether to hold there), for a switch from live that has to start afresh. */
    private var targetMs = 0L
    private var targetHold = false

    fun playClip(e: RecordedEvent) {
        aimSec = e.startSec
        autoplay = null
        tab = "playback"
        mode = "clip"
        clip = e
        paused = false
        message = null
        val open = { sink: MediaSink ->
            // One handle for both, so whoever closes the stream closes the pacing thread too.
            val rt = RealtimeSink(sink)
            val inner = model.backend.eventPlayback(sn, e.id, rt)
            object : StreamHandle by inner {
                override fun close() { rt.close(); inner.close() }
                override fun pause() { rt.paused = true; inner.pause() }
                override fun resume() { rt.paused = false; inner.resume() }
            }
        }
        val fresh = { direct("clip") { player.play(1, open = open) } }
        if (onScreen == "live" && hasPicture(player.state.value)) switchStream("clip", 1, null, open) { if (clip?.id == e.id) fresh() } else fresh()
    }

    /**
     * The timeline came to rest at `sec`: play from there. In a gap, the event there, else the next recording
     * after it (the previous one when nothing follows).
     */
    fun seekNear(sec: Int, rangesChecked: Boolean = false) {
        picked = null
        if (sec < 0 || sec >= DAY) return crossDay(sec)
        // Past the end of what was saved when the ranges were last read, and that's a while ago (they're only
        // polled near the live edge): read them first, so footage saved since plays instead of live or a gap.
        if (!rangesChecked && isToday() && (continuous || ranges.isNotEmpty()) && System.currentTimeMillis() - rangesAt >= RANGE_POLL_MS &&
            sec > (ranges.lastOrNull()?.second ?: 0)) {
            val d = day
            scope.launch { refreshRanges(); if (day == d) seekNear(sec, rangesChecked = true) }
            return
        }
        android.util.Log.d("eufy-app", "seekNear ${clock12(sec, seconds = true)} mode=$mode phase=${player.state.value.phase} covered=${covered(sec)}")
        if (isToday()) {
            // The live edge, or the stretch just before it that isn't saved yet: live (or, with the camera off,
            // the newest footage there is).
            val now = nowSec()
            val pf = pendingFrom(now)
            val inBand = pf != null && sec >= pf
            if (inBand || sec >= now) {
                // An event there has its own file, saved and listed seconds after it ends: play it.
                if (sec < now - 5) events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }?.let { return playClip(it) }
                if (canLive) return goLive(band = inBand && sec < now - 5)
                if (pf != null) {
                    showHint(pendingMessage(now - pf))
                    return seekTo(maxOf(ranges.last().first, pf - 10))
                }
                message = "That hasn't happened yet."
                return
            }
        }
        if (covered(sec)) return seekTo(sec)
        events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }?.let { return playClip(it) }
        val nextRange = ranges.firstOrNull { it.first > sec }?.first
        val nextEvent = events.firstOrNull { it.startSec > sec }
        when {
            nextRange != null && (nextEvent == null || nextRange <= nextEvent.startSec) -> seekTo(nextRange)
            nextEvent != null -> playEvent(nextEvent)
            // Nothing recorded after it today: what comes next is live.
            isToday() && canLive -> goLive()
            // Nothing more this day (the camera was off until after midnight): on to the next recording, on a later
            // day (its own seekNear from midnight carries on forward, to live at the latest). Never back to before
            // the gap: that played a time nowhere near where the timeline was left.
            !isToday() -> crossDay(DAY)
            ranges.isNotEmpty() -> seekTo(maxOf(ranges.last().first, ranges.last().second - 10))
            events.isNotEmpty() -> playEvent(events.last())
            else -> message = "Nothing recorded at ${clock12(sec)}."
        }
    }

    fun togglePlay() {
        if (mode == null) return maybeAutoplayFromStart()
        paused = !paused
        if (paused) player.pause() else player.resume()
    }

    private fun maybeAutoplayFromStart() {
        // Stopped with a known place (back from the background): continue there, not from the day's start.
        resumeAt?.let { sec -> if (covered(sec)) return seekTo(sec) }
        autoplay = true
        maybeAutoplay()
    }

    fun skip(seconds: Int) {
        val st = player.state.value
        // From where a seek in flight is headed (two quick -10 s are -20), else the picture on screen.
        val pos = st.seekingTo?.let { ((it / 1000) - dayStartSec()).toInt() } ?: headSec(st) ?: return
        // 24/7: like letting the timeline rest there, so a gap plays what's next and midnight leads to the next day.
        if (mode == "cont") return seekNear(pos + seconds)
        val target = (pos + seconds).coerceIn(0, DAY - 1)
        clip?.let { c -> if (covered(target)) seekTo(target) else if (target < c.startSec || target > c.endSec) tap(target) }
    }

    fun changeSpeed(v: Int) {
        speed = v
        model.settings.playbackSpeed = v
        if (mode == "cont") player.setSpeed(v)
    }

    fun nextEvent(forward: Boolean) {
        val pos = headSec(player.state.value) ?: 0
        val e = if (forward) events.firstOrNull { it.startSec > pos + 3 } else events.lastOrNull { it.startSec < pos - 3 }
        when {
            e != null -> playEvent(e)
            // Past the day's last event: what comes next is live.
            forward && isToday() && canLive -> goLive()
        }
    }


    // ---- clips (cameras without 24/7) ------------------------------------------------------

    /** The previous / next clip of the day (in time order) from the one playing; the first or last if none is. */
    fun stepClip(forward: Boolean) {
        val list = events
        if (list.isEmpty()) return
        val i = clip?.let { c -> list.indexOfFirst { it.id == c.id } } ?: -1
        val j = if (i < 0) (if (forward) 0 else list.lastIndex) else i + if (forward) 1 else -1
        list.getOrNull(j)?.let { playClip(it) } // (the buttons are dimmed at either end: see hasClip)
    }

    fun hasClip(forward: Boolean): Boolean {
        val c = clip ?: return events.isNotEmpty()
        val i = events.indexOfFirst { it.id == c.id }
        return if (forward) i in 0 until events.lastIndex else i > 0
    }

    /** Play / pause the clip; once it has ended (or failed), play it again. */
    fun clipPlayPause() {
        val c = clip
        val phase = player.state.value.phase
        if (c != null && mode == "clip" && (phase == StreamPlayer.Phase.ENDED || phase == StreamPlayer.Phase.ERROR)) playClip(c)
        else togglePlay()
    }

    fun chooseClipEnd(v: String) {
        clipEnd = v
        model.settings.clipEnd = v
    }

    /** How far into the clip the picture on screen is, 0..1 (null when no clip is playing). */
    fun clipProgress(positionMs: Long): Float? {
        val c = clip ?: return null
        if (mode != "clip" || positionMs <= 0) return null
        val dur = (c.endSec - c.startSec).coerceAtLeast(1)
        val into = if (positionMs > 1_000_000_000_000L) positionMs / 1000.0 - dayStartSec() - c.startSec else positionMs / 1000.0
        return (into / dur).toFloat().coerceIn(0f, 1f)
    }

    /**
     * Clips: one that has played to its end (after a beat: its last frames are still being shown) is followed by
     * the next one in the list (later in the day), or plays again, or stays on its last frame (play starts it
     * again), as chosen in the menu. After the list's last clip it stops: it never goes to live by itself.
     */
    private fun watchClips() = scope.launch {
        player.state.distinctUntilChanged { a, b -> a.phase == b.phase }.collect { st ->
            if (st.phase != StreamPlayer.Phase.ENDED) return@collect
            val c = clip ?: return@collect
            fun still() = clip?.id == c.id && mode == "clip" && tab == "playback" && !backgrounded && clipEnd != "stop" &&
                player.state.value.phase == StreamPlayer.Phase.ENDED
            if (!still()) return@collect
            kotlinx.coroutines.delay(700)
            if (!still()) return@collect
            if (clipEnd == "loop") return@collect playClip(c)
            val i = events.indexOfFirst { it.id == c.id }
            events.getOrNull(i + 1)?.takeIf { i >= 0 }?.let { playEvent(it) }
        }
    }

    // ---- live edge -------------------------------------------------------------------------

    /**
     * 24/7 playback that caught up with the end of what's saved (played faster than real time, or ran into the
     * stretch still being saved): carry on live, like a live stream's "back to live". Caught up = the footage
     * stopped coming near the end of the saved ranges.
     */
    /**
     * 24/7 playback that failed or stopped in the middle of saved footage (the HomeBase lost track after a burst of
     * seeks, or the link hiccupped): open it afresh from where it was (or was headed), once per 15 s, rather than
     * leaving a frozen picture. At the end of what's saved, [watchCatchUp] goes live instead.
     */
    private var contRecoverAt = 0L
    private val contRecoveries = ArrayDeque<Long>()

    private fun watchContHealth() = scope.launch {
        player.state.distinctUntilChanged { a, b -> a.phase == b.phase }.collect { st ->
            if (st.phase != StreamPlayer.Phase.ERROR && st.phase != StreamPlayer.Phase.ENDED) return@collect
            if (tab != "playback" || mode != "cont" || backgrounded || pending != null || switching != null) return@collect
            val asked = ((targetMs / 1000) - dayStartSec()).toInt()
            // (A seek the HomeBase never answered: its target; a stream that died while playing: where it was.)
            val unanswered = st.error?.let { it.contains("no footage") || it.contains("stopped answering") } == true
            val sec = (if (unanswered) null else playheadSec(st.positionMs)) ?: asked
            val end = ranges.lastOrNull()?.second
            if (isToday() && end != null && sec >= end - 30) return@collect
            if (!covered(sec) && !covered(sec + 2)) return@collect
            // At most three reopenings a minute: a stretch that really won't play then says so.
            val now = System.currentTimeMillis()
            while (contRecoveries.isNotEmpty() && now - contRecoveries.first() > 60_000) contRecoveries.removeFirst()
            if (contRecoveries.size >= 3) return@collect
            contRecoveries.addLast(now)
            contRecoverAt = now
            // A seek the HomeBase never answered: a fresh connection at once gets no answer either (measured
            // 2026-12-08, 0 of 3), so give it a few seconds first.
            if (unanswered) showHint("The HomeBase is busy. Trying again in a moment…")
            val (askedMs, askedDay) = targetMs to day
            kotlinx.coroutines.delay(if (unanswered) 8_000 else 150)
            if (tab != "playback" || mode != "cont" || backgrounded) return@collect
            // Meanwhile the user went elsewhere (another place, another day) or it plays again: leave that alone.
            val phase = player.state.value.phase
            if (targetMs != askedMs || day != askedDay || (phase != StreamPlayer.Phase.ERROR && phase != StreamPlayer.Phase.ENDED)) return@collect
            android.util.Log.d("eufy-app", "24/7 stream ${if (st.phase == StreamPlayer.Phase.ERROR) "failed (${scrubIds(st.error)})" else "ended"} at ${clock12(sec, seconds = true)}: opening it again")
            showHint("Reconnecting to the recording…")
            stopPlayback()
            // A fresh connection: once the HomeBase's 24/7 playback is stuck, it stays stuck on that one.
            runCatching { model.backend.linkStalled(sn) }
            seekTo(sec)
        }
    }

    private fun watchCatchUp() = scope.launch {
        while (true) {
            kotlinx.coroutines.delay(500)
            if (tab != "playback" || mode != "cont" || onScreen != "cont" || pending != null) continue
            if (paused || backgrounded || switching != null || !canLive || !isToday()) continue
            val st = player.state.value
            if (st.seekingTo != null || st.handingOver) continue
            val pos = playheadSec(st.positionMs) ?: continue
            val end = ranges.lastOrNull()?.second ?: continue
            // Mid-footage, nothing for 6 s while "playing": the HomeBase has stopped sending; open it afresh.
            val quiet = player.lastVideoNs.takeIf { it != 0L }?.let { (System.nanoTime() - it) / 1_000_000 } ?: 0L
            if (st.phase == StreamPlayer.Phase.PLAYING && quiet > 6_000 && pos < end - 30 && covered(pos + 1) &&
                System.currentTimeMillis() - contRecoverAt > 15_000) {
                contRecoverAt = System.currentTimeMillis()
                android.util.Log.d("eufy-app", "24/7 stream went quiet at ${clock12(pos, seconds = true)} (${quiet} ms): opening it again")
                showHint("Reconnecting to the recording…")
                stopPlayback()
                runCatching { model.backend.linkStalled(sn) }
                seekTo(pos + 1)
                continue
            }
            val now = nowSec()
            if (now - end > PENDING_MAX_S || pos < end - 30) continue
            val quietMs = player.lastVideoNs.takeIf { it != 0L }?.let { (System.nanoTime() - it) / 1_000_000 } ?: continue
            val starved = st.phase == StreamPlayer.Phase.ENDED || (st.phase == StreamPlayer.Phase.PLAYING && quietMs > 2_500)
            if (!starved) continue
            // The HomeBase saves 24/7 in ~5-minute files and a playback only reaches the files saved when it was
            // opened: if another one has landed since, carry on into it (a fresh stream from here) rather than
            // jumping to live.
            refreshRanges()
            if (tab != "playback" || mode != "cont" || pending != null || paused) continue
            val newEnd = ranges.lastOrNull()?.second ?: continue
            if (newEnd > pos + 5 && covered(pos + 1)) {
                android.util.Log.d("eufy-app", "playback reached the end of a saved file (${clock12(pos, seconds = true)}); more saved since, carrying on")
                seekTo(pos + 1)
                kotlinx.coroutines.delay(3_000)
                continue
            }
            android.util.Log.d("eufy-app", "playback caught up with the saved footage (${clock12(pos, seconds = true)}); going live")
            showHint("Caught up · now live")
            goLive()
        }
    }

    /**
     * Today: keep the timeline current while it's open. The HomeBase never announces newly saved 24/7 footage
     * (research/probes-2.md §4: no pushed range updates), so the ranges are asked again every [RANGE_POLL_MS], but
     * only while the view is at or near the live edge ([nearLiveEdge]), where the stretch still being saved is shown
     * and shrinks a file (~5 min) at a time; further back nothing there changes, so the HomeBase isn't asked. Coming
     * back near the edge with older ranges asks at once (within 5 s). The events every minute (new ones appear as
     * they're recorded). Past midnight, live moves on to the new day.
     */
    private fun watchToday() = scope.launch {
        var eventsAt = System.currentTimeMillis()
        while (true) {
            kotlinx.coroutines.delay(5_000)
            if (backgrounded || loading) continue
            if (tab == "live" && day != dev.eufyfix.core.api.HomeTime.today()) { showToday(); continue }
            if (!isToday()) continue
            val d = day
            val now = System.currentTimeMillis()
            if ((continuous || ranges.isNotEmpty()) && now - rangesAt >= RANGE_POLL_MS && nearLiveEdge()) refreshRanges()
            if (now - eventsAt >= 60_000) {
                eventsAt = now
                val ev = runCatching { model.backend.events(sn, d.toString(), fresh = true) }.getOrNull()
                if (ev != null && day == d && !loading && ev != events) events = ev
            }
        }
    }

    /** When the shown day's 24/7 ranges were last read from the HomeBase. */
    private var rangesAt = 0L

    /**
     * Today, and live or a playhead (or where a seek is headed) within [EDGE_WINDOW_S] of the end of the saved
     * footage or of now: where the "still being saved" stretch is in view and newly saved files matter.
     */
    fun nearLiveEdge(): Boolean {
        if (!isToday()) return false
        if (tab == "live") return true
        val st = player.state.value
        val head = st.seekingTo?.let { ((it / 1000) - dayStartSec()).toInt() } ?: headSec(st) ?: return false
        val edge = minOf(ranges.lastOrNull()?.second ?: nowSec(), nowSec())
        return head >= edge - EDGE_WINDOW_S
    }

    /** Today: ask the HomeBase again what 24/7 footage it has saved (the stretch still being saved shrinks). */
    private suspend fun refreshRanges() {
        if (!isToday() || loading) return
        val d = day
        val from = dayStartSec(d)
        val rg = runCatching { model.backend.continuousRanges(sn, from, System.currentTimeMillis() / 1000) }.getOrNull() ?: return
        if (day != d || loading) return
        rangesAt = System.currentTimeMillis()
        val fresh = rg.map { r -> Pair((r.startSec - from).toInt().coerceAtLeast(0), (r.endSec - from).toInt().coerceAtMost(DAY)) }.filter { it.second > it.first }
        if (fresh.isNotEmpty() && fresh != ranges) {
            val before = ranges.lastOrNull()?.second
            ranges = fresh
            if (fresh.last().second != before) android.util.Log.d("eufy-app", "24/7 saved up to ${clock12(fresh.last().second, seconds = true)} (was ${before?.let { clock12(it, seconds = true) }})")
        }
    }

    private fun stopPlayback() {
        player.stopStream()
        switchSeq++
        pending = null
        onScreen = null
        mode = null
        clip = null
        paused = false
    }
}

/** Near the live edge, the 24/7 ranges are read again this often (see watchToday). */
private const val RANGE_POLL_MS = 30_000L

/** "Near the live edge": within this many seconds of the end of the saved footage (or of now). */
private const val EDGE_WINDOW_S = 10 * 60

/** How long a switch between live and a recording may go without a picture before it's started afresh. */
private const val SWITCH_TIMEOUT_MS = 10_000L

/** A gap after the last saved 24/7 footage longer than this is a gap in the recording, not footage still being saved. */
const val PENDING_MAX_S = 15 * 60

/** The stretch the HomeBase hasn't saved yet (`gap` seconds of it): what to say about it. */
fun pendingMessage(gap: Int): String = "Still being saved · ready in " + if (gap <= 120) "about a minute" else "a few minutes"
