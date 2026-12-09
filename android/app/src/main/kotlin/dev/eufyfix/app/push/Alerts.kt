package dev.eufyfix.app.push

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.graphics.BitmapFactory
import android.os.Build
import android.os.Bundle
import android.util.Log
import com.google.android.gms.cloudmessaging.CloudMessage
import com.google.android.gms.cloudmessaging.CloudMessagingReceiver
import com.google.android.gms.cloudmessaging.Rpc
import com.google.android.gms.tasks.Tasks
import dev.eufyfix.app.MainActivity
import dev.eufyfix.app.R
import dev.eufyfix.app.Settings
import dev.eufyfix.app.backend.Backends
import dev.eufyfix.app.backend.KeystoreSessionStore
import dev.eufyfix.core.direct.push.EufyFirebase
import dev.eufyfix.core.direct.push.PushDevice
import dev.eufyfix.core.direct.push.PushEvent
import dev.eufyfix.core.direct.push.PushException
import dev.eufyfix.core.direct.push.PushMessage
import dev.eufyfix.core.direct.push.PushReceiver
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull
import java.util.concurrent.TimeUnit

/**
 * Event notifications, delivered by the phone's own Google service (as for the eufy app; no connection of our own,
 * so nothing runs in the background and no notification is pinned). The phone registers for eufy's sender id with
 * a Firebase installation in eufy's project, eufy is given that token, and each push reaches [GmsReceiver], which
 * turns it into a notification (text only, or with the event's picture: Settings.notifyPicture).
 */
object Alerts {
    enum class State { Off, Starting, On, NoPlayServices, Failed }

    private const val TAG = "eufy-push"
    /** A token is asked for again after this long, or when the app's version changed (Google may drop it then). */
    private const val TOKEN_DAYS = 7L

    private val _state = MutableStateFlow(State.Off)
    val state: StateFlow<State> = _state
    @Volatile var lastError: String? = null
        private set

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private var job: Job? = null
    @Volatile private var handler: PushReceiver? = null

    // Push payloads carry camera and people's names: logged only in a debuggable build.
    private fun log(c: Context, msg: String) {
        if (c.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0) Log.d(TAG, msg)
    }

    private fun handler(c: Context): PushReceiver =
        handler ?: synchronized(this) { handler ?: PushReceiver(Backends.sessionStore(c)) { log(c, it) }.also { handler = it } }

    /** Match the setting: with notifications on, make sure eufy has this phone's token (sent again on each start). */
    fun sync(context: Context) {
        val c = context.applicationContext
        createChannels(c)
        val s = Settings(c)
        synchronized(this) {
            job?.cancel()
            if (!s.notifyEnabled) { _state.value = State.Off; return }
            _state.value = State.Starting
            job = scope.launch {
                var wait = 15_000L
                while (true) {
                    try {
                        val h = handler(c)
                        if (!h.signedIn) { _state.value = State.Off; return@launch } // sync runs again after sign-in
                        h.register(token(c))
                        lastError = null
                        _state.value = State.On
                        return@launch
                    } catch (e: CancellationException) {
                        throw e
                    } catch (e: NoPlayServices) {
                        _state.value = State.NoPlayServices
                        return@launch
                    } catch (e: Exception) {
                        log(c, "[push] start failed: ${e.message}; retrying in ${wait / 1000} s")
                        lastError = e.message
                        _state.value = State.Failed
                        delay(wait)
                        wait = minOf(wait * 2, 600_000L)
                    }
                }
            }
        }
    }

    /** Sign-out: forget the token (a new sign-in registers a new one). */
    fun forget(context: Context) {
        synchronized(this) { job?.cancel() }
        _state.value = State.Off
        prefs(context).edit().clear().apply()
    }

    /** A push from [GmsReceiver]: shown as a notification unless notifications are off or it's a duplicate. */
    suspend fun onPush(c: Context, m: PushMessage) {
        val h = handler(c)
        val (e, d) = h.accept(m) ?: return
        val sn = e.deviceSn ?: d?.sn
        // A lock locked / unlocked: the lock page and card show it at once (ui/LockScreen.kt).
        dev.eufyfix.app.ui.LockOverrides.fromPush(sn, e.code)
        if (!Settings(c).notifyEnabled) return
        notify(c, h, e, d)
    }

    private class NoPlayServices : Exception("this phone has no Google Play services")

    private fun prefs(c: Context) = c.applicationContext.getSharedPreferences("push", Context.MODE_PRIVATE)

    /** The token eufy should send to: the saved one while it's recent, else a new one from the phone's Google service. */
    private fun token(c: Context): String {
        val p = prefs(c)
        val ver = c.packageManager.getPackageInfo(c.packageName, 0).longVersionCode
        val saved = p.getString("token", null)
        if (saved != null && p.getLong("ver", -1) == ver && System.currentTimeMillis() - p.getLong("at", 0) < TimeUnit.DAYS.toMillis(TOKEN_DAYS)) return saved
        val t = newToken(c)
        p.edit().putString("token", t).putLong("at", System.currentTimeMillis()).putLong("ver", ver).apply()
        log(c, "[push] new token from Google Play services")
        return t
    }

    /** Ask the phone's Google service for a token for eufy's sender id (as Firebase's own client does). Blocking. */
    private fun newToken(c: Context): String {
        val pm = c.packageManager
        val gmsv = runCatching { pm.getPackageInfo("com.google.android.gms", 0).longVersionCode }.getOrNull() ?: throw NoPlayServices()
        val me = pm.getPackageInfo(c.packageName, 0)
        val (fid, fis) = EufyFirebase.install()
        val b = Bundle().apply {
            putString("scope", "*")
            putString("sender", EufyFirebase.SENDER_ID)
            putString("subtype", EufyFirebase.SENDER_ID)
            putString("gmp_app_id", EufyFirebase.APP_ID)
            putString("gmsv", gmsv.toString())
            putString("osv", Build.VERSION.SDK_INT.toString())
            putString("app_ver", me.longVersionCode.toString())
            putString("app_ver_name", me.versionName)
            putString("cliv", "fcm-24.1.0")
            putString("appid", fid)
            putString("Goog-Firebase-Installations-Auth", fis)
            putString("firebase-app-name-hash", "R1dAH9Ui7M-ynoznwBdw01tLxhI")
        }
        val res = Tasks.await(Rpc(c).send(b), 30, TimeUnit.SECONDS)
        return res.getString("registration_id")?.takeIf { it.isNotBlank() }
            ?: throw PushException("Google Play services refused: " + (res.getString("error") ?: res.keySet().joinToString()))
    }

    private suspend fun notify(c: Context, h: PushReceiver, e: PushEvent, d: PushDevice?) {
        val settings = Settings(c)
        val sn = e.deviceSn ?: d?.sn
        if (!settings.notifyKind(e.kind)) return
        if (sn != null && sn in settings.notifyMutedCameras) return
        val name = d?.name ?: e.deviceName ?: "Camera"
        // A recognised face: its name from the push, else from the HomeBase's roster the app saved.
        val who = (e.personName ?: People.name(c, e.personId))?.trim()?.takeIf { it.isNotEmpty() && (e.personId != null || e.code == 3111) }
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
        val b = Notification.Builder(c, channel)
            .setSmallIcon(R.drawable.ic_stat_eufy)
            .setContentTitle(e.title?.takeIf { it.isNotBlank() } ?: "Eufy Security")
            .setContentText(text)
            .setWhen(e.sentMs).setShowWhen(true)
            .setAutoCancel(true)
            .setCategory(if (e.kind == "ring") Notification.CATEGORY_CALL else Notification.CATEGORY_EVENT)
            .setGroup("events")
            // (Request codes that can't meet: two events a second apart have ids one apart, and the second's intent
            // would replace the first's "Live".)
            .setContentIntent(openApp(c, sn, atSec, id * 2, record = e.recordId, path = e.filePath))
        if (sn != null) b.addAction(
            Notification.Action.Builder(null, "Live", openApp(c, sn, null, id * 2 + 1, live = true)).build(),
        )
        // With pictures chosen: the picture, when eufy sent one and it arrives quickly; otherwise the notification
        // goes out without it. Text only: not fetched at all.
        val pic = if (settings.notifyPicture) withTimeoutOrNull(6_000) { h.picture(e, d) } else null
        val bmp = pic?.let { decodeForNotification(it) }
        if (bmp != null) {
            b.setLargeIcon(bmp)
            b.setStyle(Notification.BigPictureStyle().bigPicture(bmp).setSummaryText(text))
        }
        c.getSystemService(NotificationManager::class.java).notify(id, b.build())
    }

    /** A push picture can be a full-size 4K JPEG: decoded at about 1024 px wide, plenty for a notification. */
    private fun decodeForNotification(jpeg: ByteArray): android.graphics.Bitmap? = runCatching {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, o)
        var sample = 1
        while (o.outWidth / (sample * 2) >= 1024) sample *= 2
        BitmapFactory.decodeByteArray(jpeg, 0, jpeg.size, BitmapFactory.Options().apply { inSampleSize = sample })
    }.getOrNull()

    const val CH_ALERTS = "alerts"
    const val CH_EVENTS = "events"
    const val CH_MOTION = "motion"

    fun createChannels(c: Context) {
        val nm = c.getSystemService(NotificationManager::class.java)
        nm.createNotificationChannels(listOf(
            NotificationChannel(CH_ALERTS, "People and doorbell", NotificationManager.IMPORTANCE_HIGH).apply {
                description = "Person and stranger detection, doorbell rings, alarms"
            },
            NotificationChannel(CH_EVENTS, "Vehicles, pets and packages", NotificationManager.IMPORTANCE_DEFAULT),
            NotificationChannel(CH_MOTION, "Motion and sound", NotificationManager.IMPORTANCE_DEFAULT),
        ))
        // The old always-on connection's channels, and its saved Google registration.
        for (old in listOf("background", "service")) runCatching { nm.deleteNotificationChannel(old) }
        runCatching { KeystoreSessionStore(c.applicationContext, "push.bin").clear() }
    }

    private fun openApp(c: Context, sn: String?, atSec: Long?, code: Int, live: Boolean = false, record: String? = null, path: String? = null): PendingIntent {
        val i = Intent(c, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP
            if (sn != null) putExtra(MainActivity.EXTRA_SN, sn)
            if (atSec != null) putExtra(MainActivity.EXTRA_AT, atSec)
            if (live) putExtra(MainActivity.EXTRA_LIVE, true)
            if (record != null) putExtra(MainActivity.EXTRA_RECORD, record)
            if (path != null) putExtra(MainActivity.EXTRA_PATH, path)
        }
        return PendingIntent.getActivity(c, code, i, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE)
    }
}

/** eufy's pushes, delivered by the phone's Google service (even while the app isn't running). */
class GmsReceiver : CloudMessagingReceiver() {
    override fun onMessageReceive(context: Context, message: CloudMessage): Int {
        val m = PushMessage(message.data, message.messageId, message.sentTime.takeIf { it > 0 })
        // This runs off the main thread with the broadcast held open: finish (picture included) before returning.
        runBlocking { withTimeoutOrNull(9_000) { Alerts.onPush(context.applicationContext, m) } }
        return -1 // Activity.RESULT_OK
    }
}
