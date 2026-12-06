package dev.eufyfix.app.ui

import android.content.Intent
import android.net.Uri
import android.os.PowerManager
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.MainActivity
import dev.eufyfix.app.push.PushService

private val KINDS = listOf(
    Triple("person", "People", Ic.person),
    Triple("ring", "Doorbell and alarms", Ic.bell),
    Triple("vehicle", "Vehicles", Ic.vehicle),
    Triple("pet", "Pets", Ic.pet),
    Triple("package", "Packages", Ic.base),
    Triple("motion", "Motion", Ic.motion),
    Triple("sound", "Sound", Ic.sound),
)

/** Settings → Notifications: on/off with the connection's state, what to notify about, which cameras, battery. */
@Composable
internal fun NotificationSettings(model: AppModel, modifier: Modifier) {
    val s = model.settings
    val context = LocalContext.current
    val activity = context as? MainActivity
    val running by PushService.running.collectAsState()
    val connected by PushService.connected.collectAsState()
    var enabled by remember { mutableStateOf(s.notifyEnabled) }
    // The permission prompt answers asynchronously: follow the setting while the service starts/stops.
    LaunchedEffect(running) { enabled = s.notifyEnabled }
    var off by remember { mutableStateOf(s.notifyOffKinds) }
    var muted by remember { mutableStateOf(s.notifyMutedCameras) }
    val home by model.home.collectAsStateWithLifecycle()
    var unrestricted by remember { mutableStateOf(true) }
    var bgShown by remember { mutableStateOf(false) }
    LifecycleResumeEffect(Unit) {
        unrestricted = context.getSystemService(PowerManager::class.java).isIgnoringBatteryOptimizations(context.packageName)
        bgShown = PushService.backgroundNotificationShown(context)
        enabled = s.notifyEnabled
        onPauseOrDispose {}
    }

    Section("Notifications") {
        val status = when {
            !enabled -> "Get an alert when your cameras see something."
            connected -> "On: connected and listening for events."
            else -> "On: connecting…"
        }
        Toggle(Ic.bell, "Event notifications", status, enabled) { on ->
            enabled = on
            activity?.setNotifications(on) ?: run { s.notifyEnabled = on; PushService.sync(context) }
        }
        if (enabled && !unrestricted) {
            Divider()
            ActionRow(Ic.plug, C.warn, "Battery optimisation is on",
                "Android may delay or drop alerts while the phone sleeps. Allow unrestricted use for reliable alerts.", "Allow") {
                context.startActivity(Intent(android.provider.Settings.ACTION_REQUEST_IGNORE_BATTERY_OPTIMIZATIONS, Uri.parse("package:${context.packageName}")))
            }
        }
        // Android shows a notification for the always-on connection and only the user can hide it: this opens the
        // switch for it (turned off, alerts keep coming and the shade stays clear).
        if (enabled && bgShown) {
            Divider()
            ActionRow(Ic.bell, C.muted, "Hide the background notification",
                "Android shows one while alerts are on. Turn off \"Show notifications\" on the next screen; alerts keep working.", "Hide") {
                context.startActivity(Intent(android.provider.Settings.ACTION_CHANNEL_NOTIFICATION_SETTINGS)
                    .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE, context.packageName)
                    .putExtra(android.provider.Settings.EXTRA_CHANNEL_ID, PushService.CH_SERVICE))
            }
        }
    }
    if (enabled) {
        Section("Notify me about") {
            KINDS.forEachIndexed { i, (key, label, icon) ->
                if (i > 0) Divider()
                Toggle(icon, label, null, key !in off) { on ->
                    off = if (on) off - key else off + key
                    s.notifyOffKinds = off
                }
            }
        }
        if (home.cameras.isNotEmpty()) Section("Cameras") {
            home.cameras.forEachIndexed { i, cam ->
                if (i > 0) Divider()
                Toggle(Ic.camera, cam.name, null, cam.sn !in muted) { on ->
                    muted = if (on) muted - cam.sn else muted + cam.sn
                    s.notifyMutedCameras = muted
                }
            }
        }
    }
}

@Composable
private fun ActionRow(icon: androidx.compose.ui.graphics.vector.ImageVector, tint: Color, title: String, body: String, action: String, onClick: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(20.dp))
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(title, color = C.text, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            Text(body, color = C.muted, fontSize = 12.5.sp)
        }
        Spacer(Modifier.width(10.dp))
        Text(
            action, color = Color.White, fontWeight = FontWeight.SemiBold, fontSize = 13.sp,
            modifier = Modifier.clip(RoundedCornerShape(10.dp)).background(C.accent).clickable { runCatching(onClick) }
                .padding(horizontal = 14.dp, vertical = 8.dp),
        )
    }
}
