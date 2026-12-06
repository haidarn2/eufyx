package dev.eufyfix.app.ui

import androidx.compose.ui.graphics.vector.ImageVector

/**
 * One way into a camera: a pill on its home card, a tab in its player. `tab` is where it goes: "live" / "playback"
 * (the player's tabs) or "events" (the Events page, filtered to the camera).
 */
data class CameraAction(val tab: String, val label: String, val icon: ImageVector, val primary: Boolean = false)

private val LIVE = CameraAction("live", "Live", Ic.live, primary = true)
private val PLAYBACK = CameraAction("playback", "Playback", Ic.history)
private val EVENTS_PAGE = CameraAction("events", "Events", Ic.bell)
/** A camera without 24/7: its player's playback is the day's events as clips, so it's called Events. */
private val CLIPS = CameraAction("playback", "Events", Ic.bell)

/**
 * The home card's buttons, always in the order Live · Playback · Events:
 *  - on, records 24/7: Live · Playback · Events (the Events page for this camera);
 *  - on, events only: Live · Events (the player's clip list);
 *  - off or offline: one button, Playback if it records 24/7, else Events.
 */
fun cardActions(on: Boolean, continuous: Boolean): List<CameraAction> = when {
    on && continuous -> listOf(LIVE, PLAYBACK, EVENTS_PAGE)
    on -> listOf(LIVE, CLIPS)
    continuous -> listOf(PLAYBACK)
    else -> listOf(CLIPS)
}

/**
 * The player's tabs: the same pills with the same names, plus the Events page for a 24/7 camera that's off (the
 * card keeps one button there). Live only while the camera is on, or while it's the tab showing.
 */
fun playerActions(on: Boolean, continuous: Boolean, showingLive: Boolean): List<CameraAction> =
    listOfNotNull(if (on || showingLive) LIVE else null) + if (continuous) listOf(PLAYBACK, EVENTS_PAGE) else listOf(CLIPS)
