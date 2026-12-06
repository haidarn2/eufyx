package dev.eufyfix.app.media

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import dev.eufyfix.core.api.AudioCodec
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Camera audio: AAC-LC (ADTS) through MediaCodec, G.711 A-law decoded here, out through a low-latency
 * AudioTrack. It keeps only about [targetDelayMs] of sound queued (the video's jitter delay, so sound and
 * picture stay together); anything beyond that is dropped instead of letting latency pile up.
 */
class AudioPlayer {
    private val thread = HandlerThread("audio", android.os.Process.THREAD_PRIORITY_URGENT_AUDIO).apply { start() }
    private val handler = Handler(thread.looper)
    private var track: AudioTrack? = null
    private var trackRate = 0
    private var trackChannels = 0
    private var written = 0L // frames written to the track
    private var codec: MediaCodec? = null
    private var codecKey = ""

    @Volatile var muted = false
        set(v) {
            field = v
            handler.post { track?.setVolume(if (v) 0f else 1f) }
        }

    @Volatile var targetDelayMs = 150.0

    /** `tsMs`: the sound's timestamp (0 when unknown): where its holes are. */
    fun submit(codecType: AudioCodec, data: ByteArray, tsMs: Long = 0L) {
        if (muted) return
        handler.post {
            try {
                when (codecType) {
                    AudioCodec.AAC_LC -> decodeAdts(data, tsMs)
                    AudioCodec.G711A -> writePcm(alaw(data), 8000, 1, tsMs)
                    AudioCodec.AAC_ELD -> decodeEld(data, tsMs)
                }
            } catch (e: Exception) {
                Log.w(TAG, "audio frame failed", e)
                releaseCodec()
            }
        }
    }

    /** Forget queued sound (a seek or a pause). */
    fun flush() {
        handler.post {
            track?.let {
                it.pause()
                it.flush()
                it.play()
            }
            written = 0
            lastTsMs = 0
            codec?.let { try { it.flush() } catch (_: Exception) { releaseCodec() } }
        }
    }

    fun release() {
        handler.post {
            releaseCodec()
            track?.release()
            track = null
            thread.quitSafely()
        }
    }

    // ---- AAC -----------------------------------------------------------------------------------

    private fun decodeAdts(adts: ByteArray, tsMs: Long) {
        if (adts.size < 7 || adts[0] != 0xFF.toByte() || (adts[1].toInt() and 0xF0) != 0xF0) return
        val profile = ((adts[2].toInt() shr 6) and 3) + 1 // audio object type
        val freqIdx = (adts[2].toInt() shr 2) and 0xF
        val channels = ((adts[2].toInt() and 1) shl 2) or ((adts[3].toInt() shr 6) and 3)
        val rate = SAMPLE_RATES.getOrNull(freqIdx) ?: return
        val key = "$profile/$freqIdx/$channels"
        if (codec == null || key != codecKey) {
            releaseCodec()
            val fmt = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, rate, maxOf(1, channels)).apply {
                setInteger(MediaFormat.KEY_IS_ADTS, 1)
                val asc = byteArrayOf(((profile shl 3) or (freqIdx shr 1)).toByte(), (((freqIdx and 1) shl 7) or (maxOf(1, channels) shl 3)).toByte())
                setByteBuffer("csd-0", ByteBuffer.wrap(asc))
            }
            codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_AAC).also {
                it.configure(fmt, null, null, 0)
                it.start()
            }
            codecKey = key
        }
        decode(adts, rate, maxOf(1, channels), tsMs)
    }

    /** AAC-ELD (raw access units, no ADTS): eufy's fixed AudioSpecificConfig, 16 kHz mono. */
    private fun decodeEld(au: ByteArray, tsMs: Long) {
        if (au.isEmpty()) return
        if (codec == null || codecKey != "eld") {
            releaseCodec()
            val fmt = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_AAC, 16_000, 1).apply {
                setInteger(MediaFormat.KEY_AAC_PROFILE, android.media.MediaCodecInfo.CodecProfileLevel.AACObjectELD)
                setByteBuffer("csd-0", ByteBuffer.wrap(byteArrayOf(0xF8.toByte(), 0xF0.toByte(), 0x30, 0x00)))
            }
            codec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_AAC).also {
                it.configure(fmt, null, null, 0)
                it.start()
            }
            codecKey = "eld"
        }
        decode(au, 16_000, 1, tsMs)
    }

    private var outRate = 0
    private var outChannels = 0

    /** Feed one frame to the codec and write out whatever PCM is ready. */
    private fun decode(frame: ByteArray, rate: Int, channels: Int, tsMs: Long) {
        val c = codec!!
        if (outRate == 0) { outRate = rate; outChannels = channels }
        val info = MediaCodec.BufferInfo()
        // Every frame goes in: no free input buffer means output is waiting to be taken; take it and try again
        // (a frame skipped here was a hole in the sound). The due time rides along to the decoded sound.
        for (attempt in 0 until 4) {
            val inIdx = c.dequeueInputBuffer(if (attempt == 0) 2_000 else 5_000)
            if (inIdx >= 0) {
                val b = c.getInputBuffer(inIdx)!!
                b.clear()
                b.put(frame)
                c.queueInputBuffer(inIdx, 0, frame.size, tsMs * 1000, 0)
                break
            }
            drain(c, info)
        }
        drain(c, info)
    }

    private fun drain(c: MediaCodec, info: MediaCodec.BufferInfo) {
        while (true) {
            val outIdx = c.dequeueOutputBuffer(info, 0)
            if (outIdx == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) {
                // Read once here, not per buffer (outputFormat builds a new MediaFormat over JNI every call).
                val fmt = c.outputFormat
                outRate = fmt.getInteger(MediaFormat.KEY_SAMPLE_RATE)
                outChannels = fmt.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
                continue
            }
            if (outIdx == MediaCodec.INFO_OUTPUT_BUFFERS_CHANGED) continue
            if (outIdx < 0) break
            val out = c.getOutputBuffer(outIdx)!!
            out.position(info.offset).limit(info.offset + info.size)
            val pcm = ShortArray(info.size / 2)
            out.order(ByteOrder.nativeOrder()).asShortBuffer().get(pcm)
            c.releaseOutputBuffer(outIdx, false)
            writePcm(pcm, outRate, outChannels, info.presentationTimeUs / 1000)
        }
    }

    private fun releaseCodec() {
        codec?.let {
            try { it.stop() } catch (_: Exception) {}
            try { it.release() } catch (_: Exception) {}
        }
        codec = null
        codecKey = ""
        outRate = 0
        outChannels = 0
    }

    // ---- output --------------------------------------------------------------------------------

    // ---- stats (logged every 10 s while sound plays) ----
    private var statFrames = 0
    private var statDropped = 0
    private var statMinQ = Double.MAX_VALUE
    private var statMaxQ = 0.0
    private var statAt = 0L
    private var statUnderruns = 0

    private fun writePcm(pcm: ShortArray, rate: Int, channels: Int, tsMs: Long = 0L) {
        if (pcm.isEmpty()) return
        val t = ensureTrack(rate, channels, lead = true)
        val queuedFrames = written - t.playbackHeadPosition.toLong().and(0xFFFFFFFFL)
        val queuedMs = queuedFrames * 1000.0 / rate
        statFrames++
        statMinQ = minOf(statMinQ, queuedMs); statMaxQ = maxOf(statMaxQ, queuedMs)
        val now = android.os.SystemClock.elapsedRealtime()
        if (statAt == 0L) statAt = now
        if (now - statAt >= 10_000) {
            val ur = t.underrunCount
            Log.d("eufy-app", "audio: ${statFrames} frames, ${statDropped} dropped, ${ur - statUnderruns} underruns, ${statRebuffers} restarts, ${statHoles} holes, queue ${"%.0f".format(statMinQ)}-${"%.0f".format(statMaxQ)} ms, aim ${"%.0f".format(level())} ms")
            statUnderruns = ur; statFrames = 0; statDropped = 0; statMinQ = Double.MAX_VALUE; statMaxQ = 0.0; statAt = now
            statRebuffers = 0; statHoles = 0
        }
        val floor = level()
        val durMs = pcm.size / channels * 1000.0 / rate
        // A hole in the sound itself (lost on the way, or never recorded): its timestamps jump. Fill it with
        // silence, so what follows stays in step with the picture rather than coming early.
        // Only what real time hasn't already covered: sound that's merely late (a Wi-Fi hiccup; live sound carries the
        // picture's timestamps, which jump when it comes in a bunch) is a burst, not a hole, and the time the queue
        // spent dry already played as silence.
        if (tsMs > 0 && lastTsMs > 0) {
            val hole = tsMs - (lastTsMs + lastDurMs)
            val arrivalGap = (now - lastWriteAt).toDouble()
            val fill = hole - maxOf(0.0, arrivalGap - lastDurMs)
            if (hole in 150.0..5_000.0 && fill >= 150.0) {
                val room = maxOf(0.0, floor - queuedMs)
                if (room >= 50.0) {
                    statHoles++
                    writeSilence(t, minOf(fill, 2_000.0, room), rate, channels)
                }
            }
        }
        if (tsMs > 0) { lastTsMs = tsMs; lastDurMs = durMs }
        lastWriteAt = now
        // Sound arrives in bursts (behind the video's big keyframes, or after a Wi-Fi hiccup). The queue's level is
        // how late sound has been arriving lately (the 95th percentile, measured from its timestamps), so it rides
        // the usual bursts out; the playback rate (pitch kept) steers it back to that level. Only a runaway drops.
        val settled = now - trackStartedAt > 5_000
        if (queuedMs > floor + (if (settled) 1_500 else 300)) {
            statDropped++; dropped++
            publish(queuedMs, floor)
            return
        }
        val want = when {
            queuedMs > floor + 600 -> 1.08f
            queuedMs > floor + 300 -> 1.05f
            queuedMs > floor + 150 -> 1.02f
            queuedMs < floor * 0.5 -> 0.97f
            // back to normal once it's near the level again (hysteresis: no flapping)
            speed > 1f && queuedMs < floor + 50 -> 1f
            speed < 1f && queuedMs > floor * 0.85 -> 1f
            else -> speed
        }
        if (want != speed) {
            speed = want
            runCatching { t.playbackParams = android.media.PlaybackParams().setSpeed(want).setPitch(1f) }
                .onFailure { Log.w("eufy-app", "audio: can't play at ${want}x: ${it.message}") }
        }
        // Ran dry (a stall longer than the queue covered): build the cushion back up before carrying on, instead
        // of stuttering frame by frame.
        if (queuedMs < 5 && written > 0) {
            rebuffers++; statRebuffers++
            writeSilence(t, floor * 0.6, rate, channels)
        }
        val n = t.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING)
        if (n > 0) written += n / channels
        else if (n < 0) {
            // The track died (audio server restarted, device change): let the next frame build a new one.
            Log.w("eufy-app", "audio: track write failed ($n); rebuilding it")
            runCatching { t.release() }
            track = null; trackRate = 0; trackChannels = 0
            return
        }
        frames++
        publish(queuedMs, floor)
    }

    /** The sound to keep queued (ms): how late it's been arriving, within limits. */
    private fun level() = targetDelayMs.coerceIn(MIN_AUDIO_MS, MAX_AUDIO_MS)

    private fun writeSilence(t: AudioTrack, ms: Double, rate: Int, channels: Int) {
        val gap = ShortArray(((ms / 1000.0) * rate).toInt() * channels)
        val g = t.write(gap, 0, gap.size, AudioTrack.WRITE_NON_BLOCKING)
        if (g > 0) written += g / channels
    }

    private var lastTsMs = 0L
    private var lastWriteAt = 0L
    private var lastDurMs = 0.0
    private var statRebuffers = 0
    private var statHoles = 0

    // ---- what the stats panel shows (written on the audio thread) ----
    private var speed = 1f
    private var trackStartedAt = 0L
    private var frames = 0L
    private var dropped = 0L
    private var rebuffers = 0L

    /** Audio as the connection panel shows it. */
    data class Stats(
        val codec: String, val rate: Int, val channels: Int, val queueMs: Int, val levelMs: Int, val speed: Float,
        val frames: Long, val dropped: Long, val underruns: Int, val rebuffers: Long, val muted: Boolean,
    )

    @Volatile var stats: Stats? = null
        private set

    private fun publish(queuedMs: Double, floor: Double) {
        val t = track ?: return
        stats = Stats(
            codecKey.ifEmpty { "pcm" }, trackRate, trackChannels, queuedMs.toInt(), floor.toInt(), speed,
            frames, dropped, t.underrunCount, rebuffers, muted,
        )
    }

    private fun ensureTrack(rate: Int, channels: Int, lead: Boolean): AudioTrack {
        track?.let { if (trackRate == rate && trackChannels == channels) return it }
        track?.release()
        val mask = if (channels >= 2) AudioFormat.CHANNEL_OUT_STEREO else AudioFormat.CHANNEL_OUT_MONO
        val min = AudioTrack.getMinBufferSize(rate, mask, AudioFormat.ENCODING_PCM_16BIT)
        val t = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(mask).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
            .setBufferSizeInBytes(maxOf(min, rate * channels * 2 * 3)) // room for 3 s: a write past the end is lost
            // Not the low-latency (fast mixer) path: we keep a few hundred ms queued anyway, and only a normal track
            // can change its playback rate (how the queue is steered without dropping sound).
            .setPerformanceMode(AudioTrack.PERFORMANCE_MODE_NONE)
            .setTransferMode(AudioTrack.MODE_STREAM)
            .build()
        // A streaming track only starts once its whole buffer is full unless told otherwise: with a 1–2 s buffer
        // that was seconds of silence, then a full queue and dropped frames (the "choppy" sound). Start at ~60 ms.
        if (android.os.Build.VERSION.SDK_INT >= 31) runCatching { t.setStartThresholdInFrames(rate * 60 / 1000) }
        t.setVolume(if (muted) 0f else 1f)
        Log.d("eufy-app", "audio: track ${rate} Hz × $channels (codec $codecKey), start at ${if (android.os.Build.VERSION.SDK_INT >= 31) t.startThresholdInFrames else -1} frames")
        // Start a little behind so sound lines up with the delayed picture.
        // (Timed sound brings its own: the first piece is due a cushion from now, and the gap is filled.)
        val pad = ShortArray(if (lead) ((targetDelayMs.coerceIn(MIN_AUDIO_MS, MAX_AUDIO_MS) / 1000.0) * rate).toInt() * channels else 0)
        if (pad.isNotEmpty()) t.write(pad, 0, pad.size, AudioTrack.WRITE_NON_BLOCKING)
        written = (pad.size / channels).toLong()
        t.play()
        trackStartedAt = android.os.SystemClock.elapsedRealtime()
        speed = 1f
        track = t
        trackRate = rate
        trackChannels = channels
        return t
    }

    companion object {
        private const val TAG = "AudioPlayer"
        /** The least sound kept queued: covers the gaps between bursts. */
        private const val MIN_AUDIO_MS = 250.0
        private const val MAX_AUDIO_MS = 1_500.0
        private val SAMPLE_RATES = intArrayOf(96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350)

        private val ALAW = ShortArray(256) { i ->
            var a = i xor 0x55
            var t = (a and 0x0f) shl 4
            val seg = (a and 0x70) shr 4
            t = when (seg) {
                0 -> t + 8
                1 -> t + 0x108
                else -> (t + 0x108) shl (seg - 1)
            }
            (if (a and 0x80 != 0) t else -t).toShort()
        }

        fun alaw(data: ByteArray) = ShortArray(data.size) { ALAW[data[it].toInt() and 0xff] }
    }
}
