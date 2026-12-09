package dev.eufyfix.app.media

import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.util.Log
import android.view.Surface
import dev.eufyfix.core.api.VideoCodec
import java.nio.ByteBuffer
import java.util.ArrayDeque

/**
 * Hardware H.264/H.265 decoding straight onto a [Surface] (no copies of decoded pictures, no GL pass).
 *
 * Frames come in from the network thread ([submit]), are queued, and fed to the codec on its own callback
 * thread as input buffers free up. Each decoded picture is released to the surface at the time the
 * [Pacer] gives it, which SurfaceFlinger then presents on the matching vsync. That's the jitter buffer:
 * the decoder runs as fast as it can, and only presentation waits.
 *
 * A new codec, resolution or a decoder error rebuilds the codec at the next keyframe.
 */
class VideoDecoder(
    private val listener: Listener,
    /** One of several at once (the grid): set up for the picture's own size at normal priority, so four fit in what
     *  the phone's hardware decoders can run together (each reserving room for 2688x3040 in realtime did not). */
    private val compact: Boolean = false,
) {
    interface Listener {
        /** The decoded picture size (after crop) changed. Called on the decoder thread. */
        fun onVideoSize(width: Int, height: Int) {}

        /** A picture was handed to the display for `timestampMs` (the stream's timestamp). Decoder thread. */
        fun onRendered(timestampMs: Long) {}

        fun onError(message: String) {}
    }

    private class Frame(val data: ByteArray, val ptsUs: Long, val key: Boolean, val presentNs: Long)

    private val thread = HandlerThread("video-decoder", android.os.Process.THREAD_PRIORITY_DISPLAY).apply { start() }
    private val handler = Handler(thread.looper)
    private val lock = Any()
    private val pending = ArrayDeque<Frame>() // guarded by lock
    private val freeInputs = ArrayDeque<Int>() // decoder thread only

    // Presentation times by pts, for the output side (no B-frames in these streams, so order is kept).
    private val ring = 128
    private val ringPts = LongArray(ring)
    private val ringNs = LongArray(ring)
    private var ringHead = 0

    @Volatile private var surface: Surface? = null
    private var codec: MediaCodec? = null
    private var codecName = ""
    private var mime: String? = null
    private var width = 0
    private var height = 0
    private var maxW = 0 // the largest picture the running codec was configured for (adaptive playback)
    private var maxH = 0
    private var needKey = true
    private var generation = 0 // bumps on every rebuild; stale callbacks are ignored
    private var flushes = 0 // bumps on every flush; output buffers held for later release are dropped
    private val failed = mutableSetOf<String>() // decoders that couldn't be set up or broke for good: tried last
    private var codecErrors = 0 // codec failures since the last picture shown

    @Volatile var framesIn = 0L; private set
    @Volatile var framesOut = 0L; private set
    @Volatile var dropped = 0L; private set
    val decoderName: String get() = codecName

    fun setSurface(s: Surface?) {
        handler.post {
            if (s === surface) return@post
            surface = s
            if (s == null) {
                releaseCodec()
                needKey = true
            } else if (codec == null) {
                // A keyframe came before the view had its surface: set up from it now, rather than at the next one
                // (up to 2 s later). Its frames are still queued.
                lastKey?.let { (type, w, h, data) -> maybeReconfigure(type, true, w, h, data); feed() }
            } else {
                try {
                    codec?.setOutputSurface(s)
                } catch (e: Exception) {
                    releaseCodec()
                    needKey = true
                }
            }
        }
    }

    /**
     * The view showing `s` is going away. Only detaches if `s` is still the current surface (a new view may
     * already have taken over), then runs `then` on the decoder thread, once nothing renders into `s`.
     */
    fun releaseSurface(s: Surface, then: () -> Unit = {}) {
        // After release() the thread is gone and nothing posted runs: still run `then` (it frees the renderer).
        val posted = handler.post {
            if (surface === s) {
                surface = null
                // Park the codec on a throwaway surface instead of tearing it down: a view swap (layout change,
                // rotation) brings a new surface within moments, and setOutputSurface then carries on without
                // waiting for the next keyframe. Only a long absence releases it.
                val c = codec
                val parkedOk = c != null && try { c.setOutputSurface(parking); true } catch (e: Exception) { false }
                if (!parkedOk) { releaseCodec(); needKey = true }
                else handler.postDelayed({ if (surface == null && codec === c) { releaseCodec(); needKey = true } }, 4_000) // a fold/unfold can take a few seconds
            }
            then()
        }
        if (!posted) runCatching(then)
    }

    /** Where a parked codec renders (frames are dropped, never shown). */
    private val parkingTexture = lazy { android.graphics.SurfaceTexture(false) }
    private val parkingSurface = lazy { Surface(parkingTexture.value) }
    private val parking: Surface get() = parkingSurface.value

    /** Queue one access unit. `presentNs` is when it should be shown (System.nanoTime()). Any thread. */
    fun submit(codecType: VideoCodec, keyframe: Boolean, timestampMs: Long, w: Int, h: Int, data: ByteArray, presentNs: Long) {
        framesIn++
        if (keyframe) handler.post { maybeReconfigure(codecType, keyframe, w, h, data) } // (only keyframes can change it)
        synchronized(lock) {
            // Never let the queue grow without bound (decoder stalled, surface gone): keep from the last keyframe,
            // and once frames have been dropped, drop the rest of that group too (they'd decode against a missing
            // reference: a smeared picture until the next keyframe).
            if (pending.size > 90) {
                if (keyframe) {
                    dropped += pending.size
                    pending.clear()
                } else { skipToKey = true; dropped++; return }
            }
            if (skipToKey) {
                if (!keyframe) { dropped++; return }
                skipToKey = false
            }
            pending.addLast(Frame(data, timestampMs * 1000, keyframe, presentNs))
        }
        handler.post(::feed)
    }

    /** Frames were dropped mid-group: drop the rest until the next keyframe (under [lock]). */
    private var skipToKey = false

    /** Drop everything queued and in the codec (a seek). The next frame must be a keyframe. */
    fun flush() {
        synchronized(lock) { pending.clear(); skipToKey = false }
        handler.post {
            val c = codec ?: return@post
            try {
                // Same codec, so its callbacks stay valid: `generation` only changes when the codec is replaced
                // (bumping it here silenced every later callback and froze the picture after a seek).
                c.flush()
                flushes++
                freeInputs.clear()
                c.start() // async mode: start again after flush to get input buffers back
            } catch (e: Exception) {
                releaseCodec()
            }
            needKey = true
        }
    }

    fun release() {
        handler.post {
            releaseCodec()
            if (parkingSurface.isInitialized()) parkingSurface.value.release()
            if (parkingTexture.isInitialized()) parkingTexture.value.release()
            thread.quitSafely()
        }
    }

    // ---- decoder thread ------------------------------------------------------------------------

    /** The last keyframe seen (decoder thread): what a codec is set up from when the surface comes after it. */
    private var lastKey: KeyInfo? = null
    private data class KeyInfo(val type: VideoCodec, val w: Int, val h: Int, val data: ByteArray)

    private fun maybeReconfigure(type: VideoCodec, keyframe: Boolean, w: Int, h: Int, data: ByteArray) {
        if (!keyframe) return
        lastKey = KeyInfo(type, w, h, data)
        val s = surface ?: return
        // The S4's recordings switch size often (960x1080, 1920x2160, 2688x3040, 1920x1080…). With adaptive
        // playback the codec takes a new size from the keyframe's own parameter sets, so only a codec change or
        // a picture bigger than it was set up for rebuilds it (a rebuild costs a visible stall).
        val nw = if (w > 0) w else 1920
        val nh = if (h > 0) h else 1080
        val changed = codec == null || type.mime != mime || nw > maxW || nh > maxH
        if (!changed) { width = nw; height = nh; return }
        releaseCodec()
        width = nw
        height = nh
        val roomW = if (compact) nw else maxOf(nw, ADAPTIVE_W)
        val roomH = if (compact) nh else maxOf(nh, ADAPTIVE_H)
        // Each decoder that takes the picture in turn (hardware first; one that failed here before, last): a
        // decoder the phone has no room for right now (several streams at once) is not the end of this one.
        val tries = candidates(type.mime, roomW, roomH, nw, nh).sortedBy { it.first in failed }
        var last: Exception? = null
        for ((name, adaptive) in tries.ifEmpty { listOf<Pair<String?, Boolean>>(null to false) }) {
            var c: MediaCodec? = null
            try {
                val w = if (adaptive) roomW else nw
                val h = if (adaptive) roomH else nh
                val format = MediaFormat.createVideoFormat(type.mime, width, height).apply {
                    setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, maxOf(2 * 1024 * 1024, data.size * 2))
                    setInteger(MediaFormat.KEY_PRIORITY, if (compact) 1 else 0) // 0 = realtime
                    if (Build.VERSION.SDK_INT >= 30) setInteger(MediaFormat.KEY_LOW_LATENCY, 1)
                    if (adaptive) {
                        setInteger(MediaFormat.KEY_MAX_WIDTH, w)
                        setInteger(MediaFormat.KEY_MAX_HEIGHT, h)
                    }
                    for ((i, csd) in ParameterSets.csd(type, data).withIndex()) setByteBuffer("csd-$i", ByteBuffer.wrap(csd))
                }
                c = if (name != null) MediaCodec.createByCodecName(name) else MediaCodec.createDecoderByType(type.mime)
                val gen = ++generation
                c.setCallback(Callbacks(gen), handler)
                c.configure(format, s, null, 0)
                c.start()
                codec = c
                codecName = c.name
                mime = type.mime
                maxW = w
                maxH = h
                needKey = true
                Log.i(TAG, "decoder ${c.name} ${type.mime} ${width}x$height (max ${maxW}x$maxH, hw=${hardware(c.name)}, compact=$compact)")
                return
            } catch (e: Exception) {
                // A codec made but not set up is still holding a hardware instance: let it go.
                runCatching { c?.release() }
                name?.let { failed += it }
                last = e
                Log.w(TAG, "decoder ${name ?: "default"} setup failed: ${e.message}")
            }
        }
        Log.e(TAG, "decoder setup failed", last)
        failed.clear() // all of them: start over at the next keyframe (one may have room by then)
        listener.onError("This phone can't decode ${type.name} ${width}x$height: ${last?.message}")
    }

    /** (name, adaptive) for every decoder of `mime` that takes `w`x`h`: hardware before software, adaptive (with
     *  room for `roomW`x`roomH`) first within each. */
    private fun candidates(mime: String, roomW: Int, roomH: Int, w: Int, h: Int): List<Pair<String?, Boolean>> {
        val all = codecList.filter { !it.isEncoder && it.supportedTypes.any { t -> t.equals(mime, true) } }
        fun caps(info: MediaCodecInfo) = try { info.getCapabilitiesForType(mime) } catch (_: Exception) { null }
        fun hw(info: MediaCodecInfo) = if (Build.VERSION.SDK_INT >= 29) info.isHardwareAccelerated else !info.name.startsWith("OMX.google") && !info.name.startsWith("c2.android")
        val out = mutableListOf<Triple<String, Boolean, Boolean>>()
        for (info in all) {
            val c = caps(info) ?: continue
            val v = c.videoCapabilities ?: continue
            if (!v.isSizeSupported(w, h)) continue
            val adaptive = c.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_AdaptivePlayback) && v.isSizeSupported(roomW, roomH)
            out += Triple(info.name, adaptive, hw(info))
        }
        return out.sortedWith(compareBy({ !it.third }, { !it.second })).map { it.first to it.second }
    }

    private fun feed() {
        val c = codec ?: return
        while (freeInputs.isNotEmpty()) {
            val f = synchronized(lock) { pending.pollFirst() } ?: return
            if (needKey) {
                if (!f.key) {
                    dropped++
                    continue
                }
                needKey = false
            }
            val idx = freeInputs.pollFirst()!!
            val buf = try {
                c.getInputBuffer(idx)
            } catch (e: IllegalStateException) {
                null // an index from before a flush: gone, the codec hands out fresh ones
            }
            if (buf == null) {
                synchronized(lock) { pending.addFirst(f) }
                continue
            }
            try {
                buf.clear()
                if (f.data.size > buf.capacity()) {
                    // Bigger than the codec's input buffers: skip to the next keyframe instead of corrupting.
                    c.queueInputBuffer(idx, 0, 0, f.ptsUs, 0)
                    needKey = true
                    dropped++
                    continue
                }
                buf.put(f.data)
                remember(f.ptsUs, f.presentNs)
                c.queueInputBuffer(idx, 0, f.data.size, f.ptsUs, if (f.key) MediaCodec.BUFFER_FLAG_KEY_FRAME else 0)
            } catch (e: Exception) {
                Log.w(TAG, "queueInput failed", e)
                rebuildLater()
                return
            }
        }
    }

    private fun remember(pts: Long, ns: Long) {
        ringPts[ringHead] = pts
        ringNs[ringHead] = ns
        ringHead = (ringHead + 1) % ring
    }

    private fun presentTime(pts: Long): Long {
        var i = ringHead
        repeat(ring) {
            i = (i - 1 + ring) % ring
            if (ringPts[i] == pts) return ringNs[i]
        }
        return System.nanoTime()
    }

    private fun rebuildLater() {
        releaseCodec()
        needKey = true
    }

    private fun releaseCodec() {
        generation++
        freeInputs.clear()
        codec?.let {
            try { it.stop() } catch (_: Exception) {}
            try { it.release() } catch (_: Exception) {}
        }
        codec = null
        mime = null
        maxW = 0
        maxH = 0
    }

    private inner class Callbacks(private val gen: Int) : MediaCodec.Callback() {
        override fun onInputBufferAvailable(codec: MediaCodec, index: Int) {
            if (gen != generation) return
            freeInputs.addLast(index)
            feed()
        }

        override fun onOutputBufferAvailable(codec: MediaCodec, index: Int, info: MediaCodec.BufferInfo) {
            if (gen != generation) return
            try {
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) {
                    codec.releaseOutputBuffer(index, false)
                    return
                }
                if (surface == null) { codec.releaseOutputBuffer(index, false); return } // parked
                val now = System.nanoTime()
                val at = presentTime(info.presentationTimeUs)
                // (Never the first pictures: a codec just set up starts behind, and a skip there only delays the first.)
                if (framesOut > 0 && at < now - 250_000_000L && synchronized(lock) { pending.isNotEmpty() }) {
                    // Far behind with more coming: skip this picture rather than show it late.
                    codec.releaseOutputBuffer(index, false)
                    dropped++
                    return
                }
                // Hand the picture over at its display time (not early with a timestamp): the GL renderer draws what
                // it gets right away, so a future-stamped buffer would hold its pan/zoom redraws back.
                val ptsMs = info.presentationTimeUs / 1000
                val wait = (at - now) / 1_000_000L
                if (wait <= 2) {
                    codec.releaseOutputBuffer(index, true)
                    framesOut++
                    codecErrors = 0
                    listener.onRendered(ptsMs)
                } else {
                    val gen = generation
                    val fl = flushes
                    handler.postDelayed({
                        if (gen != generation || fl != flushes || this@VideoDecoder.codec !== codec) return@postDelayed
                        try {
                            if (surface == null) codec.releaseOutputBuffer(index, false)
                            else { codec.releaseOutputBuffer(index, true); framesOut++; listener.onRendered(ptsMs) }
                        } catch (_: IllegalStateException) {}
                    }, wait)
                }
            } catch (e: IllegalStateException) {
                // released or flushed meanwhile
            }
        }

        override fun onError(codec: MediaCodec, e: MediaCodec.CodecException) {
            if (gen != generation) return
            Log.w(TAG, "codec error (recoverable=${e.isRecoverable}, transient=${e.isTransient})", e)
            // Broken for good (often: no room, other streams hold the hardware): the next build tries another decoder.
            if (!e.isRecoverable && !e.isTransient) failed += codecName
            // Failing again and again with no picture between: say so (the player shows an error and may retry), not
            // a spinner forever while frames keep arriving.
            if (++codecErrors >= 3) {
                codecErrors = 0
                listener.onError("The video decoder keeps failing (${e.diagnosticInfo})")
            }
            rebuildLater()
        }

        override fun onOutputFormatChanged(codec: MediaCodec, format: MediaFormat) {
            if (gen != generation) return
            var w = format.getInteger(MediaFormat.KEY_WIDTH)
            var h = format.getInteger(MediaFormat.KEY_HEIGHT)
            if (format.containsKey("crop-right") && format.containsKey("crop-left")) {
                w = format.getInteger("crop-right") - format.getInteger("crop-left") + 1
                h = format.getInteger("crop-bottom") - format.getInteger("crop-top") + 1
            }
            listener.onVideoSize(w, h)
        }
    }

    companion object {
        private const val TAG = "VideoDecoder"
        private val codecList by lazy { MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos }
        /** Room every codec is set up with, so the S4's largest picture (4K: 2688x3040) never forces a rebuild. */
        private const val ADAPTIVE_W = 2688
        private const val ADAPTIVE_H = 3040

        private fun hardware(name: String) = codecList.firstOrNull { it.name == name }?.let { if (Build.VERSION.SDK_INT >= 29) it.isHardwareAccelerated else null }

        /** A decoder with adaptive playback that takes `w`x`h`: (name, w, h), hardware first; null if none. */
        fun pickAdaptive(mime: String, w: Int, h: Int): Triple<String, Int, Int>? {
            val candidates = codecList.filter { !it.isEncoder && it.supportedTypes.any { t -> t.equals(mime, true) } }
            fun ok(info: MediaCodecInfo) = try {
                val caps = info.getCapabilitiesForType(mime)
                caps.isFeatureSupported(MediaCodecInfo.CodecCapabilities.FEATURE_AdaptivePlayback) &&
                    caps.videoCapabilities?.isSizeSupported(w, h) == true
            } catch (_: Exception) { false }
            fun hw(info: MediaCodecInfo) = if (Build.VERSION.SDK_INT >= 29) info.isHardwareAccelerated else !info.name.startsWith("OMX.google") && !info.name.startsWith("c2.android")
            val pick = candidates.firstOrNull { hw(it) && ok(it) } ?: candidates.firstOrNull { ok(it) } ?: return null
            return Triple(pick.name, w, h)
        }

        /** A hardware decoder that supports this size, else any decoder that does, else null (system default). */
        fun pickDecoder(mime: String, w: Int, h: Int): String? {
            val candidates = codecList.filter { !it.isEncoder && it.supportedTypes.any { t -> t.equals(mime, true) } }
            fun fits(info: MediaCodecInfo) = try {
                info.getCapabilitiesForType(mime).videoCapabilities?.isSizeSupported(w, h) == true
            } catch (_: Exception) { false }
            fun hw(info: MediaCodecInfo) = if (Build.VERSION.SDK_INT >= 29) info.isHardwareAccelerated else !info.name.startsWith("OMX.google") && !info.name.startsWith("c2.android")
            return candidates.firstOrNull { hw(it) && fits(it) }?.name ?: candidates.firstOrNull { fits(it) }?.name
        }
    }
}
