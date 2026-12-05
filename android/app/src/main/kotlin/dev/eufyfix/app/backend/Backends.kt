package dev.eufyfix.app.backend

import dev.eufyfix.app.Settings
import dev.eufyfix.core.api.EufyBackend

object Backends {
    /** Whether the native backend is built in yet. */
    const val directAvailable = false

    fun create(settings: Settings): EufyBackend = when {
        // "direct" is wired up once the native core lands (dev.eufyfix.core.direct.DirectBackend).
        else -> ServerBackend(settings.serverUrl)
    }
}
