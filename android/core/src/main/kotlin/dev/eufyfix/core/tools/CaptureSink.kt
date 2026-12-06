package dev.eufyfix.core.tools

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.VideoCodec
import java.io.BufferedOutputStream
import java.io.File
import java.io.FileOutputStream
import java.util.concurrent.CountDownLatch

/** A MediaSink for the probe: writes Annex-B video (+ ADTS audio) to files and keeps statistics. */
class CaptureSink(outBase0: String?) : MediaSink {
    private val outBase = outBase0?.takeIf { it.isNotBlank() }
    @Volatile var t0 = System.currentTimeMillis()
    var firstFrameAt = 0L
    var firstKeyAt = 0L
    var video = 0
    var keyframes = 0
    var audio = 0
    var bytes = 0L
    var flushes = 0
    var codec: VideoCodec? = null
    var audioCodec: AudioCodec? = null
    val sizes = LinkedHashMap<String, Int>()
    var firstTs = 0L
    var lastTs = 0L
    var maxGapMs = 0L
    private var lastArrival = 0L
    var ended: Throwable? = null
    var endedNormally = false
    val done = CountDownLatch(1)
    private var vout: BufferedOutputStream? = null
    private var aout: BufferedOutputStream? = null
    val arrivals = ArrayList<Long>()
    val stamps = ArrayList<Long>()
    var maxUnit = 0
    var onVideoHook: ((Boolean, Long, Int, Int, ByteArray) -> Unit)? = null
    /** Each change of picture size, in arrival order ("+ms WxH"). */
    val sizeChanges = ArrayList<String>()
    private var lastSize: String? = null

    @Synchronized
    override fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
        val now = System.currentTimeMillis()
        if (video == 0) firstFrameAt = now
        if (keyframe && keyframes == 0) firstKeyAt = now
        if (lastArrival != 0L) maxGapMs = maxOf(maxGapMs, now - lastArrival)
        lastArrival = now
        video++
        if (keyframe) keyframes++
        bytes += data.size
        maxUnit = maxOf(maxUnit, data.size)
        this.codec = codec
        val sz = "${width}x$height"
        if (sizes.isEmpty() || lastSize != sz) { sizeChanges += "+${now - t0}ms ${sz}${if (keyframe) " key" else ""}"; lastSize = sz }
        sizes.merge(sz, 1, Int::plus)
        if (firstTs == 0L) firstTs = timestampMs
        lastTs = timestampMs
        arrivals += now; stamps += timestampMs
        if (outBase != null) {
            if (vout == null) vout = BufferedOutputStream(FileOutputStream(File("$outBase.${if (codec == VideoCodec.H265) "h265" else "h264"}")), 1 shl 20)
            vout!!.write(data)
        }
        onVideoHook?.invoke(keyframe, timestampMs, width, height, data)
    }

    @Synchronized
    override fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec) {
        audio++
        audioCodec = codec
        if (outBase != null && codec == AudioCodec.AAC_LC) {
            if (aout == null) aout = BufferedOutputStream(FileOutputStream(File("$outBase.aac")))
            aout!!.write(data)
        }
    }

    @Synchronized
    override fun onFlush() { flushes++ }

    override fun onEnd(error: Throwable?) {
        ended = error
        endedNormally = error == null
        done.countDown()
    }

    @Synchronized
    fun report(what: String, elapsedMs: Long) {
        vout?.close(); aout?.close()
        val span = if (arrivals.size > 1) arrivals.last() - arrivals.first() else 0
        val fps = if (span > 0) (video - 1) * 1000.0 / span else 0.0
        val tsSpan = lastTs - firstTs
        println("$what: elapsed ${elapsedMs} ms, first frame ${if (firstFrameAt > 0) firstFrameAt - t0 else -1} ms (first keyframe ${if (firstKeyAt > 0) firstKeyAt - t0 else -1} ms)")
        println("  video $video units ($keyframes key), ${"%.1f".format(fps)} fps by arrival, recorded span ${tsSpan} ms (${if (tsSpan > 0) "%.1f".format((video - 1) * 1000.0 / tsSpan) else "-"} fps by stamp), ${bytes / 1024} KiB, max unit ${maxUnit / 1024} KiB, max gap $maxGapMs ms")
        if (span > 0) println("  ${bytes * 8 / span} kbit/s video (arrival span); size changes ${sizeChanges.take(8)}")
        println("  codec $codec sizes $sizes audio $audio ($audioCodec) flushes $flushes; first stamp ${firstTs} (now-${System.currentTimeMillis() - firstTs} ms)")
        println("  end: ${if (ended != null) "error ${ended!!.message}" else if (endedNormally) "normal" else "still open"}")
    }
}
