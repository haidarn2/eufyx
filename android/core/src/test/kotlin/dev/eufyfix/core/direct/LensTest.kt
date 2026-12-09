package dev.eufyfix.core.direct

import dev.eufyfix.core.api.Lens
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class LensTest {
    @Test
    fun startFieldsAsMeasured() {
        // research/probes-2.md §1: the exact start fields per view.
        assertEquals("{}", jsonString(LiveStream.lensFields(Lens.BOTH)))
        assertEquals("""{"camera_type":0,"stitch_mode":1,"chn_list":[{"sensor":0,"cameraType":0}]}""", jsonString(LiveStream.lensFields(Lens.WIDE)))
        assertEquals("""{"camera_type":1,"stitch_mode":1,"chn_list":[{"sensor":1,"cameraType":1}]}""", jsonString(LiveStream.lensFields(Lens.PTZ)))
        assertEquals("""{"stitch_mode":7,"station_video_type":2,"chn_list":[],"pip_cord":{"x1":650,"y1":650,"x2":1000,"y2":1000}}""", jsonString(LiveStream.lensFields(Lens.PIP_WIDE)))
        assertEquals("""{"stitch_mode":7,"station_video_type":0,"chn_list":[]}""", jsonString(LiveStream.lensFields(Lens.PIP_PTZ)))
    }

    @Test
    fun idsAndModels() {
        for (l in Lens.entries) assertEquals(l, Lens.of(l.id))
        assertEquals(Lens.BOTH, Lens.of(null))
        assertEquals(Lens.BOTH, Lens.of("nonsense"))
        assertTrue(LiveStream.isDualLens("T8172"))
        assertFalse(LiveStream.isDualLens("T8160"))
        assertFalse(LiveStream.isDualLens(null))
    }

    @Test
    fun stackedFrames() {
        assertTrue(LiveStream.stacked(1280, 1440))
        assertTrue(LiveStream.stacked(2688, 3040))
        assertTrue(LiveStream.stacked(1920, 2160))
        assertFalse(LiveStream.stacked(1280, 720))
        assertFalse(LiveStream.stacked(3840, 2160))
        assertFalse(LiveStream.stacked(0, 0))
    }

    @Test
    fun bothLensGate() {
        val wait = LiveStream.BOTH_WAIT_MS
        fun v(showing: Boolean, key: Boolean, w: Int, h: Int, waited: Long = 0) = LiveStream.bothVerdict(showing, key, w, h, waited)
        assertEquals(LiveStream.BothGate.HOLD, v(false, false, 1280, 1440)) // never from a P-frame
        assertEquals(LiveStream.BothGate.HOLD, v(false, true, 1280, 720)) // the remembered single lens
        assertEquals(LiveStream.BothGate.SHOW, v(false, true, 2688, 3040)) // the start's answer, stacked: shown at once
        assertEquals(LiveStream.BothGate.SHOW, v(false, true, 1920, 2160))
        // After a stacked keyframe: its P-frames are shown, a single-lens keyframe holds until the next stacked one.
        assertEquals(LiveStream.BothGate.SHOW, v(true, false, 2688, 3040))
        assertEquals(LiveStream.BothGate.HOLD, v(true, true, 1280, 720))
        assertEquals(LiveStream.BothGate.SHOW, v(true, true, 1280, 1440))
        // Past the wait: done, with whatever keyframe comes.
        assertEquals(LiveStream.BothGate.LATE, v(false, true, 1280, 720, wait))
        assertEquals(LiveStream.BothGate.OPEN, v(false, true, 1280, 1440, wait))
        assertEquals(LiveStream.BothGate.OPEN, v(true, false, 1280, 1440, wait))
        assertEquals(LiveStream.BothGate.HOLD, v(false, false, 1280, 720, wait))
    }
}
