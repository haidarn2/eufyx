package dev.eufyfix.app.ui

import android.content.Intent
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
import dev.eufyfix.app.push.Alerts

private val KINDS = listOf(
    Triple("person", "People", Ic.person),
    Triple("ring", "Doorbell and alarms", Ic.doorbell),
    Triple("vehicle", "Vehicles", Ic.vehicle),
    Triple("pet", "Pets", Ic.pet),
    Triple("package", "Packages", Ic.`package`),
    Triple("motion", "Motion", Ic.motion),
    Triple("sound", "Sound", Ic.sound),
)

/** Settings → Notifications: on/off with the connection's state, what to notify about, which cameras, battery. */
@Composable
internal fun NotificationSettings(model: AppModel, modifier: Modifier) {
    val s = model.settings
    val context = LocalContext.current
    val activity = context as? MainActivity
    val state by Alerts.state.collectAsState()
    var enabled by remember { mutableStateOf(s.notifyEnabled) }
    // The permission prompt answers asynchronously: follow the setting as the state changes.
    LaunchedEffect(state) { enabled = s.notifyEnabled }
    var off by remember { mutableStateOf(s.notifyOffKinds) }
    var muted by remember { mutableStateOf(s.notifyMutedCameras) }
    val home by model.home.collectAsStateWithLifecycle()
    LifecycleResumeEffect(Unit) {
        enabled = s.notifyEnabled
        onPauseOrDispose {}
    }

    Section("Notifications", Ic.bell) {
        val status = when {
            !enabled -> "Get an alert when your cameras see something."
            state == Alerts.State.On -> "On."
            state == Alerts.State.NoPlayServices -> "This phone has no Google Play services, which alerts need."
            state == Alerts.State.Failed -> "Couldn't turn alerts on (${Alerts.lastError ?: "no answer"}). Trying again."
            else -> "On: setting up…"
        }
        Toggle(Ic.bell, "Event notifications", status, enabled) { on ->
            enabled = on
            activity?.setNotifications(on) ?: run { s.notifyEnabled = on; Alerts.sync(context) }
        }
    }
    if (enabled) {
        Section("Notify me about", Ic.filter) {
            KINDS.forEachIndexed { i, (key, label, icon) ->
                if (i > 0) Divider()
                Toggle(icon, label, null, key !in off) { on ->
                    off = if (on) off - key else off + key
                    s.notifyOffKinds = off
                }
            }
        }
        if (home.cameras.isNotEmpty()) Section("Cameras", Ic.cams) {
            home.cameras.forEachIndexed { i, cam ->
                if (i > 0) Divider()
                Toggle(Ic.cams, cam.name, null, cam.sn !in muted) { on ->
                    muted = if (on) muted - cam.sn else muted + cam.sn
                    s.notifyMutedCameras = muted
                }
            }
        }
    }
}
