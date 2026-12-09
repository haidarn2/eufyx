package dev.eufyfix.core.direct

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ContinuousPlaybackTest {
    @Test
    fun aSeekToWhereThePlayUnderWayGoesAsksNothingNew() {
        val t = 1_765_000_123_456L
        // The open asks for whole seconds (begin_time), and a hold-seek to the same time follows at once.
        assertTrue(ContinuousPlayback.feedGoesTo(t / 1000 * 1000, t))
        // A seek's own play starts 2 s early: a second seek anywhere in that pre-roll is the same place.
        assertTrue(ContinuousPlayback.feedGoesTo(t - 2_000, t))
        assertFalse(ContinuousPlayback.feedGoesTo(t - 2_001, t))
        // Before where the play starts: its first keyframe would be past the time asked for.
        assertFalse(ContinuousPlayback.feedGoesTo(t + 1, t))
    }
}
