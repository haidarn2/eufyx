package dev.eufyfix.app

import android.app.Application
import android.util.Log
import dev.eufyfix.app.backend.DirectFactory
import dev.eufyfix.core.api.EufyAuth
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.SessionStore
import dev.eufyfix.core.direct.DirectAuth
import dev.eufyfix.core.direct.DirectBackend

class EufyFixApp : Application() {
    override fun onCreate() {
        super.onCreate()
        // The native backend (core module): eufy cloud + P2P straight to the HomeBase.
        DirectFactory.instance = object : DirectFactory {
            private val log: (String) -> Unit = { Log.d("eufy-core", it) }
            override fun auth(store: SessionStore): EufyAuth = DirectAuth(store, log)
            override fun backend(store: SessionStore): EufyBackend = DirectBackend(store, log)
        }
    }
}
