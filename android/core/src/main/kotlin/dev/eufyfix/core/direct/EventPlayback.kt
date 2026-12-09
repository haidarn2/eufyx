package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.HomeTime
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.StreamHandle
import dev.eufyfix.core.api.VideoCodec
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * One event recording downloaded from the HomeBase and delivered as frames with their recorded epoch-ms stamps, as
 * fast as they arrive (the app paces them). Port of the SDK's `receiveRecording`/`decodeRecording` (index.js
 * 21042–21225) driven like lib/playback.mjs: the row's own `storage_path` (a HomeBase 3 with an expansion drive keeps
 * recordings under /zx/hdd_data1/…), and the HomeBase 3 station description `{sealed:false, finishChannel:255,
 * chunkBytes:400_000, missingCode:-111}`.
 *
 * Wire: CMD_DOWNLOAD_VIDEO (1024) as a level-1 string pair `(path, account id)` on the camera's channel. Frames come
 * back as 1300/1301 on that channel with data type 3 (clear Annex-B / ADTS after the usual headers); 1304 (on the
 * channel or 255) ends it; a 1024 answer with code −111 means the station holds no such file.
 *
 * Measured on a HomeBase 3 (2026-12-06): the first frame comes 0.33–0.45 s after asking, a 20 s clip is across in
 * 0.2–1.1 s, and the finish frame follows the last media frame by exactly 2.0 s. The row's `frame_num` is the number
 * of video frames (298 of 298, 170 of 171 seen), so a transfer is taken as complete once nearly that many have come
 * and it has gone quiet, without waiting those 2 s. CMD_DOWNLOAD_CANCEL (1051) stops a transfer within ~40 ms.
 */
internal object EventPlayback {
    private const val CHUNK = 400_000
    private const val MISSING = -111
    private const val FIRST_FRAME_WAIT_MS = 20_000L
    private const val IDLE_END_MS = 15_000L
    /** After backing out: the transfer is cancelled, and the queue held until it has gone quiet this long (at most
     *  [CANCEL_MAX_MS]), or the next clip on this channel would get the rest of this one. */
    private const val CANCEL_QUIET_MS = 150L
    private const val CANCEL_MAX_MS = 1_500L
    /** Backed out before the first frame: the station may still be opening the file; watch this long for frames. */
    private const val CANCEL_UNSTARTED_MS = 700L
    /** All (but at most this many) of the row's frames have come and nothing for [EARLY_QUIET_MS]: complete. */
    private const val EARLY_SLACK_FRAMES = 2
    private const val EARLY_QUIET_LAN_MS = 200L
    private const val EARLY_QUIET_REMOTE_MS = 600L
    /** The finish frame of a transfer ended early still comes, 2.0 s after its last media frame. */
    private const val LATE_FINISH_MS = 2_600L

    /**
     * Finish frames still on their way from transfers that were ended early, per session (as the time until which
     * one is expected): the next transfer on that session must not take one for its own end.
     */
    private val lateFinishes = java.util.WeakHashMap<P2PSession, java.util.ArrayDeque<Long>>()

    private val lastEarlyEnd = java.util.WeakHashMap<P2PSession, Long>()

    private fun expectLateFinish(session: P2PSession, until: Long) = synchronized(lateFinishes) {
        lateFinishes.getOrPut(session) { java.util.ArrayDeque() }.addLast(until)
        lastEarlyEnd[session] = System.currentTimeMillis()
    }

    /** A transfer on this session was ended early in the last few seconds (its finish frame may be late). */
    private fun endedEarlyLately(session: P2PSession): Boolean = synchronized(lateFinishes) {
        (lastEarlyEnd[session] ?: 0L) > System.currentTimeMillis() - 6_000
    }

    /** True when this finish frame belongs to an earlier transfer (and is thereby accounted for). */
    private fun isLateFinish(session: P2PSession): Boolean = synchronized(lateFinishes) {
        val q = lateFinishes[session] ?: return false
        val now = System.currentTimeMillis()
        while (q.isNotEmpty() && q.peekFirst() < now) q.removeFirst()
        if (q.isEmpty()) false else { q.removeFirst(); true }
    }

    fun open(b: DirectBackend, scope: CoroutineScope, sn: String, eventId: String, sink: MediaSink, log: (String) -> Unit): StreamHandle {
        val h = object : StreamHandle {
            @Volatile var closed = false
            override fun close() { closed = true }
        }
        scope.launch {
            try {
                require(Regex("^\\d{10,16}$").matches(eventId)) { "bad recording id" }
                val row = b.db.recordRow(sn, eventId) ?: throw NoSuchElementException("recording $eventId not found")
                val path = row["storage_path"].str
                if (row["device_sn"].str != sn || path == null || !StationDb.PATH_RE.matches(path)) throw NoSuchElementException("recording $eventId not found")
                val channel = b.cameraChannel(sn)
                val stationSn = b.info(sn).stationSn
                b.db.queued(stationSn) {
                    if (h.closed) return@queued // backed out while waiting in the queue: don't ask for it at all
                    val session = b.controlSession(sn)
                    download(session, channel, path, row["frame_num"].int ?: 0, sink, { h.closed }, log)
                }
            } catch (e: Throwable) {
                if (!h.closed) try { sink.onEnd(e) } catch (_: Exception) {}
            }
        }
        return h
    }

    /** Rounds of a recording under way: the next one this long after the last ended (a round itself follows the
     *  file while it keeps growing, and ends ~2 s after the writes pause). */
    private const val FOLLOW_EVERY_MS = 1_000L
    /** A round of a file still empty (asked in its first second) sends nothing and never finishes: given up after this. */
    private const val FOLLOW_FIRST_FRAME_MS = 2_500L
    /** No new frames for this long: the recording has ended. */
    private const val FOLLOW_QUIET_MS = 8_000L
    private const val FOLLOW_MAX_MS = 15 * 60_000L

    /**
     * A recording still being written (a notification's event, before the station lists it), from its start, then
     * following it until it ends.
     *
     * Measured on a HomeBase 3 (2026-12-08): the station lists an event only once it has finished, but its file exists
     * from the first second, and CMD_DOWNLOAD_VIDEO of it sends what has been written so far (from the start, the
     * first frame ~0.3 s after asking) and then its finish frame. Asked in the file's first second it is still empty:
     * accepted, but nothing is sent and no finish frame comes. So each round downloads the file again and passes on
     * only frames newer than the last one passed on (the stamps are the recording's own, the same in every round, and
     * the frames after it continue the same stream for the decoder).
     *
     * The file is `path` (from the push, or the station's own 2037 event notice), else found by asking for the file of
     * each second from `atSec` + 2 back to `atSec` − 45, newest first: the folder is the camera's
     * (`<drive>/CameraNN/yyyyMM/<start>/<start>.zxvideo`, NN = channel), and −111 answers a missing one in ~15 ms.
     */
    fun openUnderWay(b: DirectBackend, scope: CoroutineScope, sn: String, path0: String?, atSec: Long, sink: MediaSink, log: (String) -> Unit): StreamHandle {
        val h = object : StreamHandle {
            @Volatile var closed = false
            override fun close() { closed = true }
        }
        scope.launch {
            try {
                val channel = b.cameraChannel(sn)
                val stationSn = b.info(sn).stationSn
                val path = path0?.takeIf { StationDb.PATH_RE.matches(it) && cameraFolder(it) == channel }
                    ?: findUnderWay(b, sn, channel, atSec, { h.closed }, log)
                    ?: throw NoSuchElementException("no recording under way")
                if (h.closed) return@launch
                log("[event] following ${path.substringAfterLast('/')}")
                var lastTs = Long.MIN_VALUE
                var lastNewAt = System.currentTimeMillis()
                val t0 = lastNewAt
                var rounds = 0
                var lastError: Throwable? = null
                while (!h.closed) {
                    rounds++
                    var passed = false
                    var newFrames = 0
                    var any = false
                    // (Set when this round's turn on the station comes: the wait in its queue isn't the file's silence.)
                    var roundStart = 0L
                    val roundSink = object : MediaSink {
                        override fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
                            any = true
                            if (timestampMs <= lastTs) return
                            passed = true
                            lastTs = timestampMs
                            newFrames++
                            sink.onVideo(codec, keyframe, timestampMs, width, height, data)
                        }
                        override fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec) { if (passed) sink.onAudio(timestampMs, data, codec) }
                        override fun onEnd(error: Throwable?) { lastError = error }
                    }
                    lastError = null
                    b.db.queued(stationSn) {
                        if (h.closed) return@queued
                        val session = b.controlSession(sn)
                        roundStart = System.currentTimeMillis()
                        // An empty file (or one the station is slow to open) is let go after a while and asked again.
                        download(session, channel, path, 0, roundSink, { h.closed || (!any && System.currentTimeMillis() - roundStart > FOLLOW_FIRST_FRAME_MS) }, log)
                    }
                    if (h.closed) return@launch
                    val now = System.currentTimeMillis()
                    if (newFrames > 0) lastNewAt = now
                    lastError?.let { if (it is NoSuchElementException) throw it }
                    if (now - lastNewAt >= FOLLOW_QUIET_MS || now - t0 > FOLLOW_MAX_MS) break
                    delay(FOLLOW_EVERY_MS)
                }
                log("[event] ${path.substringAfterLast('/')} followed in $rounds rounds over ${System.currentTimeMillis() - t0} ms")
                if (!h.closed) sink.onEnd(if (lastTs == Long.MIN_VALUE) (lastError ?: IllegalStateException("the station sent nothing")) else null)
            } catch (e: Throwable) {
                if (!h.closed) try { sink.onEnd(e) } catch (_: Exception) {}
            }
        }
        return h
    }

    /** The NN of a path's `CameraNN` folder. */
    private fun cameraFolder(path: String): Int? = Regex("/Camera(\\d+)/").find(path)?.groupValues?.get(1)?.toIntOrNull()

    /** See [openUnderWay]: the newest file that exists among the seconds around `atSec`, or null. */
    private suspend fun findUnderWay(b: DirectBackend, sn: String, channel: Int, atSec: Long, closed: () -> Boolean, log: (String) -> Unit): String? {
        val zone = HomeTime.zone
        val day = java.time.Instant.ofEpochSecond(atSec).atZone(zone).toLocalDate()
        // The drive: from a row of this camera (else any camera of the station) on that day or the one before.
        val rows = b.db.stationDay(sn, day.format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)).first +
            b.db.stationDay(sn, day.minusDays(1).format(java.time.format.DateTimeFormatter.BASIC_ISO_DATE)).first
        val paths = rows.mapNotNull { r -> r["storage_path"].str?.takeIf { StationDb.PATH_RE.matches(it) }?.let { it to (r["device_sn"].str == sn) } }
        val sample = paths.firstOrNull { it.second }?.first ?: paths.firstOrNull()?.first ?: return null
        val drive = sample.substringBefore("/Camera")
        val folder = "$drive/Camera%02d".format(channel)
        // (The day reads above take the station queue themselves; the sweep takes it as one block.)
        return b.db.queued(b.info(sn).stationSn) { if (closed()) null else sweep(b, sn, channel, folder, atSec, log) }
    }

    private suspend fun sweep(b: DirectBackend, sn: String, channel: Int, folder: String, atSec: Long, log: (String) -> Unit): String? {
        val zone = HomeTime.zone
        val session = b.controlSession(sn)
        val answer = java.util.concurrent.atomic.AtomicReference<CompletableDeferred<Int>?>(null)
        val l: (P2PFrame) -> Unit = { f -> if (f.commandId == Cmd.DOWNLOAD_VIDEO && f.channel == channel && f.dataType == 0 && f.data.size >= 4) answer.get()?.complete(f.data.i32le(0)) }
        val stamp = java.time.format.DateTimeFormatter.ofPattern("yyyyMMddHHmmss")
        val t0 = System.currentTimeMillis()
        session.frameListeners += l
        try {
            for (sec in (atSec + 2) downTo (atSec - 45)) {
                val at = java.time.Instant.ofEpochSecond(sec).atZone(zone)
                val s = at.format(stamp)
                val p = "$folder/${s.take(6)}/$s/$s.zxvideo"
                val d = CompletableDeferred<Int>()
                answer.set(d)
                session.sendStringPair(Cmd.DOWNLOAD_VIDEO, p, session.adminUserId, channel)
                val code = kotlinx.coroutines.withTimeoutOrNull(1_500) { d.await() }
                if (code == MISSING) continue
                // Found (0), or no answer (the station busy with it): either way stop the transfer it may have begun.
                val received = java.util.concurrent.atomic.AtomicBoolean(false)
                cancel(session, channel, received, java.util.concurrent.atomic.AtomicLong(System.currentTimeMillis()))
                if (code == 0) { log("[event] under way: ${s} found in ${System.currentTimeMillis() - t0} ms"); return p }
                log("[event] ${s}: ${code ?: "no answer"}")
                return null
            }
        } finally {
            session.frameListeners -= l
        }
        log("[event] nothing under way around ${java.time.Instant.ofEpochSecond(atSec).atZone(zone).format(stamp)}")
        return null
    }

    private suspend fun download(session: P2PSession, channel: Int, path: String, frameNum: Int, sink: MediaSink, closed: () -> Boolean, log: (String) -> Unit) {
        val t0 = System.currentTimeMillis()
        val done = CompletableDeferred<Throwable?>()
        val assembler = AccessUnitAssembler(CHUNK)
        val receivedFlag = java.util.concurrent.atomic.AtomicBoolean(false)
        val lastFrame = java.util.concurrent.atomic.AtomicLong(t0)
        var codec = VideoCodec.H264
        var params: AnnexB.ParamSets? = null
        var lastTs = 0L
        val unitCount = java.util.concurrent.atomic.AtomicInteger(0)
        var audio = 0
        var endedBy = "finish frame"
        val doubtfulFinishAt = java.util.concurrent.atomic.AtomicLong(0)
        val l: (P2PFrame) -> Unit = l@{ f ->
            if (done.isCompleted) return@l
            when (f.commandId) {
                Cmd.DOWNLOAD_VIDEO -> if (f.channel == channel && f.dataType == 0 && !receivedFlag.get() && f.data.size >= 4 && f.data.i32le(0) == MISSING)
                    done.complete(NoSuchElementException("the station holds no recording at that path"))
                Cmd.DOWNLOAD_FINISH -> if (f.channel == channel || f.channel == 255) {
                    // An earlier transfer's finish frame (expected, or overdue while this one is clearly not whole yet)
                    // isn't this one's end; in the doubtful case the quiet check below ends it a second later.
                    val short = frameNum > EARLY_SLACK_FRAMES && unitCount.get() < frameNum - EARLY_SLACK_FRAMES
                    if (isLateFinish(session)) Unit
                    else if (short && endedEarlyLately(session)) doubtfulFinishAt.set(System.currentTimeMillis())
                    else done.complete(null)
                }
                Cmd.VIDEO_FRAME, Cmd.AUDIO_FRAME -> {
                    if (f.channel != channel || f.dataType != P2PWire.DT_BINARY) return@l
                    receivedFlag.set(true)
                    lastFrame.set(System.currentTimeMillis())
                    if (closed()) return@l
                    val raw = f.raw
                    if (f.commandId == Cmd.VIDEO_FRAME) {
                        val u = assembler.push(raw) { p ->
                            val end = 22 + VideoHeader.payloadLength(p)
                            if (p.size >= end && end > 22) p.copyOfRange(22, end) else null
                        } ?: return@l
                        var data = u.data
                        if (u.keyframe) {
                            AnnexB.sniffCodec(data)?.let { codec = it }
                            val found = AnnexB.paramSets(data)
                            if (found != null) params = found else params?.let { data = AnnexB.prefix(it, data) }
                        } else if (params == null) return@l
                        lastTs = u.stamp48
                        unitCount.incrementAndGet()
                        sink.onVideo(codec, u.keyframe, u.stamp48, u.width, u.height, data)
                    } else if (raw.size > Audio.HEADER && raw[5] == 0.toByte() && lastTs > 0) {
                        audio++
                        sink.onAudio(lastTs, raw.copyOfRange(Audio.HEADER, raw.size), AudioCodec.AAC_LC)
                    }
                }
            }
        }
        session.frameListeners += l
        try {
            session.sendStringPair(Cmd.DOWNLOAD_VIDEO, path, session.adminUserId, channel)
            val earlyQuiet = if (session.path == "LAN") EARLY_QUIET_LAN_MS else EARLY_QUIET_REMOTE_MS
            while (!done.isCompleted) {
                delay(40)
                // Closed (backed out, another clip): cancel the transfer and let it go quiet (see CANCEL_*).
                if (closed()) {
                    if (!done.isCompleted && session.isConnected) cancel(session, channel, receivedFlag, lastFrame)
                    endedBy = "cancelled"
                    done.complete(null)
                    break
                }
                val now = System.currentTimeMillis()
                val received = receivedFlag.get()
                val lastFrameAt = lastFrame.get()
                // A finish frame that was taken for an earlier transfer's, and nothing since: it was this one's.
                val doubt = doubtfulFinishAt.get()
                if (doubt != 0L && now - maxOf(doubt, lastFrameAt) >= 1_000) { done.complete(null); break }
                // Every frame the row counts is here and the station has gone quiet: don't wait for its finish frame.
                if (received && frameNum > EARLY_SLACK_FRAMES && unitCount.get() >= frameNum - EARLY_SLACK_FRAMES && now - lastFrameAt >= earlyQuiet) {
                    expectLateFinish(session, lastFrameAt + LATE_FINISH_MS)
                    endedBy = "frame count"
                    done.complete(null)
                    break
                }
                if (!received && now - t0 > FIRST_FRAME_WAIT_MS) done.complete(IllegalStateException("the station sent nothing within ${FIRST_FRAME_WAIT_MS} ms"))
                else if (received && now - lastFrameAt > IDLE_END_MS) done.complete(IllegalStateException("the recording transfer went quiet before its finish frame"))
                if (!session.isConnected) done.complete(IllegalStateException("P2P session lost"))
            }
            val err = done.await()
            log("[event] ${path.substringAfterLast('/')}: ${unitCount.get()} video (the row says $frameNum), $audio audio in ${System.currentTimeMillis() - t0} ms, ended by $endedBy${err?.let { ", ${it.message}" } ?: ""}")
            if (!closed()) sink.onEnd(err)
        } finally {
            session.frameListeners -= l
        }
    }

    /**
     * Stop the transfer under way: CMD_DOWNLOAD_CANCEL as an int + account id on the camera's channel (the eufy
     * app's `stop_download_event_stream`). Media stops ~40 ms later and no finish frame follows. Returns once the
     * channel has been quiet for [CANCEL_QUIET_MS]. Asked before the first frame, the station may still be opening
     * the file: if frames start after all, it is cancelled once more.
     */
    private suspend fun cancel(session: P2PSession, channel: Int, received: java.util.concurrent.atomic.AtomicBoolean, lastFrame: java.util.concurrent.atomic.AtomicLong) {
        fun send() = session.sendIntString(Cmd.DOWNLOAD_CANCEL, channel, 0, session.adminUserId, channel)
        val startedBefore = received.get()
        send()
        var sentAt = System.currentTimeMillis()
        val since = sentAt
        var again = false
        while (session.isConnected) {
            delay(25)
            val now = System.currentTimeMillis()
            if (now - since > CANCEL_MAX_MS) break
            if (!received.get()) {
                // Nothing has come at all: after a while, take it that nothing will.
                if (now - since >= (if (startedBefore) CANCEL_QUIET_MS else CANCEL_UNSTARTED_MS)) break
                continue
            }
            val last = lastFrame.get()
            if (last > sentAt + 100 && !again) { again = true; send(); sentAt = now; continue } // still coming: once more
            if (now - maxOf(last, sentAt) >= CANCEL_QUIET_MS) break
        }
    }
}
