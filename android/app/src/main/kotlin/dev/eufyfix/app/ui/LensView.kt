package dev.eufyfix.app.ui

import dev.eufyfix.core.api.Lens

/**
 * How a dual-lens camera's picture is laid out, from the lens choice ("both" | "wide" | "ptz" | "pip" | "pipptz", see
 * [Lens]) and the decoded frame's size. Driven by the frame, not the request: a stacked frame (wide over PTZ: 24/7
 * footage, clips, a live "both", or the recording keyframe a live start can open with) is cropped by the choice; a
 * 16:9 frame is what the camera sent for a one-lens or picture-in-picture start, shown whole.
 */
object LensView {
    fun stacked(w: Int, h: Int) = w > 0 && h > w * 0.9f

    /** The lens to crop a stacked frame by: picture-in-picture shows both there. */
    fun cropLens(lens: String) = if (lens == Lens.PIP_WIDE.id || lens == Lens.PIP_PTZ.id) Lens.BOTH.id else lens

    /** Rows of the frame on screen: half of a stacked frame when one lens of it is shown. */
    fun shownHeight(lens: String, w: Int, h: Int): Float =
        if (stacked(w, h) && cropLens(lens) != Lens.BOTH.id) h / 2f else h.toFloat()

    /**
     * Where the wide lens is in what's shown (for aiming at a point on it): stacked frames as cropped; a one-lens
     * picture only if it's the wide one; picture-in-picture only with the wide lens as the main picture (its inset,
     * [Lens.PIP_INSET], is the PTZ lens: not aimable). Unknown otherwise (e.g. "both" not stacked yet): no aim.
     */
    fun wideVisible(lens: String, w: Int, h: Int): Boolean =
        if (stacked(w, h)) cropLens(lens) != Lens.PTZ.id else lens == Lens.WIDE.id || lens == Lens.PIP_WIDE.id

    /** The PTZ lens is on screen (its zoom control shows). */
    fun ptzVisible(lens: String, w: Int, h: Int): Boolean =
        if (stacked(w, h)) cropLens(lens) != Lens.WIDE.id else Lens.of(lens).showsPtz

    /** A point (0..1 of the wide lens's rectangle on screen) that is really the wide lens (not the PiP inset). */
    fun aimable(lens: String, w: Int, h: Int, x: Float, y: Float): Boolean {
        if (!wideVisible(lens, w, h)) return false
        if (!stacked(w, h) && lens == Lens.PIP_WIDE.id) {
            val r = Lens.PIP_INSET
            if (x >= r[0] && x <= r[2] && y >= r[1] && y <= r[3]) return false
        }
        return true
    }
}
