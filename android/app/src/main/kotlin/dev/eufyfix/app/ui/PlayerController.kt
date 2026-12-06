package dev.eufyfix.app.ui

import kotlinx.coroutines.flow.first
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.media.RealtimeSink
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.RecordedEvent
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.async
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import java.time.LocalDate
import java.time.ZoneId

/**
 * The player's logic, Live and Playback: which stream runs, the day being browsed, autoplay, seeking.
 * Compose state, so the screen recomposes from it.
 */
class PlayerController(val model: AppModel, val sn: String, private val scope: CoroutineScope) {
    val player = StreamPlayer().apply { muted = model.settings.muted }
    val device get() = model.device(sn)

    var tab by mutableStateOf("live")
        private set
    var lens by mutableStateOf(model.settings.lensView(sn))
        private set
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
    var day: LocalDate by mutableStateOf(LocalDate.now())
        private set
    var ranges by mutableStateOf<List<Pair<Int, Int>>>(emptyList())
        private set
    var events by mutableStateOf<List<RecordedEvent>>(emptyList())
        private set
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
    var autoNext by mutableStateOf(model.settings.autoNextClip)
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

    private val zone = ZoneId.systemDefault()
    fun dayStartSec(d: LocalDate = day) = d.atStartOfDay(zone).toEpochSecond()
    fun isToday() = day == LocalDate.now()
    fun covered(sec: Int) = ranges.any { sec >= it.first && sec < it.second }

    fun open(startTab: String, event: RecordedEvent?, at: Long? = null, record: String? = null) {
        wantRecord = record
        model.playerOpen = true
        watchLive()
        watchClips()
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
                    player.handover { sink -> model.backend.live(sn, sink, audio = true) }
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
            playheadSec(st.positionMs) ?: st.seekingTo?.let { ((it / 1000) - dayStartSec()).toInt() } ?: resumeAt
        } else null
        resumePaused = tab == "playback" && paused
        stopPlayback()
    }

    /** Back in front: Live picks up the live stream again, Playback continues where it was. */
    fun onForeground() {
        if (!backgrounded) return
        backgrounded = false
        if (tab == "live") showLive()
        else resumeAt?.let { sec -> if (covered(sec)) seekTo(sec, hold = resumePaused) else events.firstOrNull { sec in it.startSec..it.endSec }?.let { playClip(it) } }
    }

    // ---- live -----------------------------------------------------------------------------

    fun showLive() {
        stopPlayback()
        tab = "live"
        message = null
        retries.clear()
        startLive()
    }

    private fun startLive() = player.play { sink -> model.backend.live(sn, sink, audio = true) }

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
                if (tab != "live" || backgrounded || switching != null) continue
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
                player.handover { sink -> model.backend.live(sn, sink, audio = true) }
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
                    message = "The live stream keeps dropping (${st.error ?: "ended"}). Tap Live to try again."
                    return@collect
                }
                retries.addLast(now)
                message = "Reconnecting…"
                kotlinx.coroutines.delay(1000L shl (retries.size - 1).coerceAtMost(4))
                if (tab == "live" && !backgrounded) { startLive(); message = null }
            }
        }
    }

    fun toggleMute() {
        muted = !muted
        model.settings.muted = muted
        player.setAudio(!muted)
    }

    fun chooseLens(v: String) {
        lens = v
        model.settings.setLensView(sn, v)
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

    /** Turn the PTZ lens to (x, y), 0..1 of the wide lens. */
    fun aimAt(x: Float, y: Float) {
        aimSent++
        ptz(PtzOp.Aim(x.toDouble().coerceIn(0.0, 1.0), y.toDouble().coerceIn(0.0, 1.0)))
    }

    /** Save the current position into preset slot `i` (the user's long-press); `done(true)` once the camera confirms. */
    fun savePreset(i: Int, done: (Boolean) -> Unit) = scope.launch {
        val ok = try { model.backend.ptz(sn, PtzOp.SavePreset(i)); true } catch (e: Exception) { message = "Couldn't save preset ${i + 1}: ${e.message}"; false }
        done(ok)
    }

    fun ptz(op: PtzOp) = scope.launch {
        try { model.backend.ptz(sn, op) } catch (e: Exception) { message = "PTZ: ${e.message}" }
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
        player.stopStream()
        resumeAt = null
        tab = "playback"
        message = null
        day = event?.let { LocalDate.parse(it.start.substring(0, 10)) } ?: LocalDate.now()
        autoplay = event?.id ?: true
        span = if (event != null) 1800f else 3 * 3600f
        loadDay()
    }

    /** Playback at a moment (unix seconds): the event that starts there if there is one, else the 24/7 footage. */
    /** From a notification: the recording it's about, by the station's id (matched before the time). */
    private var wantRecord: String? = null

    fun showPlaybackAt(atSec: Long) {
        player.stopStream()
        resumeAt = null
        tab = "playback"
        message = null
        day = java.time.Instant.ofEpochSecond(atSec).atZone(zone).toLocalDate()
        autoplay = atSec
        span = 1800f
        loadDay()
    }

    fun setDay(d: LocalDate, auto: Any? = null) {
        if (d > LocalDate.now()) return
        stopPlayback()
        resumeAt = null
        day = d
        autoplay = auto
        loadDay()
    }

    private fun loadDay() {
        loadJob?.cancel()
        val d = day
        loading = true
        ranges = emptyList()
        events = emptyList()
        loadJob = scope.launch {
            val from = dayStartSec(d)
            val to = minOf(from + DAY, System.currentTimeMillis() / 1000)
            val evD = async { runCatching { model.backend.events(sn, d.toString()) } }
            val rgD = async { runCatching { if (to > from) model.backend.continuousRanges(sn, from, to) else emptyList() } }
            val rg = rgD.await()
            ranges = rg.getOrDefault(emptyList()).map { r -> Pair((r.startSec - from).toInt().coerceAtLeast(0), (r.endSec - from).toInt().coerceAtMost(DAY)) }.filter { it.second > it.first }
            if (ranges.isNotEmpty()) model.learnContinuous(sn, true)
            val ev = evD.await()
            events = ev.getOrDefault(emptyList())
            loading = false
            if (ev.isFailure && rg.isFailure) message = "Couldn't load this day: ${ev.exceptionOrNull()?.message}"
            else if (events.isEmpty() && ranges.isEmpty() && autoplay == null) message = "Nothing recorded on this day."
            maybeAutoplay()
        }
    }

    private fun maybeAutoplay() {
        val a = autoplay ?: return
        autoplay = null
        when {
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
                    // Not in the list yet: the push comes while the camera is still recording. Read the day again
                    // (not the cached answer) right away, then a few more times.
                    else -> waitForEventAt(a)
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

    private fun waitForEventAt(atSec: Long) {
        message = "Finding the recording…"
        loadJob?.cancel()
        loadJob = scope.launch {
            repeat(6) {
                if (it > 0) kotlinx.coroutines.delay(3_000) // first look right away: a recording under way is listed too
                val fresh = runCatching { model.backend.events(sn, day.toString(), fresh = true) }.getOrNull() ?: return@repeat
                events = fresh
                val rel = atSec - dayStartSec()
                val e = wantRecord?.let { r -> fresh.firstOrNull { it.id == r } }
                    ?: fresh.filter { kotlin.math.abs(it.startSec - rel) <= 90 }.minByOrNull { kotlin.math.abs(it.startSec - rel) }
                if (e != null) { message = null; playEvent(e); return@launch }
            }
            message = "That recording isn't on the HomeBase (yet)."
        }
    }

    private fun findLatestDay() = scope.launch {
        for (i in 1..14) {
            val d = LocalDate.now().minusDays(i.toLong())
            val ev = runCatching { model.backend.events(sn, d.toString()) }.getOrNull() ?: continue
            if (tab != "playback") return@launch
            if (ev.isNotEmpty()) {
                setDay(d, auto = "latest")
                message = "Nothing recorded today. Showing ${dayLabel(d)}, the most recent day with recordings."
                return@launch
            }
        }
        message = "Nothing recorded in the last two weeks."
    }

    /** Seconds since midnight of the picture on screen, for the playhead and clock. */
    fun playheadSec(positionMs: Long): Int? = when (mode) {
        "cont" -> if (positionMs > 0) ((positionMs / 1000) - dayStartSec()).toInt() else null
        // Clip frames carry the recording's own clock: epoch ms from the HomeBase, else ms from the clip's start.
        "clip" -> clip?.let { if (positionMs > 1_000_000_000_000L) ((positionMs / 1000) - dayStartSec()).toInt() else it.startSec + (positionMs / 1000).toInt() }
        else -> null
    }

    fun tap(sec: Int) {
        if (!isToday() || sec < System.currentTimeMillis() / 1000 - dayStartSec()) {
            if (covered(sec)) return seekTo(sec)
            events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }?.let { return playClip(it) }
            message = "Nothing recorded at ${clock12(sec)}."
        } else message = "That hasn't happened yet."
    }

    fun playEvent(e: RecordedEvent) {
        if (covered(e.startSec)) seekTo(e.startSec - 2) else playClip(e)
    }

    /** 24/7 from `sec` of the day: in the running stream if there is one, else a new one. */
    fun seekTo(sec: Int, hold: Boolean = false) {
        val ms = (dayStartSec() + sec.coerceAtLeast(0)) * 1000L
        message = null
        paused = hold
        android.util.Log.d("eufy-app", "seekTo ${clock12(sec, seconds = true)} in-stream=${mode == "cont" && player.state.value.phase.let { it == StreamPlayer.Phase.PLAYING || it == StreamPlayer.Phase.CONNECTING }}")
        if (mode == "cont" && player.state.value.phase.let { it == StreamPlayer.Phase.PLAYING || it == StreamPlayer.Phase.CONNECTING }) {
            player.seek(ms, hold)
            return
        }
        mode = "cont"
        clip = null
        player.play(speed, seekingTo = ms) { sink -> model.backend.playback(sn, ms / 1000, sink, speed = speed, audio = !muted).also { if (hold) it.seek(ms, true) } }
    }

    fun playClip(e: RecordedEvent) {
        mode = "clip"
        clip = e
        paused = false
        message = null
        player.play(1) { sink ->
            // One handle for both, so whoever closes the stream closes the pacing thread too.
            val rt = RealtimeSink(sink)
            val inner = model.backend.eventPlayback(sn, e.id, rt)
            object : dev.eufyfix.core.api.StreamHandle by inner {
                override fun close() { rt.close(); inner.close() }
                override fun pause() { rt.paused = true; inner.pause() }
                override fun resume() { rt.paused = false; inner.resume() }
            }
        }
    }

    /**
     * The timeline came to rest at `sec`: play from there. In a gap, the event there, else the next recording
     * after it (the previous one when nothing follows).
     */
    fun seekNear(sec: Int) {
        android.util.Log.d("eufy-app", "seekNear ${clock12(sec, seconds = true)} mode=$mode phase=${player.state.value.phase} covered=${covered(sec)}")
        if (isToday() && sec >= System.currentTimeMillis() / 1000 - dayStartSec()) { message = "That hasn't happened yet."; return }
        if (covered(sec)) return seekTo(sec)
        events.firstOrNull { sec >= it.startSec - 2 && sec <= it.endSec }?.let { return playClip(it) }
        val nextRange = ranges.firstOrNull { it.first > sec }?.first
        val nextEvent = events.firstOrNull { it.startSec > sec }
        when {
            nextRange != null && (nextEvent == null || nextRange <= nextEvent.startSec) -> seekTo(nextRange)
            nextEvent != null -> playEvent(nextEvent)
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
        val pos = playheadSec(player.state.value.positionMs) ?: return
        val target = (pos + seconds).coerceIn(0, DAY - 1)
        if (mode == "cont") seekTo(target) else clip?.let { c -> if (covered(target)) seekTo(target) else if (target < c.startSec || target > c.endSec) tap(target) }
    }

    fun changeSpeed(v: Int) {
        speed = v
        model.settings.playbackSpeed = v
        if (mode == "cont") player.setSpeed(v)
    }

    fun nextEvent(forward: Boolean) {
        val pos = playheadSec(player.state.value.positionMs) ?: 0
        val e = if (forward) events.firstOrNull { it.startSec > pos + 3 } else events.lastOrNull { it.startSec < pos - 3 }
        e?.let { playEvent(it) }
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

    fun toggleAutoNext() {
        autoNext = !autoNext
        model.settings.autoNextClip = autoNext
    }

    /** How far into the clip the picture on screen is, 0..1 (null when no clip is playing). */
    fun clipProgress(positionMs: Long): Float? {
        val c = clip ?: return null
        if (mode != "clip" || positionMs <= 0) return null
        val dur = (c.endSec - c.startSec).coerceAtLeast(1)
        val into = if (positionMs > 1_000_000_000_000L) positionMs / 1000.0 - dayStartSec() - c.startSec else positionMs / 1000.0
        return (into / dur).toFloat().coerceIn(0f, 1f)
    }

    /** Clips: when one ends, the next one of the day plays (after a beat: its last frames are still being shown). */
    private fun watchClips() = scope.launch {
        player.state.distinctUntilChanged { a, b -> a.phase == b.phase }.collect { st ->
            if (st.phase != StreamPlayer.Phase.ENDED) return@collect
            val c = clip ?: return@collect
            fun still() = clip?.id == c.id && mode == "clip" && tab == "playback" && !timelineView && !backgrounded && autoNext &&
                player.state.value.phase == StreamPlayer.Phase.ENDED
            if (!still()) return@collect
            kotlinx.coroutines.delay(900)
            if (!still()) return@collect
            val i = events.indexOfFirst { it.id == c.id }
            if (i >= 0) events.getOrNull(i + 1)?.let { playClip(it) } // the day's last clip: it stays on its final frame
        }
    }

    private fun stopPlayback() {
        player.stopStream()
        mode = null
        clip = null
        paused = false
    }
}
