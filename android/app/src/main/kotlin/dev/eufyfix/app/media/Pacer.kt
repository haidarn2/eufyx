package dev.eufyfix.app.media

/**
 * Maps a stream's timestamps to presentation times on this device's monotonic clock, with an adaptive
 * jitter buffer: the same scheme as the web player's FramePlayer.
 *
 * Each frame's lateness is how far behind the earliest-ever mapping it arrived. The buffer delay tracks the
 * 95th percentile of recent lateness (+30 ms), rising fast and decaying slowly, so a clean link runs with
 * ~60 ms of delay and a Wi-Fi hiccup buys more slack only while it's needed.
 *
 * `speed` divides timestamp deltas (24/7 playback at 2x arrives with 2 s of footage per second).
 * Not thread safe: call from one thread.
 */
class Pacer {
    private var baseNs = Long.MIN_VALUE // presentation(ts) = baseNs + ts / speed + jitter
    private var anchorTs = 0L
    private var speed = 1.0
    private val lateness = LongArray(120)
    private var lateCount = 0
    private var lateIdx = 0
    private val scratch = LongArray(120)
    var jitterMs = 120.0
        private set

    fun reset(newSpeed: Double = speed) {
        baseNs = Long.MIN_VALUE
        speed = newSpeed
        lateCount = 0
        lateIdx = 0
    }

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
        lateness[lateIdx] = late
        lateIdx = (lateIdx + 1) % lateness.size
        if (lateCount < lateness.size) lateCount++
        if (lateCount > 10) {
            System.arraycopy(lateness, 0, scratch, 0, lateCount)
            java.util.Arrays.sort(scratch, 0, lateCount)
            val p95 = scratch[(lateCount * 0.95).toInt().coerceAtMost(lateCount - 1)] / 1_000_000.0
            val target = (p95 + 30).coerceIn(60.0, 1500.0)
            jitterMs += (target - jitterMs) * (if (target > jitterMs) 0.2 else 0.01)
        }
        return baseNs + mediaNs + (jitterMs * 1_000_000).toLong()
    }
}
