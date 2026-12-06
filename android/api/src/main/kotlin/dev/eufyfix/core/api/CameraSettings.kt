package dev.eufyfix.core.api

/**
 * One setting on a camera's page that can be changed there (motion detection, clip length, status light, …).
 *
 * [value] is what the HomeBase's param table says now (else eufy's cloud copy): 0/1 for a switch, the option's value
 * for a choice, a bitmask for flags (only the [options] bits are shown and changed). Null when neither reports it.
 */
data class CameraSetting(
    val key: String,
    /** "Detection" | "Recording" | "Indicators" | "Notifications". */
    val group: String,
    val label: String,
    val kind: Kind,
    val value: Int?,
    /** A choice's values, or the bits a flags setting shows. */
    val options: List<Option> = emptyList(),
    /** A line under the label (what it does). */
    val help: String? = null,
) {
    enum class Kind { SWITCH, CHOICE, FLAGS }
    data class Option(val value: Int, val label: String)

    /** A flags setting's bit as a switch. */
    fun has(bit: Int): Boolean = value != null && (value and bit) == bit
}

/** A camera's notifications are snoozed until [untilSec] (epoch seconds), for [minutes] from [startSec]. */
data class Snooze(val startSec: Long, val minutes: Int) {
    val untilSec: Long get() = startSec + minutes * 60L
}

/** What the camera page can show and change for one camera. */
data class CameraSettings(
    val settings: List<CameraSetting>,
    /** The active snooze, or null (none, or it has run out). */
    val snooze: Snooze?,
    /** Whether this camera can be snoozed from here. */
    val canSnooze: Boolean,
    /** Whether the Wi-Fi signal test is offered (the S4). */
    val signalTest: Boolean,
    /** Where the values came from: true = the HomeBase's param table, false = eufy's cloud copy. */
    val fromStation: Boolean,
)
