package dev.eufyfix.core.direct

import dev.eufyfix.core.api.AudioCodec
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
 */
internal object EventPlayback {
    private const val CHUNK = 400_000
    private const val MISSING = -111
    private const val FIRST_FRAME_WAIT_MS = 20_000L
    private const val IDLE_END_MS = 15_000L
    /** After backing out mid-transfer: the station carries on sending (there's no known cancel), so hold the queue
     *  until it finishes or goes quiet, or the next clip on this channel would get the rest of this one. */
    private const val DRAIN_QUIET_MS = 1_500L
    private const val DRAIN_MAX_MS = 8_000L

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
                    download(session, channel, path, sink, { h.closed }, log)
                }
            } catch (e: Throwable) {
                if (!h.closed) try { sink.onEnd(e) } catch (_: Exception) {}
            }
        }
        return h
    }

    private suspend fun download(session: P2PSession, channel: Int, path: String, sink: MediaSink, closed: () -> Boolean, log: (String) -> Unit) {
        val t0 = System.currentTimeMillis()
        val done = CompletableDeferred<Throwable?>()
        val assembler = AccessUnitAssembler(CHUNK)
        val receivedFlag = java.util.concurrent.atomic.AtomicBoolean(false)
        val lastFrame = java.util.concurrent.atomic.AtomicLong(t0)
        var codec = VideoCodec.H264
        var params: AnnexB.ParamSets? = null
        var lastTs = 0L
        var units = 0
        var audio = 0
        val l: (P2PFrame) -> Unit = l@{ f ->
            if (done.isCompleted) return@l
            when (f.commandId) {
                Cmd.DOWNLOAD_VIDEO -> if (f.channel == channel && f.dataType == 0 && !receivedFlag.get() && f.data.size >= 4 && f.data.i32le(0) == MISSING)
                    done.complete(NoSuchElementException("the station holds no recording at that path"))
                Cmd.DOWNLOAD_FINISH -> if (f.channel == channel || f.channel == 255) done.complete(null)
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
                        units++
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
            while (!done.isCompleted) {
                delay(250)
                // Closed (backed out, another clip): let the rest of this transfer run out first (see DRAIN_*).
                if (closed()) {
                    val since = System.currentTimeMillis()
                    while (!done.isCompleted && receivedFlag.get() && session.isConnected &&
                        System.currentTimeMillis() - lastFrame.get() < DRAIN_QUIET_MS && System.currentTimeMillis() - since < DRAIN_MAX_MS) delay(100)
                    done.complete(null)
                    break
                }
                val now = System.currentTimeMillis()
                val received = receivedFlag.get()
                val lastFrameAt = lastFrame.get()
                if (!received && now - t0 > FIRST_FRAME_WAIT_MS) done.complete(IllegalStateException("the station sent nothing within ${FIRST_FRAME_WAIT_MS} ms"))
                else if (received && now - lastFrameAt > IDLE_END_MS) done.complete(IllegalStateException("the recording transfer went quiet before its finish frame"))
                if (!session.isConnected) done.complete(IllegalStateException("P2P session lost"))
            }
            val err = done.await()
            log("[event] ${path.substringAfterLast('/')}: $units video, $audio audio in ${System.currentTimeMillis() - t0} ms${err?.let { ", ${it.message}" } ?: ""}")
            if (!closed()) sink.onEnd(err)
        } finally {
            session.frameListeners -= l
        }
    }
}
