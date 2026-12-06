package dev.eufyfix.app.ui

import androidx.compose.ui.graphics.vector.ImageVector

/**
 * One way into a camera: a pill on its home card (or a button in its player). `tab` is where it goes: "live" /
 * "playback" (the player: one view whose right edge is live, opened at the live edge or ~10 minutes back) or
 * "events" (the Events page, filtered to the camera).
 */
data class CameraAction(val tab: String, val label: String, val icon: ImageVector, val primary: Boolean = false)

private val LIVE = CameraAction("live", "Live", Ic.live, primary = true)
private val PLAYBACK = CameraAction("playback", "Playback", Ic.history)
private val EVENTS_PAGE = CameraAction("events", "Events", Ic.bell)
/** A camera without 24/7: the player opened on its latest clip (the day's events, with live at the end). */
private val CLIPS = CameraAction("playback", "Events", Ic.bell)

/**
 * The home card's buttons, always in the order Live · Playback · Events. Live and Playback open the same view at
 * different places (the live edge; ~10 minutes back):
 *  - on, records 24/7: Live · Playback · Events (the Events page for this camera);
 *  - on, events only: Live · Events (the player on the latest clip);
 *  - off or offline: one button, Playback if it records 24/7, else Events.
 */
fun cardActions(on: Boolean, continuous: Boolean): List<CameraAction> = when {
    on && continuous -> listOf(LIVE, PLAYBACK, EVENTS_PAGE)
    on -> listOf(LIVE, CLIPS)
    continuous -> listOf(PLAYBACK)
    else -> listOf(CLIPS)
}

/**
 * The player's header: live and the recordings are one view (the timeline goes from one to the other), so the only
 * other place to go is the Events page for the camera.
 */
fun playerActions(): List<CameraAction> = listOf(EVENTS_PAGE)
