package dev.eufyfix.app.media

import android.media.MediaCodec
import android.media.MediaFormat
import android.media.MediaMuxer
import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.VideoCodec
import java.io.FileDescriptor
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

/**
 * Writes a stream's frames into an MP4 with [MediaMuxer], as they come (no re-encoding): H.264 / H.265 from the
 * camera's Annex-B access units, and its sound when that's AAC (AAC-LC from ADTS, or eufy's AAC-ELD). G.711 sound is
 * left out (MP4 has no common place for it).
 *
 * A [MediaSink]: give it to a stream (an event download) or let the player copy its frames in (live recording). The
 * file starts at the first keyframe that carries its parameter sets; sound is added when some arrives within the
 * first 1.5 s of video. All muxing runs on its own thread, so the network thread never waits on the disk.
 * [finish] (or the stream's end) closes the file and reports through `onDone` (on that thread).
 *
 * The recording stops by itself when the picture's parameter sets change (a different resolution or codec): an MP4
 * track can't change format midway.
 */
class Mp4Recorder(fd: FileDescriptor, private val onDone: (Result) -> Unit) : MediaSink {
    /** How it went: `ok` = a playable file was written; `durationMs` of video; `error` why not (or why it stopped). */
    data class Result(val ok: Boolean, val durationMs: Long, val frames: Int, val error: String?)

    private val writer = Executors.newSingleThreadExecutor { r -> Thread(r, "mp4-writer").apply { isDaemon = true } }
    private val muxer = MediaMuxer(fd, MediaMuxer.OutputFormat.MUXER_OUTPUT_MPEG_4)
    private val closed = AtomicBoolean(false)
    private val queued = AtomicInteger()

    // ---- writer thread only ----
    private var codec: VideoCodec? = null
    private var csd: List<ByteArray> = emptyList()
    private var width = 0
    private var height = 0
    private var baseMs = Long.MIN_VALUE
    private var offsetMs = 0L
    private var lastVideoMs = -1L
    private var lastVideoUs = -1L
    private var lastAudioUs = -1L
    private var audioCodec: AudioCodec? = null
    private var audioConfig: ByteArray? = null
    private var audioRate = 0
    private var audioChannels = 0
    private var started = false
    private var videoTrack = -1
    private var audioTrack = -1
    private var frames = 0
    private var stopReason: String? = null
    private val early = ArrayList<Pending>()

    private class Pending(val video: Boolean, val keyframe: Boolean, val ms: Long, val data: ByteArray, val audio: AudioCodec?)

    /** Frames the writer hasn't got to yet. */
    val backlog: Int get() = queued.get()

    private fun post(block: () -> Unit) {
        if (closed.get()) return
        if (queued.incrementAndGet() > MAX_BACKLOG) {
            queued.decrementAndGet()
            finish("the phone couldn't keep up writing the file")
            return
        }
        try {
            writer.execute {
                queued.decrementAndGet()
                if (stopReason == null) try { block() } catch (e: Exception) { stopReason = "couldn't write the file: ${e.message}" }
                stopReason?.let { finish(it) } // (closes after this, once)
            }
        } catch (_: java.util.concurrent.RejectedExecutionException) {
            queued.decrementAndGet()
        }
    }

    override fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) =
        post { video(codec, keyframe, timestampMs, width, height, data) }

    override fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec) = post { audio(timestampMs, data, codec) }

    override fun onEnd(error: Throwable?) = finish(error?.message)

    /** Close the file (once); `error`: why it ended early, if it did. */
    fun finish(error: String? = null) {
        if (!closed.compareAndSet(false, true)) return
        try {
            writer.execute { close(error) }
        } catch (_: java.util.concurrent.RejectedExecutionException) {}
        writer.shutdown()
    }

    private fun video(codec: VideoCodec, keyframe: Boolean, ms: Long, w: Int, h: Int, data: ByteArray) {
        if (this.codec == null) {
            if (!keyframe) return
            val c = ParameterSets.csd(codec, data)
            if (c.isEmpty()) return
            this.codec = codec
            csd = c
            width = w
            height = h
            baseMs = ms
        } else if (keyframe) {
            val c = ParameterSets.csd(codec, data)
            if (codec != this.codec || (c.isNotEmpty() && !sameCsd(c))) {
                stopReason = "the picture changed format"
                return
            }
        }
        if (!started) {
            early += Pending(true, keyframe, ms, data, null)
            if (ms - baseMs >= AUDIO_WAIT_MS || early.size > MAX_EARLY) start()
            return
        }
        writeVideo(keyframe, ms, data)
    }

    private fun audio(ms: Long, data: ByteArray, codec: AudioCodec) {
        if (this.codec == null || ms < baseMs - 200) return
        if (codec == AudioCodec.G711A) return
        if (!started) {
            if (audioCodec == null && configureAudio(codec, data)) {
                early += Pending(false, false, ms, data, codec)
                start()
            } else if (audioCodec == codec) early += Pending(false, false, ms, data, codec)
            return
        }
        if (audioTrack >= 0 && codec == audioCodec) writeAudio(ms, data)
    }

    private fun sameCsd(c: List<ByteArray>) = c.size == csd.size && c.indices.all { c[it].contentEquals(csd[it]) }

    /** The AudioSpecificConfig for the track (AAC-LC: from the ADTS header; AAC-ELD: eufy's fixed one). */
    private fun configureAudio(codec: AudioCodec, data: ByteArray): Boolean {
        when (codec) {
            AudioCodec.AAC_LC -> {
                if (data.size < 7 || data[0] != 0xFF.toByte() || (data[1].toInt() and 0xF0) != 0xF0) return false
                val profile = ((data[2].toInt() shr 6) and 3) + 1 // ADTS profile + 1 = audio object type
                val rateIndex = (data[2].toInt() shr 2) and 0xF
                val channels = ((data[2].toInt() and 1) shl 2) or ((data[3].toInt() shr 6) and 3)
                val rate = ADTS_RATES.getOrNull(rateIndex) ?: return false
                if (channels == 0) return false
                audioConfig = byteArrayOf(((profile shl 3) or (rateIndex shr 1)).toByte(), (((rateIndex and 1) shl 7) or (channels shl 3)).toByte())
                audioRate = rate
                audioChannels = channels
            }
            AudioCodec.AAC_ELD -> {
                audioConfig = byteArrayOf(0xF8.toByte(), 0xF0.toByte(), 0x30, 0x00)
                audioRate = 16_000
                audioChannels = 1
            }
            AudioCodec.G711A -> return false
        }
        audioCodec = codec
        return true
    }

    private fun start() {
        val c = codec ?: return
        val vf = MediaFormat.createVideoFormat(c.mime, maxOf(width, 16), maxOf(height, 16))
        csd.forEachIndexed { i, b -> vf.setByteBuffer("csd-$i", ByteBuffer.wrap(b)) }
        videoTrack = muxer.addTrack(vf)
        val asc = audioConfig
        if (asc != null) {
            val af = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, audioRate, audioChannels)
            af.setByteBuffer("csd-0", ByteBuffer.wrap(asc))
            audioTrack = muxer.addTrack(af)
        }
        muxer.start()
        started = true
        for (p in early) {
            if (stopReason != null) break
            if (p.video) writeVideo(p.keyframe, p.ms, p.data) else if (p.audio == audioCodec && audioTrack >= 0) writeAudio(p.ms, p.data)
        }
        early.clear()
    }

    private val info = MediaCodec.BufferInfo()

    private fun writeVideo(keyframe: Boolean, ms: Long, data: ByteArray) {
        // A live stream that was replaced (a stall, a network switch) can restart its clock: carry on from where the
        // file had got to instead of jumping or going back.
        var t = ms - baseMs + offsetMs
        if (lastVideoMs >= 0 && (t <= lastVideoMs || t > lastVideoMs + JUMP_MS)) {
            offsetMs += lastVideoMs + 40 - t
            t = lastVideoMs + 40
        }
        lastVideoMs = t
        val au = sample(data) ?: return
        var us = t * 1000
        if (us <= lastVideoUs) us = lastVideoUs + 1
        lastVideoUs = us
        info.set(0, au.size, us, if (keyframe) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
        muxer.writeSampleData(videoTrack, ByteBuffer.wrap(au), info)
        frames++
    }

    private fun writeAudio(ms: Long, data: ByteArray) {
        val payload = if (audioCodec == AudioCodec.AAC_LC) {
            if (data.size < 7 || data[0] != 0xFF.toByte()) return
            val header = if ((data[1].toInt() and 1) == 1) 7 else 9 // protection_absent
            if (data.size <= header) return
            data.copyOfRange(header, data.size)
        } else data
        var us = (ms - baseMs + offsetMs).coerceAtLeast(0) * 1000
        if (us <= lastAudioUs) us = lastAudioUs + 1
        lastAudioUs = us
        info.set(0, payload.size, us, 0)
        muxer.writeSampleData(audioTrack, ByteBuffer.wrap(payload), info)
    }

    /** The access unit without its parameter sets / delimiters, each NAL behind a 4-byte start code (what MPEG4Writer expects). */
    private fun sample(au: ByteArray): ByteArray? {
        val c = codec ?: return null
        val nals = ParameterSets.nals(au).filter { it[1] > 0 }
        val keep = nals.filter {
            val t = ParameterSets.nalType(c, au[it[0]])
            if (c == VideoCodec.H265) t !in 32..35 else t !in 7..9
        }
        if (keep.isEmpty()) return null
        val out = ByteArray(keep.sumOf { it[1] + 4 })
        var o = 0
        for (n in keep) {
            out[o + 3] = 1
            System.arraycopy(au, n[0], out, o + 4, n[1])
            o += n[1] + 4
        }
        return out
    }

    private fun close(error: String?) {
        val why = stopReason ?: error
        var ok = false
        try {
            if (!started && codec != null && early.isNotEmpty()) start()
            if (started) {
                muxer.stop()
                ok = frames > 0
            }
        } catch (e: Exception) {
            ok = false
        } finally {
            quiet { muxer.release() }
        }
        val dur = if (lastVideoMs >= 0) lastVideoMs else 0
        onDone(Result(ok, dur, frames, if (ok) why else why ?: "no picture was recorded"))
    }

    private companion object {
        val ADTS_RATES = intArrayOf(96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350)
        /** Wait this long (stream time) after the first keyframe for sound before the file starts without it. */
        const val AUDIO_WAIT_MS = 1_500L
        const val MAX_EARLY = 120
        const val MAX_BACKLOG = 3_000
        /** A step in the stream's clock larger than this is a restart, not a gap. */
        const val JUMP_MS = 5_000L
    }
}
