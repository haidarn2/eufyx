package dev.eufyfix.app.media

/**
 * Maps a stream's timestamps to presentation times on this device's monotonic clock, with an adaptive
 * jitter buffer: the same scheme as the web player's FramePlayer.
 *
 * Each frame's lateness is how far behind the earliest-ever mapping it arrived. The buffer delay tracks the
 * 95th percentile of recent lateness (+30 ms), rising fast and decaying slowly, so a clean link runs with
 * ~60 ms of delay and a Wi-Fi hiccup buys more slack only while it's needed. The decay (3% a frame) brings the
 * delay back under 200 ms about 10 s after a 1 s stall; at 1% it lingered 15–20 s, a long time spent behind live.
 *
 * `speed` divides timestamp deltas (24/7 playback at 2x arrives with 2 s of footage per second).
 * Not thread safe: call from one thread.
 */
class Pacer(
    /** Show the first frame after a start the moment it arrives (pictures); sound gets its cushion from the start. */
    private val immediateFirst: Boolean = true,
    /** The least buffer delay (sound comes in 64 ms pieces, so it needs more than a picture's 60 ms). */
    private val minJitterMs: Double = 60.0,
) {
    private companion object {
        const val WARMUP = 20
    }

    private var baseNs = Long.MIN_VALUE // presentation(ts) = baseNs + ts / speed + jitter
    private var anchorTs = 0L
    private var speed = 1.0
    private val lateness = LongArray(120)
    private var lateCount = 0
    private var lateIdx = 0
    private var warmMin = 0L
    private var sinceShift = 0
    private var seen = 0 // frames since reset: startup bursts (stream catching up, decoder warm-up) aren't jitter
    private val scratch = LongArray(120)
    var jitterMs = maxOf(120.0, minJitterMs)
        private set

    fun reset(newSpeed: Double = speed) {
        baseNs = Long.MIN_VALUE
        speed = newSpeed
        lateCount = 0
        lateIdx = 0
        seen = 0
    }

    /**
     * When a timestamp is due on screen (System.nanoTime() scale), without recording anything: how sound is put
     * on the picture's clock. Null before the first picture has set the mapping.
     */
    fun presentationOf(tsMs: Long): Long? {
        if (baseNs == Long.MIN_VALUE || seen < 2) return null
        return baseNs + ((tsMs - anchorTs) / speed * 1_000_000.0).toLong() + (jitterMs * 1_000_000).toLong()
    }

    val currentSpeed: Double get() = speed

    /** Record a frame's arrival. Returns its presentation time (System.nanoTime() scale). */
    fun onArrival(tsMs: Long, arrivalNs: Long): Long {
        if (baseNs == Long.MIN_VALUE) {
            anchorTs = tsMs
            baseNs = arrivalNs
        }
        val mediaNs = ((tsMs - anchorTs) / speed * 1_000_000.0).toLong()
        var late = arrivalNs - (baseNs + mediaNs)
        if (late < 0) {
            // Arrived earlier than the mapping allows: the mapping was too late; move it.
            baseNs += late
            late = 0
        }
        // The first picture after a start or seek is shown the moment it's decoded: the stream is already paced
        // upstream, and that picture is what tells the user the seek worked. The jitter delay applies after it.
        if (seen == 0 && immediateFirst) { seen = 1; warmMin = late; return arrivalNs }
        if (++seen <= WARMUP) {
            warmMin = if (seen == 1) late else minOf(warmMin, late)
            if (seen == WARMUP && warmMin > 0) baseNs += warmMin // anchor to the best-case path, not the first frame
            return baseNs + mediaNs + (jitterMs * 1_000_000).toLong()
        }
        lateness[lateIdx] = late
        lateIdx = (lateIdx + 1) % lateness.size
        if (lateCount < lateness.size) lateCount++
        if (lateCount > 10) {
            System.arraycopy(lateness, 0, scratch, 0, lateCount)
            java.util.Arrays.sort(scratch, 0, lateCount)
            val p95 = scratch[(lateCount * 0.95).toInt().coerceAtMost(lateCount - 1)] / 1_000_000.0
            val target = (p95 + 30).coerceIn(minJitterMs, 1500.0)
            jitterMs += (target - jitterMs) * (if (target > jitterMs) 0.2 else 0.03)
            // Every full window: if even the best frame arrived late, the mapping is stale (a stall or clock
            // drift); move it later so lateness measures jitter again, not a permanent offset.
            if (++sinceShift >= lateness.size && lateCount == lateness.size) {
                sinceShift = 0
                val min = scratch[0]
                if (min > 0) {
                    baseNs += min
                    for (i in 0 until lateCount) lateness[i] -= min
                }
            }
        }
        return baseNs + mediaNs + (jitterMs * 1_000_000).toLong()
    }
}
