package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.Range
import dev.eufyfix.core.api.StreamHandle
import dev.eufyfix.core.api.VideoCodec
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.ScheduledExecutorService
import java.util.concurrent.TimeUnit

/**
 * 24/7 (continuous) recording on a HomeBase 3: ranges and paced playback. A port of this repo's lib/continuous.mjs.
 *
 * Wire (verified on a T8030 + S4; ids from eufy's T8030/T8172 plugins):
 *  - ranges: 1700 wrapper, commandType 6000 `{begin_time, end_time, device_sn, sensor_id:0}` (unix s) → a notify
 *    `{cmd:6000, payload:{videos:[{start_time, stop_time}]}}`.
 *  - play: 1700 / 6001 `{play_type:0, cmd:0, begin_time, device_sn, file_path:"", play_speed, session_id:125, index:0,
 *    sensor_id:0, key:null}`; it starts at the first keyframe at/after begin_time. Media arrives on channel 101: 1300
 *    video (22-byte header, 6-byte epoch-ms stamp @14, clear Annex-B; units above 400 KiB in 409,600-byte pieces),
 *    1301 audio (16-byte header + ADTS).
 *  - verbs (research/probes-2.md §3): `cmd:1` (short form) pauses the feed within ~25 ms; `cmd:2` with the open fields
 *    repeated (begin_time unchanged) resumes it from the exact place 24–42 ms later, P-frames first (the decoder
 *    carries on); a new `cmd:0` replaces the feed (a far seek: `cmd:1` then `cmd:0`, ~1.3 s to the first frame).
 *    `cmd:5` (seek) is accepted and ignored on 24/7: never used.
 *  - `play_speed` is the feed rate: 1 ≈ 2× real time with audio; 2–4 every frame, no audio, ~300×; 8+ keyframes only.
 *
 * Frames are queued and released to the sink on the recording's clock × speed (8 ms tick), so the sink sees playback
 * in real time like live. When the queue runs far ahead (or the user has paused with a few seconds queued) the feed
 * is paused, and resumed when it runs low; speed/audio changes refeed (`cmd:0`) from the next keyframe ahead; 45 s /
 * 80 MB of released footage is kept for instant backward seeks. Timestamps given to the sink are the recorded epoch
 * ms.
 */
internal object ContinuousPlayback {
    const val PLAYBACK_CHANNEL = 101
    val SPEEDS = listOf(1, 2, 4, 8, 16)
    private const val CMD_SYNC = 6000
    private const val CMD_PLAY = 6001
    private const val NO_FOOTAGE_MS = 12_000L
    /**
     * No answer this long after asking: give up on this connection (the player reopens on a fresh one). Not sooner:
     * the HomeBase takes 0.6–4.6 s to start older footage (measured 2026-12-06: 9:14 PM took 4.6 s, 5:07 PM 3.4 s),
     * and at 3.5 s every attempt was abandoned just before its answer, over and over: the "stuck after seeking".
     */
    private const val REASK_MS = 8_000L

/** Most footage queued ahead of the playhead, whatever the speed (the heap isn't large). */
private const val QUEUE_MAX_BYTES = 48L * 1024 * 1024
    /** The error a stuck feed ends with (the player reopens it on a fresh connection). */
    const val STUCK = "the HomeBase stopped answering"
    /** At most one play this often (see startFeed). */
    private const val MIN_FEED_GAP_MS = 1_500L
    /** Between a stop/pause and the next play or resume. */
    private const val STOP_GAP_MS = 300L
    /** Paused by the user: let this much queue up ahead, then pause the HomeBase's feed too. */
    private const val USER_PAUSE_AHEAD_MS = 3_000L
    /** A resumed feed that sends nothing this long is restarted instead (`cmd:0` after the last frame queued). */
    private const val RESUME_WATCH_MS = 3_000L
    /** A seek's answer starts at the keyframe at or just after the time asked for: within this. */
    private const val NEAR_MS = 120_000L
    private const val IDLE_END_MS = 15_000L
    private const val HISTORY_MS = 45_000L
    private const val HISTORY_BYTES = 32L * 1024 * 1024
    private const val PRE_ROLL_S = 2
    /** Footage kept from places a seek left, so going back there is instant (count, total bytes, per place). */
    private const val CACHE_SEGMENTS = 6
    private const val CACHE_BYTES = 24L * 1024 * 1024
    private const val SEGMENT_BYTES = 16L * 1024 * 1024

    /**
     * Whether a seek to `t` is answered by the seek play starting at `from`: its first keyframe is at or after
     * `from`, and a seek's own play would start [PRE_ROLL_S] before `t`, so anything from there to `t` is the same place.
     */
    internal fun feedGoesTo(from: Long, t: Long): Boolean = t >= from && t - from <= PRE_ROLL_S * 1000L

    /** stationSn → the playback running there (the station serves one at a time). */
    private val active = ConcurrentHashMap<String, Player>()

    private fun control(session: P2PSession, channel: Int, commandType: Int, data: Map<String, Any?>) {
        if (!session.sendRawLevel2(jsonString(linkedMapOf("commandType" to commandType, "data" to data)), channel, Cmd.CONTROL_PAYLOAD))
            throw IllegalStateException("HomeBase not connected (or no level-2 key)")
    }

    /** Range answers aren't tagged by camera or query: one query at a time per HomeBase. */
    private val rangeLocks = ConcurrentHashMap<String, Mutex>()

    suspend fun ranges(b: DirectBackend, sn: String, fromSec: Long, toSec: Long, timeoutMs: Long = 10_000): List<Range> {
        val station = b.info(sn).stationSn
        // Once asked, the exchange runs to its answer (or timeout) even if the caller goes away, so its late answer
        // can't be taken as the next query's.
        return rangeLocks.getOrPut(station) { Mutex() }.withLock { withContext(NonCancellable) { rangesNow(b, sn, fromSec, toSec, timeoutMs) } }
    }

    private suspend fun rangesNow(b: DirectBackend, sn: String, fromSec: Long, toSec: Long, timeoutMs: Long): List<Range> {
        val channel = b.cameraChannel(sn)
        val session = b.controlSession(sn)
        val done = CompletableDeferred<List<Range>>()
        val l: (P2PFrame) -> Unit = { f ->
            val j = f.json
            val p = j["payload"]
            if (j["cmd"].int == CMD_SYNC && p is kotlinx.serialization.json.JsonObject && (p["begin_time"] == null || p["begin_time"].long == fromSec)) {
                val vids = p["videos"].arr ?: emptyList()
                done.complete(vids.mapNotNull { v ->
                    val s = v["start_time"].long ?: return@mapNotNull null
                    val e = v["stop_time"].long ?: return@mapNotNull null
                    if (e > s) Range(s, e) else null
                })
            }
        }
        session.frameListeners += l
        try {
            control(session, channel, CMD_SYNC, linkedMapOf("begin_time" to fromSec, "end_time" to toSec, "device_sn" to sn, "sensor_id" to 0))
            return withTimeoutOrNull(timeoutMs) { done.await() } ?: throw IllegalStateException("the HomeBase didn't answer the 24/7 range query")
        } finally {
            session.frameListeners -= l
        }
    }

    fun open(b: DirectBackend, scope: CoroutineScope, sn: String, beginSec: Long, sink: MediaSink, speed: Int, audio: Boolean, log: (String) -> Unit): StreamHandle {
        val h = Handle()
        scope.launch {
            try {
                val info = b.info(sn)
                val channel = b.cameraChannel(sn)
                val session = b.controlSession(sn)
                synchronized(h) {
                    if (h.closed) return@launch
                    val p = Player(session, info.stationSn, sn, channel, sink, if (speed in SPEEDS) speed else 1, audio, log)
                    h.player = p
                    p.start(beginSec * 1000)
                    h.pending.forEach { it(p) }
                    h.pending.clear()
                }
            } catch (e: Throwable) {
                if (!h.closed) try { sink.onEnd(e) } catch (_: Exception) {}
            }
        }
        return h
    }

    /** The handle the app holds; calls made before the player exists are replayed onto it. */
    private class Handle : StreamHandle {
        @Volatile var player: Player? = null
        @Volatile var closed = false
        val pending = ArrayList<(Player) -> Unit>()

        private fun run(op: (Player) -> Unit) {
            synchronized(this) {
                val p = player
                if (p == null) { pending += op; return }
                op(p)
            }
        }

        override fun seek(timestampMs: Long, hold: Boolean) = run { it.seek(timestampMs, hold) }
        override fun setSpeed(speed: Int) = run { it.setSpeed(speed) }
        override fun setAudio(on: Boolean) = run { it.setAudio(on) }
        override fun pause() = run { it.pause() }
        override fun resume() = run { it.resume() }
        override fun close() {
            synchronized(this) { closed = true }
            player?.stop(null, notify = false)
        }
    }

    private class Item(
        val ts: Long, val video: Boolean, val key: Boolean, val data: ByteArray,
        val codec: VideoCodec = VideoCodec.H264, val width: Int = 0, val height: Int = 0,
    )

    private class Gate(val from: Long, val at: Long, val seek: Boolean)

    private class Player(
        val session: P2PSession, val stationSn: String, val sn: String, val channel: Int,
        val sink: MediaSink, initialSpeed: Int, audio: Boolean, val log: (String) -> Unit,
    ) {
        private val lock = Any()
        private var speed = initialSpeed
        private val tag = "[24/7 ${sn.takeLast(4)}]"
        private val t0 = System.currentTimeMillis()
        private var wantAudio = audio
        private var userPaused = false
        private var paused = false
        private var stepOne = false
        private var queue = ArrayList<Item>()
        /** Bytes in [queue], kept as it changes (summing it per frame and per tick walked the whole queue). */
        private var queueBytes = 0L
        private var history = ArrayList<Item>()
        private var historyBytes = 0L
        private class Segment(val items: List<Item>, val bytes: Long)
        private val segments = ArrayList<Segment>() // most recent last
        private var anchorWall = 0L
        private var anchorTs = 0L
        private var anchored = false
        private var lastReleased: Long? = null
        private var lastQueuedTs = Long.MIN_VALUE
        private var lastVideoTs: Long? = null
        private var dropAudio = false
        private var configured = false
        private var lastCodec = VideoCodec.H264
        /** The open feed's play_speed (0: none). */
        private var feed = 0
        /** The open feed is paused (`cmd:1`) and resumes where it stopped (`cmd:2`). */
        private var feedPaused = false
        /** When a resume went out, until its first video arrives (0: none outstanding). */
        private var resumeSentAt = 0L
        private var statPauses = 0; private var statResumes = 0
        /** No feed; the next one starts (`cmd:0`) at this keyframe once the queue runs low (after a cached seek). */
        private var restartAt: Long? = null
        private var gate: Gate? = null
        // Seek tracing (EUFY_TRACE=1): what arrives between a play command and the keyframe the gate accepts.
        private val trace = System.getenv("EUFY_TRACE") != null
        private var traceAny = false; private var traceVideo = false; private var traceRejected = 0
        private var lastFrameAt = 0L
        private var awaitingSince = t0
        private var lastFeedAt = 0L
        private var deferredFeed: Long? = null
        private var reasked = false
        /** The feed last asked for has answered: video near [feedFrom] has come (for the re-ask; not tied to tracing). */
        @Volatile private var gotAny = false
        /** Where the feed last asked for starts (epoch ms). */
        @Volatile private var feedFrom = 0L
        /** A hole in the video since the last keyframe (lost datagrams): nothing is queued until the next keyframe. */
        private var needKey = false
        private val gapListener: () -> Unit = { synchronized(lock) { assembler.discard(); needKey = true } }
        private var playArgs: Map<String, Any?>? = null
        private var statVideo = 0; private var statAudio = 0; private var statDropped = 0; private var statFeeds = 0
        private var firstMs: Long? = null
        private var assembler = AccessUnitAssembler(AccessUnitAssembler.HB3_CHUNK) { statDropped++ }
        private val tick: ScheduledExecutorService = Executors.newSingleThreadScheduledExecutor { r -> Thread(r, "pb-tick").apply { isDaemon = true } }
        private val stoppedFlag = java.util.concurrent.atomic.AtomicBoolean(false)
        private val stopped get() = stoppedFlag.get()
        private val listener: (P2PFrame) -> Unit = { f -> onData(f) }
        private val closeListener: () -> Unit = { stop(IllegalStateException("P2P session lost"), notify = true) }
        /** Serialises emitting released frames with a seek's flush (taken before [lock], never inside it). */
        private val emitLock = Any()

        private fun feedFor() = if (speed >= 16) 8 else if (speed == 1 && wantAudio) 1 else 2
        private fun gapMs() = if (feed >= 8 || speed >= 16) 30_000L else 3_000L
        private fun ahead(): Long = if (queue.isEmpty()) 0 else queue.last().ts - (lastReleased ?: queue.first().ts)
        private fun lowMs() = maxOf(15_000L, 4_000L * speed)
        private fun highMs() = lowMs() + (30_000L * maxOf(1.0, speed / 2.0)).toLong()

        fun start(fromMs: Long) {
            active.put(stationSn, this)?.let { if (it !== this) it.stop(IllegalStateException("another 24/7 playback started on this HomeBase"), notify = true) }
            session.frameListeners += listener
            session.closeListeners += closeListener
            session.videoGapListeners += gapListener
            synchronized(lock) { startFeed(fromMs, seek = true) }
            tick.scheduleWithFixedDelay({ onTick() }, 8, 8, TimeUnit.MILLISECONDS)
        }

        private fun sendPause() {
            lastStopAt = System.currentTimeMillis()
            try {
                control(session, channel, CMD_PLAY, linkedMapOf("cmd" to 1, "play_type" to 0, "device_sn" to sn, "play_speed" to 1, "session_id" to 125, "sensor_id" to 0))
            } catch (_: Exception) {}
        }

        /** End the HomeBase's feed (if one runs; a paused one is already quiet); true when a stop went out. */
        private fun halt(): Boolean {
            if (feed == 0) return false
            feed = 0
            resumeSentAt = 0L
            if (feedPaused) { feedPaused = false; return false } // a later cmd:0 replaces it
            sendPause()
            return true
        }

        /** Under lock: pause the running feed where it is; nothing queued is dropped (late frames are kept too). */
        private fun pauseFeed() {
            if (feed == 0 || feedPaused) return
            sendPause()
            feedPaused = true
            resumeSentAt = 0L
            statPauses++
        }

        /** Under lock: resume a paused feed from where it stopped (the open fields repeated with cmd:2). */
        private fun resumeFeed() {
            val args = playArgs
            if (!feedPaused || args == null) return
            feedPaused = false
            resumeSentAt = System.currentTimeMillis()
            lastFrameAt = resumeSentAt // (the idle-end clock: the pause wasn't idleness)
            statResumes++
            try { control(session, channel, CMD_PLAY, LinkedHashMap(args).apply { put("cmd", 2) }) }
            catch (e: Exception) { log("$tag resume not sent: ${e.message}") }
        }

        /** When the last stop went out, and a play waiting for the gap after it (sent by the tick). */
        private var lastStopAt = 0L
        private var playDueAt = 0L

        private fun sendPlay() {
            playDueAt = 0L
            lastFeedAt = System.currentTimeMillis()
            // (Not thrown: from the tick it would drop the frames already taken off the queue. A play that didn't go
            // out ends as a feed that never answers, and the player reopens on a fresh connection.)
            try { playArgs?.let { control(session, channel, CMD_PLAY, it) } }
            catch (e: Exception) { log("$tag play not sent: ${e.message}") }
        }

        private fun startFeed(fromTs: Long, seek: Boolean = false) {
            // Scrubbing: a refeed right after another one waits a moment (the latest place wins), so the HomeBase
            // isn't restarted dozens of times a second and gets to answer the place the timeline came to rest on.
            val now = System.currentTimeMillis()
            // A search still under way is simply replaced: the pause and the new play cancel it. (Measured 2026-12-08:
            // sent 0.3–3 s into a slow search on the same connection, the new place played 0.5–1.9 s later, 8 of 8; a play
            // on a fresh connection right after giving a search up never answered, 0 of 3.) Never more than one play every
            // MIN_FEED_GAP_MS, though, the latest place winning: three in as many seconds wedged it. (Whether or not
            // the play before has landed: a quick one lands in half a second.)
            if (seek && feed != 0 && now - lastFeedAt < MIN_FEED_GAP_MS) {
                deferredFeed = fromTs
                gate = Gate(fromTs, now, true)
                awaitingSince = now
                return
            }
            deferredFeed = null
            lastFeedAt = now
            reasked = false
            val stopped = halt()
            restartAt = null
            feed = feedFor()
            statFeeds++
            gate = Gate(fromTs, System.currentTimeMillis(), seek)
            traceAny = false; traceVideo = false; traceRejected = 0
            gotAny = false
            feedFrom = fromTs
            needKey = false
            awaitingSince = System.currentTimeMillis(); lastFrameAt = awaitingSince
            assembler.discard()
            assembler = AccessUnitAssembler(AccessUnitAssembler.HB3_CHUNK) { statDropped++ }
            val args = linkedMapOf<String, Any?>(
                "play_type" to 0, "cmd" to 0, "begin_time" to Math.floorDiv(fromTs, 1000L) - (if (seek) 0 else PRE_ROLL_S),
                "device_sn" to sn, "file_path" to "", "play_speed" to feed, "session_id" to 125, "index" to 0, "sensor_id" to 0, "key" to null,
            )
            playArgs = args
            // Right after a stop the HomeBase needs a moment before the next play (back to back, it can miss it).
            if (stopped || now - lastStopAt < STOP_GAP_MS) playDueAt = maxOf(now, lastStopAt) + STOP_GAP_MS else sendPlay()
        }

        private fun lastQueuedVideoTs(): Long = queue.lastOrNull { it.video }?.ts ?: lastReleased ?: Long.MIN_VALUE

        private fun cutAtLastKey(): Long? {
            var k = queue.size - 1
            while (k >= 0 && !queue[k].key) k--
            if (k < 0) return null
            val ts = queue[k].ts
            while (queue.size > k) queueBytes -= queue.removeAt(queue.size - 1).data.size
            lastQueuedTs = lastQueuedVideoTs()
            return ts
        }

        /** A speed/audio change: a new feed (`cmd:0`, resume can't change the rate) from the next keyframe ahead. */
        private fun refeed() {
            if (gate != null || (feedFor() == feed && restartAt == null)) return
            val lead = lastReleased?.let { it + if (feedFor() == 1) 1500 else 300 } ?: 0
            val k = queue.indexOfFirst { it.key && it.ts >= lead }
            val resume: Long
            if (k >= 0) {
                resume = queue[k].ts
                while (queue.size > k) queueBytes -= queue.removeAt(queue.size - 1).data.size
                lastQueuedTs = lastQueuedVideoTs()
            } else if (restartAt != null) resume = restartAt!!
            else if (lastQueuedTs > Long.MIN_VALUE) resume = lastQueuedTs + 1
            else return
            startFeed(resume)
        }

        private fun enqueue(i: Item) { queue += i; queueBytes += i.data.size }

        private fun setQueue(items: ArrayList<Item>) { queue = items; queueBytes = items.sumOf { it.data.size.toLong() } }

        private fun throttle() {
            val r = restartAt
            if (r != null) {
                if (ahead() < lowMs()) startFeed(r)
                return
            }
            if (feed == 0 || gate != null || deferredFeed != null || playDueAt != 0L) return
            val now = System.currentTimeMillis()
            if (!feedPaused) {
                // Far ahead in time, or (fast speeds of 4K footage: minutes ahead) in memory, or paused with a few
                // seconds queued: pause the HomeBase's feed where it is (nothing is cut; late frames are kept).
                val a = ahead()
                if (a > highMs() || (a > lowMs() && queueBytes > QUEUE_MAX_BYTES) || (paused && a >= USER_PAUSE_AHEAD_MS)) pauseFeed()
            } else if (!paused && ahead() < lowMs() && now - lastStopAt >= STOP_GAP_MS) {
                resumeFeed()
            }
        }

        private fun onData(f: P2PFrame) {
            if (trace && gate != null && f.channel == PLAYBACK_CHANNEL) {
                val g = gate!!
                val dt = System.currentTimeMillis() - g.at
                if (!traceAny) { traceAny = true; log("$tag trace: first datagram +$dt ms (cmd ${f.commandId}, ${f.raw.size} B)") }
                if (f.commandId == Cmd.VIDEO_FRAME && f.raw.size >= 22) {
                    val ts = f.raw.uleN(14, 6)
                    if (!traceVideo) { traceVideo = true; log("$tag trace: first video piece +$dt ms, ts ${ts - g.from} ms vs request") }
                }
            }
            if (f.channel != PLAYBACK_CHANNEL || stopped) return
            // An answer to the feed asked for: video near where it starts (what's still in flight from the feed it
            // replaced is footage from somewhere else, and must not count; a seek waiting its turn doesn't move it).
            if (!gotAny && f.commandId == Cmd.VIDEO_FRAME && f.raw.size >= 22) {
                val vts = f.raw.uleN(14, 6)
                if (vts >= feedFrom - 10_000 && vts <= feedFrom + NEAR_MS) gotAny = true
            }
            if (f.commandId != Cmd.VIDEO_FRAME && f.commandId != Cmd.AUDIO_FRAME) return
            synchronized(lock) {
                if (restartAt != null || feed == 0 || deferredFeed != null) return
                if (resumeSentAt != 0L && f.commandId == Cmd.VIDEO_FRAME) {
                    log("$tag resumed: first frame ${System.currentTimeMillis() - resumeSentAt} ms after cmd:2")
                    resumeSentAt = 0L
                }
                val raw = f.raw
                if (f.commandId == Cmd.VIDEO_FRAME) {
                    if (raw.size < 22) return
                    val ts = raw.uleN(14, 6)
                    val u = assembler.push(raw) { p ->
                        val end = 22 + VideoHeader.payloadLength(p)
                        if (p.size >= end && end > 22) p.copyOfRange(22, end) else null
                    }
                    if (u != null) {
                        val g = gate
                        var accept = true
                        if (g != null) {
                            // Frames of the feed this one replaced can still be in flight.
                            if (!u.keyframe || ts < g.from) { accept = false; if (trace && traceRejected++ < 3) log("$tag trace: rejected +${System.currentTimeMillis() - g.at} ms key=${u.keyframe} ts ${ts - g.from} ms vs request, ${u.data.size} B") }
                            else if (g.seek && ts > g.from + 15_000 && System.currentTimeMillis() - g.at < 600) accept = false
                            // Far past the time asked for: footage still coming from an earlier request, never the answer
                            // (the app asks only for times it knows are recorded; gaps are skipped before asking).
                            else if (ts > g.from + NEAR_MS) accept = false
                            else {
                                if (g.seek) log("$tag seek landed: ${System.currentTimeMillis() - g.at} ms, first keyframe ${(ts - g.from) / 1000} s after the time asked for")
                                gate = null
                                if (firstMs == null) firstMs = System.currentTimeMillis() - t0
                                if (feedFor() != feed) tick.execute { synchronized(lock) { refeed() } }
                            }
                        }
                        if (accept && needKey) {
                            // After lost datagrams the frames until the next keyframe can't be decoded properly.
                            if (u.keyframe) needKey = false else accept = false
                        }
                        if (accept) {
                            if (ts <= lastQueuedTs) dropAudio = true // a duplicate from an old feed
                            else {
                                dropAudio = false
                                lastFrameAt = System.currentTimeMillis()
                                lastQueuedTs = ts; lastVideoTs = ts
                                statVideo++
                                if (u.keyframe) {
                                    val c = AnnexB.sniffCodec(u.data) ?: lastCodec
                                    lastCodec = c
                                    enqueue(Item(ts, true, true, u.data, c, u.width, u.height))
                                } else enqueue(Item(ts, true, false, u.data, lastCodec, u.width, u.height))
                            }
                        }
                    }
                } else {
                    val lv = lastVideoTs
                    if (gate != null || dropAudio || lv == null || raw.size <= 16 || raw[5] != 0.toByte()) return // AAC-LC only
                    statAudio++
                    enqueue(Item(lv, false, false, raw.copyOfRange(16, raw.size)))
                }
                throttle()
            }
        }

        private fun remember(it: Item) {
            history += it
            historyBytes += it.data.size
            while (history.isNotEmpty() && (history[0].ts < it.ts - HISTORY_MS || historyBytes > HISTORY_BYTES)) historyBytes -= history.removeAt(0).data.size
        }

        private val out = ArrayList<Item>() // tick thread only

        private fun onTick() {
            if (stopped) return
            out.clear()
            var end: Throwable? = null
            var ended = false
            try { synchronized(emitLock) {
                synchronized(lock) {
                    val now = System.currentTimeMillis()
                    var released = 0
                    while (queue.isNotEmpty() && (!paused || stepOne)) {
                        val it = queue[0]
                        val lr = lastReleased
                        if (!anchored || lr == null || it.ts - lr > gapMs() || it.ts < lr - 1000) { anchorWall = now; anchorTs = it.ts; anchored = true }
                        val due = anchorWall + ((it.ts - anchorTs) / speed.toDouble()).toLong()
                        if (due > now && !stepOne) break
                        if (now - due > 1000) { anchorWall = now; anchorTs = it.ts } // starved: don't burst to catch up
                        queue.removeAt(0)
                        queueBytes -= it.data.size
                        released++
                        remember(it)
                        lastReleased = it.ts
                        if (shouldEmit(it)) out += it
                        if (stepOne && it.video) { stepOne = false; anchored = false }
                    }
                    throttle()
                    if (resumeSentAt != 0L && feed != 0 && !feedPaused && gate == null && now - resumeSentAt > RESUME_WATCH_MS) {
                        // The HomeBase didn't pick the paused feed up again (dropped it meanwhile?): a new one, from
                        // the first keyframe after what's queued.
                        log("$tag nothing ${now - resumeSentAt} ms after resuming: restarting the feed after the footage queued")
                        resumeSentAt = 0L
                        if (lastQueuedTs > Long.MIN_VALUE) startFeed(lastQueuedTs + 1)
                    }
                    if (playDueAt != 0L && now >= playDueAt) sendPlay()
                    deferredFeed?.let { f -> if (now - lastFeedAt >= MIN_FEED_GAP_MS) { deferredFeed = null; startFeed(f, seek = true) } }
                    if (feed != 0 && gate != null && playDueAt == 0L && !gotAny && !reasked && now - lastFeedAt > REASK_MS) {
                        // Still nothing: end here, and the player reopens it on a fresh connection, at the latest place
                        // asked for (a backstop for a session that went away, e.g. with the old network; a slow start
                        // is far shorter).
                        reasked = true
                        log("$tag nothing from the HomeBase ${now - lastFeedAt} ms after asking: stuck on this connection")
                        end = IllegalStateException(STUCK); ended = true
                    }
                    if (feed != 0 && gate != null && now - awaitingSince > NO_FOOTAGE_MS) {
                        end = IllegalStateException("the HomeBase sent no footage for that time"); ended = true
                    } else if (feed != 0 && gate == null && !paused && queue.isEmpty() && now - lastFrameAt > IDLE_END_MS) {
                        ended = true
                    }
                }
                for (it in out) {
                    if (it.video) sink.onVideo(it.codec, it.key, it.ts, it.width, it.height, it.data)
                    else sink.onAudio(it.ts, it.data, AudioCodec.AAC_LC)
                }
            } } catch (e: Throwable) {
                log("$tag tick failed: $e")
            }
            if (ended) stop(end, notify = true)
        }

        /** Under lock: whether a released item goes to the sink. */
        private fun shouldEmit(it: Item): Boolean {
            if (it.video) {
                if (it.key) configured = true
                else if (!configured) return false // nothing decodable before the first keyframe
                return true
            }
            return speed == 1 // no audio off 1×
        }

        fun seek(t: Long, hold: Boolean) {
            if (stopped || t >= System.currentTimeMillis()) return
            synchronized(emitLock) { seekLocked(t, hold) }
        }

        private fun seekLocked(t: Long, hold: Boolean) {
            var flush = false
            synchronized(lock) {
                flush = true
                configured = false
                paused = hold || userPaused
                stepOne = true
                anchored = false
                val all = ArrayList<Item>(history.size + queue.size).apply { addAll(history); addAll(queue) }
                var k = -1
                for (i in all.indices.reversed()) if (all[i].key && all[i].ts <= t) { k = i; break }
                val hit = if (k >= 0 && all[k].ts >= t - 6_000 && lastQueuedTs >= t && gate == null) null else cachedAt(t)
                if (hit != null) {
                    val (seg, sk) = hit
                    log("$tag seek ${java.time.Instant.ofEpochMilli(t)}: from cache (keyframe ${t - seg.items[sk].ts} ms before, ${seg.items.last().ts - t} ms cached ahead)")
                    segments.remove(seg)
                    keep(all)
                    halt()
                    gate = null
                    // A scrub's feed still waiting its turn (or its play waiting out the stop gap) is for a place we're
                    // no longer going to: left armed, it would jump the picture there later, or send a play unread.
                    deferredFeed = null
                    playDueAt = 0L
                    history = ArrayList(seg.items.subList(0, sk))
                    historyBytes = history.sumOf { it.data.size.toLong() }
                    setQueue(ArrayList(seg.items.subList(sk, seg.items.size)))
                    lastReleased = null
                    // Continue from the HomeBase at the cached footage's last keyframe (seamless): throttle() starts
                    // that feed as soon as what's queued runs below the low-water mark, which is right away.
                    val resume = cutAtLastKey()
                    lastVideoTs = queue.lastOrNull { it.video }?.ts
                    if (resume != null) restartAt = resume
                    throttle()
                } else if (k >= 0 && all[k].ts >= t - 6_000 && lastQueuedTs >= t && gate == null) {
                    log("$tag seek ${java.time.Instant.ofEpochMilli(t)}: from buffer (keyframe ${t - all[k].ts} ms before)")
                    history = ArrayList(all.subList(0, k))
                    historyBytes = history.sumOf { it.data.size.toLong() }
                    setQueue(ArrayList(all.subList(k, all.size)))
                    lastReleased = null
                    throttle()
                } else if (gate?.let { it.seek && feedGoesTo(it.from, t) } == true) {
                    // The play under way (or waiting its turn) is already for this place, e.g. the open a hold-seek
                    // follows at once: its answer is this seek's. Asking again would wait out MIN_FEED_GAP_MS, drop
                    // that answer meanwhile and play twice (~1.8 s later).
                    log("$tag seek ${java.time.Instant.ofEpochMilli(t)}: the play under way is for there")
                } else {
                    log("$tag seek ${java.time.Instant.ofEpochMilli(t)}: refeed from the HomeBase")
                    keep(all)
                    setQueue(ArrayList()); history = ArrayList(); historyBytes = 0
                    lastReleased = null; lastQueuedTs = Long.MIN_VALUE; lastVideoTs = null
                    startFeed((Math.floorDiv(t, 1000L) - PRE_ROLL_S) * 1000, seek = true)
                }
            }
            if (flush) try { sink.onFlush() } catch (_: Exception) {}
        }

        /** Under lock: remember footage a seek is leaving (from its first keyframe, at most [SEGMENT_BYTES]). */
        private fun keep(all: List<Item>) {
            var from = all.indexOfFirst { it.video && it.key }
            if (from < 0) return
            var bytes = 0L
            for (i in from until all.size) bytes += all[i].data.size
            // Too big: keep the latest part, starting at a keyframe.
            while (bytes > SEGMENT_BYTES) {
                val next = (from + 1 until all.size).firstOrNull { all[it].video && all[it].key } ?: return
                for (i in from until next) bytes -= all[i].data.size
                from = next
            }
            val items = all.subList(from, all.size).toList()
            if (items.last().ts - items.first().ts < 3_000) return
            segments.removeAll { s -> s.items.first().ts <= items.last().ts && s.items.last().ts >= items.first().ts } // overlaps
            segments += Segment(items, bytes)
            while (segments.size > CACHE_SEGMENTS || segments.sumOf { it.bytes } > CACHE_BYTES) segments.removeAt(0)
        }

        /** Under lock: a kept segment with a keyframe at most 6 s before `t` and footage at least 3 s past it. */
        private fun cachedAt(t: Long): Pair<Segment, Int>? {
            for (seg in segments.asReversed()) {
                if (seg.items.last().ts < t + 3_000 || seg.items.first().ts > t) continue
                var k = -1
                for (i in seg.items.indices.reversed()) if (seg.items[i].key && seg.items[i].ts <= t) { k = i; break }
                // Needs a later keyframe too: playback continues from the HomeBase at the last one.
                if (k >= 0 && seg.items[k].ts >= t - 6_000 && (k + 1 until seg.items.size).any { seg.items[it].key }) return seg to k
            }
            return null
        }

        fun setSpeed(v: Int) = synchronized(lock) {
            if (!stopped && v in SPEEDS && v != speed) { speed = v; anchored = false; refeed() }
        }

        fun setAudio(on: Boolean) = synchronized(lock) { if (!stopped) { wantAudio = on; refeed() } }
        fun pause() = synchronized(lock) { paused = true; userPaused = true }
        fun resume() = synchronized(lock) { if (!stopped) { userPaused = false; paused = false; anchored = false } }

        fun stop(error: Throwable?, notify: Boolean) {
            if (!stoppedFlag.compareAndSet(false, true)) return
            tick.shutdown()
            session.frameListeners -= listener
            session.closeListeners -= closeListener
            session.videoGapListeners -= gapListener
            active.remove(stationSn, this)
            synchronized(lock) {
                halt()
                // Let go of the footage now (the handle may outlive us).
                setQueue(ArrayList()); history = ArrayList(); historyBytes = 0; segments.clear()
            }
            log("$tag stopped after ${(System.currentTimeMillis() - t0) / 1000} s: first frame $firstMs ms, $statVideo video, $statAudio audio, $statDropped dropped, $statFeeds feeds, $statPauses pauses / $statResumes resumes${error?.let { ", ${it.message}" } ?: ""}")
            if (notify) try { sink.onEnd(error) } catch (_: Exception) {}
        }
    }
}
