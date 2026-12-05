package dev.eufyfix.app.backend

import android.content.Context
import dev.eufyfix.app.Settings
import dev.eufyfix.core.api.EufyAuth
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.SessionStore

/** How the native backend is made; supplied by the native core (see [DirectFactory.instance]). */
interface DirectFactory {
    fun auth(store: SessionStore): EufyAuth
    fun backend(store: SessionStore): EufyBackend

    companion object {
        /** Set once the native core is linked in (dev.eufyfix.app.backend.DirectWiring). */
        var instance: DirectFactory? = null
    }
}

object Backends {
    val directAvailable: Boolean get() = DirectFactory.instance != null

    fun sessionStore(context: Context): SessionStore = KeystoreSessionStore(context.applicationContext)

    fun create(context: Context, settings: Settings): EufyBackend {
        val direct = DirectFactory.instance
        return if (settings.mode == "direct" && direct != null) direct.backend(sessionStore(context)) else ServerBackend(settings.serverUrl)
    }

    fun auth(context: Context): EufyAuth? = DirectFactory.instance?.auth(sessionStore(context))
}
