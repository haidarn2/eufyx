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
            // Core logs name cameras, people and paths: only in a debuggable build.
            private val debuggable = applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0
            private val log: (String) -> Unit = { if (debuggable) Log.d("eufy-core", it) }
            override fun auth(store: SessionStore): EufyAuth = DirectAuth(store, log)
            override fun backend(store: SessionStore, remoteKeys: SessionStore): EufyBackend = DirectBackend(store, log, remoteKeys = remoteKeys)
        }
        // Each P2P session stays on the network it was opened on (so a stream can play on while its replacement
        // connects over a new network after a switch).
        val cm = getSystemService(android.net.ConnectivityManager::class.java)
        dev.eufyfix.core.direct.NetworkBinder.bind = { s -> cm?.activeNetwork?.bindSocket(s) }
        dev.eufyfix.core.direct.NetworkBinder.cellular = {
            val caps = cm?.activeNetwork?.let { cm.getNetworkCapabilities(it) }
            caps != null && caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_CELLULAR) &&
                !caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_WIFI) && !caps.hasTransport(android.net.NetworkCapabilities.TRANSPORT_ETHERNET)
        }
        watchMainThread()
    }

    /**
     * Logs what the UI thread is doing whenever it's stuck for more than 700 ms (`adb logcat -s eufy-app`),
     * so a freeze reports its own cause. A ping every 250 ms; costs nothing while things are fine.
     */
    private fun watchMainThread() {
        val main = android.os.Handler(android.os.Looper.getMainLooper())
        Thread({
            var pending = 0L // when the outstanding ping was posted
            val answered = java.util.concurrent.atomic.AtomicBoolean(true)
            var reported = false
            while (true) {
                try { Thread.sleep(250) } catch (_: InterruptedException) { return@Thread }
                val now = android.os.SystemClock.uptimeMillis()
                if (answered.getAndSet(false)) {
                    pending = now
                    reported = false
                    main.post { answered.set(true) }
                } else {
                    if (!reported && now - pending > 700) {
                        reported = true
                        val stack = android.os.Looper.getMainLooper().thread.stackTrace.take(25).joinToString("\n  at ")
                        Log.w("eufy-app", "UI thread blocked ${now - pending} ms:\n  at $stack")
                    }
                }
            }
        }, "ui-watchdog").apply { isDaemon = true; priority = Thread.MIN_PRIORITY }.start()
    }
}
