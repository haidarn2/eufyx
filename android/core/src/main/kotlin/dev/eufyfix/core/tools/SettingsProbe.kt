package dev.eufyfix.core.tools

import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.DirectBackend
import kotlinx.coroutines.runBlocking

/**
 * Read-only checks of the camera settings page against the real HomeBase (`research p2 settings <sn…> [fresh]`,
 * `research p2 signal <sn>`): what the page would show, from the station table or the cloud copy, and the S4's
 * Wi-Fi signal test. Never writes a setting, a snooze or anything to the cloud. Serials are printed masked.
 */
internal object SettingsProbe {
    private val t0 = System.currentTimeMillis()
    private fun out(s: String) = println("%7d  %s".format(System.currentTimeMillis() - t0, s))
    private fun mask(sn: String) = sn.take(5) + "…" + sn.takeLast(2)

    fun run(store: SessionStore, args: List<String>) {
        val b = DirectBackend(store)
        try {
            runBlocking {
                b.devices()
                when (args[0]) {
                    "settings" -> {
                        val fresh = args.lastOrNull() == "fresh"
                        for (sn in args.drop(1).filter { it != "fresh" }) {
                            val s = b.cameraSettings(sn, fresh)
                            if (s == null) { out("${mask(sn)}: no settings page"); continue }
                            out("${mask(sn)}: from ${if (s.fromStation) "the station table" else "the cloud copy"}, snooze ${s.snooze ?: "none"}, canSnooze ${s.canSnooze}, signal test ${s.signalTest}")
                            for (x in s.settings) out("   [${x.group}] ${x.key} = ${x.value}" + if (x.kind == dev.eufyfix.core.api.CameraSetting.Kind.FLAGS) " (" + x.options.joinToString(", ") { "${it.label} ${if (x.has(it.value)) "on" else "off"}" } + ")" else x.options.firstOrNull { it.value == x.value }?.let { " (${it.label})" } ?: "")
                        }
                        // A fresh table on demand (the SDK's own read-only query), once.
                        if (!fresh) args.getOrNull(1)?.let { sn -> out("fresh table: ${b.cameraSettings(sn, true)?.settings?.size} settings") }
                    }
                    "signal" -> {
                        val sn = args[1]
                        val v = b.wifiSignalTest(sn) { out("${mask(sn)} first answer: $it dBm") }
                        out("${mask(sn)} measured: $v dBm")
                    }
                }
            }
        } finally {
            b.close()
        }
    }
}
