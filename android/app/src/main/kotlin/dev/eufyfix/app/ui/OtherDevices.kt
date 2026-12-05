package dev.eufyfix.app.ui

import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind

/**
 * The home screen's "Other devices" order: as arranged by dragging (saved serials first, in that order), then
 * HomeBases, then the other kinds, then by name. So with nothing arranged yet the HomeBases are on top, and
 * devices added later go after the arranged ones.
 */
internal fun sortOthers(devices: List<Device>, order: List<String>): List<Device> =
    devices.sortedWith(
        compareBy<Device>(
            { order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } },
            { kindRank(it.kind) },
            { it.name.lowercase() },
        ),
    )

private fun kindRank(k: DeviceKind) = when (k) {
    DeviceKind.HOMEBASE -> 0
    DeviceKind.LOCK -> 1
    DeviceKind.OTHER -> 2
    DeviceKind.CAMERA -> 3
}
