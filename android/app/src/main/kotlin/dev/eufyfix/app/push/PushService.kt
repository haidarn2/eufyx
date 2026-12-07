package dev.eufyfix.app.push

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.graphics.BitmapFactory
import android.net.ConnectivityManager
import android.net.Network
import android.os.Build
import android.os.IBinder
import android.util.Log
import dev.eufyfix.app.MainActivity
import dev.eufyfix.app.R
import dev.eufyfix.app.Settings
import dev.eufyfix.app.backend.Backends
import dev.eufyfix.app.backend.KeystoreSessionStore
import dev.eufyfix.core.direct.push.PushDevice
import dev.eufyfix.core.direct.push.PushEvent
import dev.eufyfix.core.direct.push.PushReceiver
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withTimeoutOrNull

/**
 * Keeps the connection eufy's event pushes arrive on (Google's MCS, registered as eufy's own app) open while
 * notifications are on, and turns each event into a notification with its picture. A foreground service: Android
 * would otherwise close the connection soon after the app leaves the screen.
 */
class PushService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var receiver: PushReceiver? = null
    private var netCallback: ConnectivityManager.NetworkCallback? = null
    private lateinit var settings: Settings

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        settings = Settings(this)
        createChannels(this)
        // Android needs a notification to keep a foreground service, and an app can't hide it (a channel created
        // blocked is turned back on). The user can: Settings → Notifications has a "Hide" shortcut to the switch.
        val n = Notification.Builder(this, CH_SERVICE)
            .setSmallIcon(R.drawable.ic_stat_eufy)
            .setContentTitle("eufyX")
            .setContentText("Event alerts are on")
            .setContentIntent(openApp(this, null, null, 0))
            .build()
        if (Build.VERSION.SDK_INT >= 34) startForeground(ID_SERVICE, n, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
        else startForeground(ID_SERVICE, n)

        // Push payloads carry camera and people's names: logged only in a debuggable build.
        val debuggable = applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0
        val log: (String) -> Unit = { if (debuggable) Log.d("eufy-push", it) }
        val r = PushReceiver(
            Backends.sessionStore(this),
            KeystoreSessionStore(applicationContext, "push.bin"),
            log,
            onConnected = { _connected.value = it },
        ) { e, d -> scope.launch { notify(e, d) } }
        receiver = r
        r.start()

        // A new network means the old MCS socket is dead: reconnect at once rather than after a timeout.
        val cm = getSystemService(ConnectivityManager::class.java)
        val cb = object : ConnectivityManager.NetworkCallback() {
            private var current: Network? = null
            override fun onAvailable(network: Network) {
                if (current != null && current != network) r.networkChanged()
                current = network
            }
        }
        runCatching { cm.registerDefaultNetworkCallback(cb) }.onSuccess { netCallback = cb }
        running.value = true
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int = START_STICKY

    override fun onDestroy() {
        running.value = false
        _connected.value = false
        netCallback?.let { runCatching { getSystemService(ConnectivityManager::class.java).unregisterNetworkCallback(it) } }
        receiver?.stop()
        scope.cancel()
        super.onDestroy()
    }

    private suspend fun notify(e: PushEvent, d: PushDevice?) {
        val sn = e.deviceSn ?: d?.sn
        // A lock locked / unlocked: the lock page and card show it at once (ui/LockScreen.kt).
        dev.eufyfix.app.ui.LockOverrides.fromPush(sn, e.code)
        if (!settings.notifyKind(e.kind)) return
        if (sn != null && sn in settings.notifyMutedCameras) return
        val name = d?.name ?: e.deviceName ?: "Camera"
        // A recognised face: its name from the push, else from the HomeBase's roster the app saved.
        val who = (e.personName ?: People.name(this, e.personId))?.trim()?.takeIf { it.isNotEmpty() && (e.personId != null || e.code == 3111) }
        // eufy's own phrasing: "<camera>: <who> has been spotted".
        val what = when (e.kind) {
            "person" -> when {
                who != null && People.isStranger(who) -> "A stranger has been spotted"
                who != null -> "$who has been spotted"
                else -> "Someone has been spotted"
            }
            "stranger" -> "A stranger has been spotted"
            "ring" -> "Someone is ringing the doorbell"
            "vehicle" -> "A vehicle has been spotted"
            "pet" -> "A pet has been spotted"
            "motion" -> "Motion has been detected"
            "sound" -> "Sound has been detected"
            "crying" -> "Crying has been detected"
            "package" -> "Package activity"
            "alarm" -> "The alarm went off"
            else -> e.body ?: "New event"
        }
        val text = "$name: $what"
        val channel = when (e.kind) { "person", "stranger", "ring", "alarm" -> CH_ALERTS; "motion", "sound" -> CH_MOTION; else -> CH_EVENTS }
        val id = (sn ?: "").hashCode() xor (e.sentMs / 1000).toInt()
        val atSec = e.sentMs / 1000
        val b = Notification.Builder(this, channel)
            .setSmallIcon(R.drawable.ic_stat_eufy)
            .setContentTitle(e.title?.takeIf { it.isNotBlank() } ?: "Eufy Security")
            .setContentText(text)
            .setWhen(e.sentMs).setShowWhen(true)
            .setAutoCancel(true)
            .setCategory(if (e.kind == "ring") Notification.CATEGORY_CALL else Notification.CATEGORY_EVENT)
            .setGroup("events")
            // (Request codes that can't meet: two events a second apart have ids one apart, and the second's intent
            // would replace the first's "Live".)
            .setContentIntent(openApp(this, sn, atSec, id * 2, record = e.recordId))
        if (sn != null) b.addAction(
            Notification.Action.Builder(null, "Live", openApp(this, sn, null, id * 2 + 1, live = true)).build(),
        )
        // The picture, when eufy sent one and it arrives quickly; otherwise the notification goes out without it.
        val pic = withTimeoutOrNull(6_000) { receiver?.picture(e, d) }
        val bmp = pic?.let { decodeForNotification(it) }
        if (bmp != null) {
            b.setLargeIcon(bmp)
            b.setStyle(Notification.BigPictureStyle().bigPicture(bmp).setSummaryText(text))
        }
        getSystemService(NotificationManager::class.java).notify(id, b.build())
    }

    /** A push picture can be a full-size 4K JPEG: decoded at about 1024 px wide, plenty for a notification. */
    private fun decodeForNotification(jpeg: ByteArray): android.graphics.Bitmap? = runCatching {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, o)
        var sample = 1
        while (o.outWidth / (sample * 2) >= 1024) sample *= 2
        BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, BitmapFactory.Options().apply { inSampleSize = sample })
    }.getOrNull()

    companion object {
        /** The foreground service's notification. A new id so the old "Watching for events" channel goes away. */
        const val CH_SERVICE = "background"
        private const val CH_SERVICE_OLD = "service"
        const val CH_ALERTS = "alerts"
        const val CH_EVENTS = "events"
        const val CH_MOTION = "motion"
        private const val ID_SERVICE = 1

        val running = MutableStateFlow(false)
        private val _connected = MutableStateFlow(false)
        /** Whether the push connection to Google is up (for Settings). */
        val connected: StateFlow<Boolean> = _connected

        fun createChannels(c: Context) {
            val nm = c.getSystemService(NotificationManager::class.java)
            nm.createNotificationChannels(listOf(
                NotificationChannel(CH_ALERTS, "People and doorbell", NotificationManager.IMPORTANCE_HIGH).apply {
                    description = "Person and stranger detection, doorbell rings, alarms"
                },
                NotificationChannel(CH_EVENTS, "Vehicles, pets and packages", NotificationManager.IMPORTANCE_DEFAULT),
                NotificationChannel(CH_MOTION, "Motion and sound", NotificationManager.IMPORTANCE_DEFAULT),
                NotificationChannel(CH_SERVICE, "Background connection", NotificationManager.IMPORTANCE_MIN).apply {
                    description = "Shown by Android while alerts are on. Turn it off to hide it; alerts keep working."
                    setShowBadge(false)
                },
            ))
            // The old, visible "Watching for events" channel.
            runCatching { nm.deleteNotificationChannel(CH_SERVICE_OLD) }
        }

        /** Whether the user still sees the service's notification (they haven't turned its channel off). */
        fun backgroundNotificationShown(c: Context): Boolean {
            val nm = c.getSystemService(NotificationManager::class.java)
            if (!nm.areNotificationsEnabled()) return false
            return (nm.getNotificationChannel(CH_SERVICE)?.importance ?: NotificationManager.IMPORTANCE_MIN) != NotificationManager.IMPORTANCE_NONE
        }

        /** Start (or stop) the service to match the setting. */
        fun sync(c: Context) {
            val s = Settings(c)
            val i = Intent(c, PushService::class.java)
            if (s.notifyEnabled) runCatching { c.startForegroundService(i) }.onFailure { Log.w("eufy-push", "start failed: ${it.message}") }
            else c.stopService(i)
        }

        /** Sign-out: stop and forget the Google registration. */
        fun forget(c: Context) {
            c.stopService(Intent(c, PushService::class.java))
            KeystoreSessionStore(c.applicationContext, "push.bin").clear()
        }

        private fun openApp(c: Context, sn: String?, atSec: Long?, code: Int, live: Boolean = false, record: String? = null): PendingIntent {
            val i = Intent(c, MainActivity::class.java).apply {
                flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
                if (sn != null) putExtra(MainActivity.EXTRA_SN, sn)
                if (atSec != null) putExtra(MainActivity.EXTRA_AT, atSec)
                if (live) putExtra(MainActivity.EXTRA_LIVE, true)
                if (record != null) putExtra(MainActivity.EXTRA_RECORD, record)
            }
            return PendingIntent.getActivity(c, code, i, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
        }
    }
}
