package dev.eufyfix.app.media

import dev.eufyfix.core.api.AudioCodec
import dev.eufyfix.core.api.MediaSink
import dev.eufyfix.core.api.VideoCodec
import java.util.concurrent.LinkedBlockingQueue

/**
 * Re-times a stream that arrives faster than real time (a downloaded event recording) so frames reach
 * `out` at the pace they were recorded. Bounded input (one recording), so the queue may hold all of it.
 */
class RealtimeSink(private val out: MediaSink) : MediaSink, AutoCloseable {
    private sealed interface Item { val ts: Long }
    private class V(val codec: VideoCodec, val key: Boolean, override val ts: Long, val w: Int, val h: Int, val data: ByteArray) : Item
    private class A(override val ts: Long, val data: ByteArray, val codec: AudioCodec) : Item
    private class End(val error: Throwable?) : Item { override val ts = Long.MAX_VALUE }

    private val queue = LinkedBlockingQueue<Item>()
    @Volatile private var closed = false
    @Volatile var paused = false
    /** Set by a flush: the next item starts a new timeline. */
    @Volatile private var rebase = false

    private val thread = Thread({
        var t0 = 0L
        var first = Long.MIN_VALUE
        var pausedAt = 0L
        try {
            while (!closed) {
                val item = queue.take()
                if (item is End) { out.onEnd(item.error); break }
                if (rebase) { rebase = false; first = Long.MIN_VALUE }
                if (first == Long.MIN_VALUE) { first = item.ts; t0 = System.nanoTime() }
                while (!closed) {
                    if (paused) {
                        if (pausedAt == 0L) pausedAt = System.nanoTime()
                        Thread.sleep(30)
                        continue
                    }
                    if (pausedAt != 0L) { t0 += System.nanoTime() - pausedAt; pausedAt = 0L }
                    var wait = t0 + (item.ts - first) * 1_000_000 - System.nanoTime()
                    // Arrived late (a recording still being written, fetched in rounds; a hiccup): carry on from
                    // here at the recorded pace, a short hold, rather than racing through what came late.
                    if (wait < -LATE_NS) { t0 -= wait; wait = 0 }
                    if (wait <= 0) break
                    Thread.sleep(minOf(wait / 1_000_000, 30).coerceAtLeast(1))
                }
                when (item) {
                    is V -> out.onVideo(item.codec, item.key, item.ts, item.w, item.h, item.data)
                    is A -> out.onAudio(item.ts, item.data, item.codec)
                    else -> Unit
                }
            }
        } catch (_: InterruptedException) {
        }
    }, "realtime-sink").apply { isDaemon = true; start() }

    override fun onVideo(codec: VideoCodec, keyframe: Boolean, timestampMs: Long, width: Int, height: Int, data: ByteArray) {
        queue.put(V(codec, keyframe, timestampMs, width, height, data))
    }

    override fun onAudio(timestampMs: Long, data: ByteArray, codec: AudioCodec) {
        queue.put(A(timestampMs, data, codec))
    }

    override fun onFlush() {
        queue.clear()
        rebase = true
        out.onFlush()
    }

    override fun onEnd(error: Throwable?) {
        queue.put(End(error))
    }

    override fun close() {
        closed = true
        thread.interrupt()
    }

    private companion object {
        const val LATE_NS = 250_000_000L
    }
}
