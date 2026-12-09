package dev.eufyfix.app.media

import android.view.Surface
import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.StreamHandle
import dev.eufyfix.core.api.VideoCodec
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/**
 * One on-screen stream: receives a backend stream as a [MediaSink], paces it ([Pacer]) and drives the
 * [VideoDecoder] and [AudioPlayer]. Live and 24/7 playback work the same way (both arrive in real time).
 * The UI observes [state]; it's updated a few times a second at most, never per frame.
 *
 * Every call into the backend's stream (open, seek, speed, pause, close) runs on one background thread, in
 * order, so the UI thread never waits on network or stream locks; back-to-back seeks collapse into the last.
 *
 * Each stream feeds the player through its own [Feed]; only the active one reaches the decoder. [handover] opens a
 * replacement stream alongside the current one and switches to it on its first keyframe, so the picture keeps
 * going (e.g. the phone switched networks: the old stream plays on until the new one is ready).
 */
class StreamPlayer(compact: Boolean = false) {
    enum class Phase { IDLE, CONNECTING, PLAYING, ENDED, ERROR }

    data class State(
        val phase: Phase = Phase.IDLE,
        val width: Int = 0,
        val height: Int = 0,
        /** The stream timestamp of the picture on screen (recorded epoch ms in playback). */
        val positionMs: Long = 0,
        val firstFrameMs: Long = 0,
        val jitterMs: Int = 0,
        val fps: Double = 0.0,
        val dropped: Long = 0,
        val decoder: String = "",
        val error: String? = null,
        /** A seek (or a stream start at a time) is on its way: the stream timestamp it's going to. */
        val seekingTo: Long? = null,
        /** A [handover] is under way (the replacement hasn't shown a picture yet). */
        val handingOver: Boolean = false,
    )

    private val _state = MutableStateFlow(State())
    val state: StateFlow<State> = _state.asStateFlow()

    private val pacer = Pacer()
    /**
     * Sound's own clock: it comes 0.1-0.6 s behind the picture with the same timestamp, in bursts of its own, so it
     * gets its own adaptive buffer (its timestamps still show where a real hole is).
     */
    private val soundPacer = Pacer(immediateFirst = false, minJitterMs = 250.0)

    private fun resetPacers(speed: Double) {
        synchronized(pacer) { pacer.reset(speed) }
        synchronized(soundPacer) { soundPacer.reset(speed) }
    }
    private val audio = AudioPlayer()
    @Volatile private var handle: StreamHandle? = null // touched on [control] only
    /** A replacement being opened by [handover], until its first keyframe. */
    @Volatile private var candidate: StreamHandle? = null // touched on [control] only
    @Volatile private var activeFeed: Feed? = null
    @Volatile private var pendingFeed: Feed? = null
    private val swapLock = Any()
    /** Media bytes received by the stream on screen (for the stats panel's data rate). */
    val rxBytes = java.util.concurrent.atomic.AtomicLong()
    /** When the on-screen stream's last video frame arrived (System.nanoTime(); 0 = none yet). */
    @Volatile var lastVideoNs = 0L
        private set
    /** Gaps of over a second between video frames while playing, the longest, and when the last one ended. */
    @Volatile var stalls = 0
        private set
    @Volatile var longestStallMs = 0L
        private set
    @Volatile var lastStallAtMs = 0L
        private set
    private val control = Executors.newSingleThreadExecutor { r -> Thread(r, "stream-control").apply { isDaemon = true } }
    private val generation = AtomicInteger()
    private val pendingSeek = AtomicReference<Pair<Long, Boolean>?>(null)
    @Volatile private var startedNs = 0L
    @Volatile private var speed = 1.0
    private var lastUi = 0L
    private var lastOut = 0L
    private var lastOutNs = 0L

    private val video = VideoDecoder(object : VideoDecoder.Listener {
        override fun onVideoSize(width: Int, height: Int) = _state.update { it.copy(width = width, height = height) }
        override fun onRendered(timestampMs: Long) {
            val now = System.nanoTime()
            // From the state, not a flag: a late frame of the previous stream can't leave the spinner up.
            if (_state.value.phase == Phase.CONNECTING) _state.update {
                if (it.phase == Phase.CONNECTING) it.copy(phase = Phase.PLAYING, error = null, firstFrameMs = (now - startedNs) / 1_000_000, decoder = decoderName) else it
            }
            // The seek has landed once a picture near its target is on screen (not one from before it).
            val target = _state.value.seekingTo
            // (Not while a handover is under way: the outgoing stream's pictures aren't the ones being waited for.)
            // (And only from a keyframe that came in after the seek was asked: a late frame of the stream it replaced
            // can be near the target too, and would end the wait before the new stream had sent anything.)
            // (Or, as a backstop, 1.5 s after a keyframe that came after the ask has been shown: the HomeBase answers
            // a time it has nothing for with the next footage it has, however far.)
            val fresh = lastKeyInNs >= seekAskedNs
            if (target != null && !_state.value.handingOver && fresh && (kotlin.math.abs(timestampMs - target) < 20_000 || now - lastKeyInNs > 1_500_000_000L)) {
                android.util.Log.d("eufy-app", "seek shown ${(now - seekAskedNs) / 1_000_000} ms after it was asked (keyframe in ${(lastKeyInNs - seekAskedNs) / 1_000_000} ms)")
                _state.update { it.copy(seekingTo = null, positionMs = timestampMs) }
                lastUi = now
            }
            if (now - lastUi > 250_000_000L) {
                val outs = framesOut
                val fps = if (lastOutNs > 0) (outs - lastOut) * 1e9 / (now - lastOutNs) else 0.0
                lastOut = outs
                lastOutNs = now
                lastUi = now
                _state.update { it.copy(positionMs = timestampMs, jitterMs = pacer.jitterMs.toInt(), fps = fps, dropped = dropped) }
            }
        }
        override fun onError(message: String) = _state.update { it.copy(phase = Phase.ERROR, error = message, seekingTo = null) }
    }, compact)
    private val decoderName: String get() = video.decoderName
    private val framesOut: Long get() = video.framesOut
    private val dropped: Long get() = video.dropped

    /** The sound's queue, rate and glitches (for the stats panel); null before any sound. */
    val audioStats: AudioPlayer.Stats? get() = audio.stats

    var muted: Boolean
        get() = audio.muted
        set(v) { audio.muted = v }

    fun setSurface(surface: Surface?) = video.setSurface(surface)

    /** The renderer showing this player's pictures (set by the view while it's on screen): for snapshots. */
    @Volatile var renderer: SplitRenderer? = null

    /**
     * Also gets every frame of the stream on screen, as it arrives (e.g. a recording). Called on the network thread:
     * must not block.
     */
    @Volatile var tap: MediaSink? = null
    fun releaseSurface(surface: Surface, then: () -> Unit = {}) = video.releaseSurface(surface, then)

    /** Start showing a stream: `open` is given this player as the sink and returns the backend's handle. */
    private fun onControl(op: (StreamHandle) -> Unit) = runCatching {
        control.execute { handle?.let { h -> runCatching { op(h) } } }
    }

    fun play(speed: Int = 1, seekingTo: Long? = null, open: (MediaSink) -> StreamHandle) {
        stopStream()
        val gen = generation.get()
        this.speed = speed.toDouble()
        resetPacers(this.speed)
        startedNs = System.nanoTime()
        lastVideoNs = 0L
        // The last frame stays on screen until the new stream's first: keep its size, or it's redrawn in a
        // default 16:9 shape (stretched) meanwhile.
        val prev = _state.value
        _state.value = State(phase = Phase.CONNECTING, seekingTo = seekingTo, width = prev.width, height = prev.height)
        seekAskedNs = System.nanoTime()
        val feed = Feed()
        synchronized(swapLock) { activeFeed = feed; pendingFeed = null }
        runCatching {
            control.execute {
                if (generation.get() != gen) return@execute
                handle = try {
                    open(feed)
                } catch (e: Exception) {
                    _state.update { State(phase = Phase.ERROR, error = e.message ?: e.toString(), width = it.width, height = it.height) }
                    null
                }
            }
        }
    }

    /**
     * Open a replacement for the current stream (`open` gets its own sink) and switch to it on its first keyframe;
     * the current stream keeps playing meanwhile, and is closed at the switch. If the current one dies first, the
     * last picture stays until the replacement arrives. If the replacement fails, the current one carries on (or,
     * if it's gone too, the error shows). A [play] or [stopStream] meanwhile abandons it.
     *
     * Switching to a different kind of stream (live to a recording and back): `speed` is the replacement's pace,
     * `seekingTo` the recorded time it starts at (shown as a seek until a picture from there is on screen), and
     * `onResult` hears (on a stream thread) whether it took over (`true`) or failed before its first picture.
     */
    fun handover(speed: Int? = null, seekingTo: Long? = null, onResult: ((Boolean) -> Unit)? = null, open: (MediaSink) -> StreamHandle) {
        val gen = generation.get()
        val feed = Feed().also { it.speed = speed; it.seekingTo = seekingTo; it.onResult = onResult }
        synchronized(swapLock) { pendingFeed = feed }
        if (seekingTo != null) seekAskedNs = System.nanoTime()
        _state.update { it.copy(handingOver = true, seekingTo = seekingTo ?: it.seekingTo) }
        runCatching {
            control.execute {
                if (generation.get() != gen || pendingFeed !== feed) return@execute
                candidate?.let { runCatching { it.close() } }
                candidate = try {
                    open(feed)
                } catch (e: Exception) {
                    android.util.Log.w("eufy-app", "handover: the replacement stream didn't open: ${e.message}")
                    synchronized(swapLock) { if (pendingFeed === feed) pendingFeed = null }
                    _state.update { it.copy(handingOver = false, seekingTo = if (feed.seekingTo != null) null else it.seekingTo) }
                    if (activeFeed?.ended == true) _state.update { it.copy(phase = Phase.ERROR, error = e.message ?: e.toString()) }
                    feed.onResult?.invoke(false)
                    null
                }
            }
        }
    }

    /** Give up on a [handover] under way: the current stream carries on. */
    fun cancelHandover() {
        val (feed, active) = synchronized(swapLock) { (pendingFeed to activeFeed).also { pendingFeed = null } }
        if (feed == null) return
        _state.update { it.copy(handingOver = false, seekingTo = if (feed.seekingTo != null) null else it.seekingTo) }
        // The current stream ended while it was being replaced (its end was held back): say so now, or the player
        // would sit on a dead stream.
        if (active?.ended == true) ended(active.endError)
        runCatching {
            control.execute {
                candidate?.let { runCatching { it.close() } }
                candidate = null
            }
        }
    }

    /** The replacement's first keyframe (network thread): make it the active stream. */
    private fun promote(feed: Feed): Boolean {
        val gen = generation.get()
        synchronized(swapLock) {
            if (pendingFeed !== feed) return false
            pendingFeed = null
            activeFeed = feed
        }
        // The replacement plays even if the old stream had already failed: clear that error.
        _state.update {
            val failed = it.phase == Phase.ERROR || it.phase == Phase.ENDED
            it.copy(handingOver = false, phase = if (failed) Phase.CONNECTING else it.phase, error = if (failed) null else it.error)
        }
        startedNs = System.nanoTime()
        lastVideoNs = 0L
        feed.speed?.let { speed = it.toDouble() }
        resetPacers(speed) // new timeline: the first frame shows at once
        // The old stream's pictures still queued go too (the last one shown stays up). A recording arrives ahead of
        // real time, so seconds of it wait here scheduled for later; left in, they were drawn between the new
        // stream's pictures, and going live flickered between the two until they ran out.
        video.flush()
        audio.flush()
        runCatching {
            control.execute {
                // A play() or stop since (queued ahead of this) has replaced both: swapping now would close its stream.
                if (generation.get() != gen) return@execute
                val old = handle
                handle = candidate
                candidate = null
                old?.let { runCatching { it.close() } }
            }
        }
        android.util.Log.d("eufy-app", "handover: switched to the new stream")
        feed.onResult?.invoke(true)
        return true
    }

    @Volatile private var seekAskedNs = 0L
    @Volatile private var lastKeyInNs = 0L

    fun seek(timestampMs: Long, hold: Boolean = false) {
        seekAskedNs = System.nanoTime()
        _state.update { it.copy(seekingTo = timestampMs) }
        pendingSeek.set(timestampMs to hold)
        runCatching {
            control.execute {
                val (t, h) = pendingSeek.getAndSet(null) ?: return@execute
                // During a handover to a recording the seek is for the replacement, still opening.
                (candidate ?: handle)?.let { runCatching { it.seek(t, h) } }
            }
        }
    }

    fun setSpeed(value: Int) {
        speed = value.toDouble()
        resetPacers(speed)
        pendingFeed?.let { if (it.speed != null) it.speed = value }
        onControl { it.setSpeed(value) }
        onCandidate { it.setSpeed(value) }
    }

    fun setAudio(on: Boolean) {
        muted = !on
        onControl { it.setAudio(on) }
        onCandidate { it.setAudio(on) }
    }

    /** The same for a [handover]'s replacement, if one is opening. */
    private fun onCandidate(op: (StreamHandle) -> Unit) = runCatching {
        control.execute { candidate?.let { h -> runCatching { op(h) } } }
    }

    fun pause() = onControl { it.pause() }
    fun resume() {
        resetPacers(speed)
        onControl { it.resume() }
    }

    fun stopStream() {
        generation.incrementAndGet()
        pendingSeek.set(null)
        synchronized(swapLock) { activeFeed = null; pendingFeed = null }
        // Nothing is streaming now (the last picture stays on screen: its size is kept).
        _state.update { it.copy(handingOver = false, phase = Phase.IDLE, seekingTo = null) }
        runCatching {
            control.execute {
                handle?.let { runCatching { it.close() } }
                handle = null
                candidate?.let { runCatching { it.close() } }
                candidate = null
            }
        }
        video.flush()
        audio.flush()
    }

    fun release() {
        stopStream()
        control.shutdown()
        video.release()
        audio.release()
    }

    // ---- feeds (network thread) ----------------------------------------------------------------

    /** One stream's way in: only the active feed reaches the decoder; a pending one waits for its first keyframe. */
    private inner class Feed : MediaSink {
        @Volatile var ended = false
        /** Why it ended (kept while a handover was under way, to report if that is given up). */
        @Volatile var endError: Throwable? = null
        /** A [handover]'s replacement: its pace, where it starts, and who hears how it went. */
        @Volatile var speed: Int? = null
        @Volatile var seekingTo: Long? = null
        @Volatile var onResult: ((Boolean) -> Unit)? = null

        private fun active() = activeFeed === this

        override fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
            if (!active()) {
                if (!keyframe || pendingFeed !== this || !promote(this)) return
            }
            rxBytes.addAndGet(data.size.toLong())
            tap?.onVideo(codec, keyframe, timestampMs, width, height, data)
            video(codec, keyframe, timestampMs, width, height, data)
        }

        override fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec) {
            if (!active()) return
            rxBytes.addAndGet(data.size.toLong())
            // How late sound has been arriving sets how much of it to keep queued.
            synchronized(soundPacer) {
                soundPacer.onArrival(timestampMs, System.nanoTime())
                audio.targetDelayMs = soundPacer.jitterMs
            }
            tap?.onAudio(timestampMs, data, codec)
            audio.submit(codec, data, timestampMs)
        }

        override fun onFlush() {
            if (active()) flushed()
        }

        override fun onEnd(error: Throwable?) {
            endError = error
            ended = true
            if (active()) {
                // Being replaced: keep the last picture until the replacement arrives instead of an error.
                if (pendingFeed != null) return
                ended(error)
            } else if (pendingFeed === this) {
                synchronized(swapLock) { if (pendingFeed === this) pendingFeed = null }
                _state.update { it.copy(handingOver = false, seekingTo = if (seekingTo != null) null else it.seekingTo) }
                android.util.Log.w("eufy-app", "handover: the replacement stream ended before its first picture: ${error?.message}")
                if (activeFeed?.ended == true) ended(error)
                onResult?.invoke(false)
            }
        }
    }

    private fun video(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
        val nowNs = System.nanoTime()
        val prev = lastVideoNs
        if (prev != 0L && _state.value.phase == Phase.PLAYING) {
            val gapMs = (nowNs - prev) / 1_000_000
            if (gapMs > 1000) {
                stalls++
                if (gapMs > longestStallMs) longestStallMs = gapMs
                lastStallAtMs = System.currentTimeMillis()
                android.util.Log.d("eufy-app", "video resumed after a ${gapMs} ms gap")
            }
        }
        lastVideoNs = nowNs
        if (keyframe && _state.value.seekingTo != null) lastKeyInNs = nowNs
        val presentNs = synchronized(pacer) { pacer.onArrival(timestampMs, nowNs) }
        video.submit(codec, keyframe, timestampMs, width, height, data, presentNs)
    }

    private fun flushed() {
        resetPacers(speed)
        video.flush()
        audio.flush()
    }

    private fun ended(error: Throwable?) {
        _state.update {
            if (error != null) it.copy(phase = Phase.ERROR, error = error.message ?: error.toString(), seekingTo = null)
            else it.copy(phase = Phase.ENDED, seekingTo = null)
        }
    }
}
