package dev.eufyfix.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.Stable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.viewModelScope
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.ActivityZones
import dev.eufyfix.core.api.CameraSetting
import dev.eufyfix.core.api.CameraSettings
import dev.eufyfix.core.api.EufyBackend
import dev.eufyfix.core.api.Snooze
import dev.eufyfix.core.direct.scrubIds
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.launch
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/*
 * The camera page's settings (research/eufy-app-features.md 2.4, 3.6, 3.7): what the HomeBase's param table says the
 * camera is set to, grouped Detection · Recording · Indicators · Notifications, each one changeable; the notification
 * snooze; and the S4's Wi-Fi signal test (read-only). A change is sent to the HomeBase, waits for its confirmation,
 * and goes back to the old value (with the error under the row) when it fails. The backend also stores a confirmed
 * change in eufy's cloud copy, as the eufy app does.
 */

/** Snoozes known to the app (serial → the snooze in force, or null for none): the camera page and the home cards. */
object Snoozes {
    val bySn = mutableStateMapOf<String, Snooze?>()

    fun active(sn: String): Snooze? = bySn[sn]?.takeIf { it.untilSec > System.currentTimeMillis() / 1000 }

    /** Snooze (minutes > 0) or cancel (0), from the user's tap only. Runs in the app's scope: leaving the page keeps it. */
    fun set(scope: CoroutineScope, backend: EufyBackend, sn: String, minutes: Int, done: (Throwable?) -> Unit) {
        scope.launch {
            val err = try {
                bySn[sn] = backend.snooze(sn, minutes)
                null
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                android.util.Log.w("eufy-app", "snooze ${sn.takeLast(4)} failed: ${scrubIds(e.message ?: e.toString())}")
                e
            }
            done(err)
        }
    }

    /** The choices offered (minutes). */
    val CHOICES = listOf(15 to "15 minutes", 30 to "30 minutes", 60 to "1 hour", 120 to "2 hours", 360 to "6 hours", 720 to "12 hours")

    private val timeFmt: DateTimeFormatter = DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)

    fun untilText(s: Snooze): String {
        val t = Instant.ofEpochSecond(s.untilSec).atZone(ZoneId.systemDefault())
        val today = java.time.LocalDate.now()
        val day = when (t.toLocalDate()) { today -> ""; today.plusDays(1) -> " tomorrow"; else -> " " + t.toLocalDate().toString() }
        return "Snoozed until ${t.format(timeFmt)}$day"
    }
}

/** The page's state for one camera's settings; writes are optimistic and roll back on failure. */
@Stable
private class SettingsState(val model: AppModel, val sn: String) {
    var data by mutableStateOf<CameraSettings?>(null)
    var loading by mutableStateOf(true)
    var error by mutableStateOf<String?>(null)
    /** key → the value shown while its write is in flight. */
    val pending = mutableStateMapOf<String, Int>()
    /** key → why its last change failed. */
    val failed = mutableStateMapOf<String, String>()

    suspend fun load(fresh: Boolean) {
        loading = true
        try {
            val s = model.backend.cameraSettings(sn, fresh)
            data = s
            error = null
            if (s != null) Snoozes.bySn[sn] = s.snooze
        } catch (e: kotlinx.coroutines.CancellationException) {
            throw e
        } catch (e: Exception) {
            error = e.message ?: e.toString()
        } finally {
            loading = false
        }
    }

    fun shown(s: CameraSetting): Int? = pending[s.key] ?: s.value

    fun change(s: CameraSetting, value: Int) {
        if (s.key in pending || value == shown(s)) return
        pending[s.key] = value
        failed -= s.key
        model.viewModelScope.launch {
            try {
                model.backend.setCameraSetting(sn, s.key, value)
                // Confirmed: take the new value into the list (the backend's table has it too).
                data = data?.let { d -> d.copy(settings = d.settings.map { if (it.key == s.key) it.copy(value = value) else it }) }
            } catch (e: kotlinx.coroutines.CancellationException) {
                throw e
            } catch (e: Exception) {
                failed[s.key] = e.message ?: e.toString()
            } finally {
                pending -= s.key
            }
        }
    }
}

private val GROUPS = listOf("Detection", "Recording", "Video", "Indicators", "Notifications")

/**
 * The settings sections for the camera page (nothing when the backend offers none for this camera). The Detection
 * section also leads to the camera's activity zones ([onZones], ZonesScreen.kt) when it has them.
 */
@Composable
internal fun CameraSettingsSections(model: AppModel, sn: String, reload: Int, onZones: () -> Unit) {
    val st = remember(sn) { SettingsState(model, sn) }
    LaunchedEffect(sn, reload) { st.load(fresh = reload > 0) }
    var zones by remember(sn) { mutableStateOf<ActivityZones?>(null) }
    // After the settings: their read brings the HomeBase's table the zones come from.
    LaunchedEffect(sn, reload, st.data != null) { if (st.data != null) zones = runCatching { model.backend.activityZones(sn) }.getOrNull() }
    val d = st.data
    if (d == null) {
        if (st.loading) Section("Settings", Ic.settings) {
            Row(Modifier.fillMaxWidth().padding(14.dp), verticalAlignment = Alignment.CenterVertically) {
                CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.accent)
                Spacer(Modifier.width(10.dp))
                Text("Reading the camera's settings from the HomeBase…", color = C.muted, fontSize = 13.sp)
            }
        } else st.error?.let { Section("Settings", Ic.settings) { Text("Couldn't read the settings: $it", color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(14.dp)) } }
        return
    }
    for (g in GROUPS) {
        val items = d.settings.filter { it.group == g }
        val snooze = g == "Notifications" && d.canSnooze
        val z = zones.takeIf { g == "Detection" }
        if (items.isEmpty() && !snooze && z == null) continue
        Section(g, Ic.settingGroupIcon(g)) {
            if (snooze) SnoozeRow(model, sn)
            items.forEachIndexed { i, s ->
                if (i > 0 || snooze) RowDivider()
                SettingRow(st, s)
            }
            if (z != null) {
                if (items.isNotEmpty()) RowDivider()
                LabelledRow("Activity zones", "Where motion counts", onClick = onZones, icon = IcX.zone) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(zonesSummary(z), color = C.accent, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                        Icon(Ic.right, null, tint = C.muted, modifier = Modifier.size(16.dp))
                    }
                }
            }
        }
    }
    if (d.signalTest) Section("Wi-Fi", Ic.wifi) { SignalTestRow(model, sn) }
    Text(
        (if (d.fromStation) "Values from the HomeBase." else "Values from eufy's cloud copy (the HomeBase's own table hasn't arrived).") +
            " A change is sent to the camera through the HomeBase and kept in eufy's cloud too.",
        color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(start = 6.dp, top = 10.dp),
    )
}

@Composable
private fun SettingRow(st: SettingsState, s: CameraSetting) {
    val busy = s.key in st.pending
    val v = st.shown(s)
    val err = st.failed[s.key]
    Column(Modifier.fillMaxWidth()) {
        when (s.kind) {
            CameraSetting.Kind.SWITCH -> LabelledRow(s.label, s.help, onClick = if (busy || v == null) null else ({ st.change(s, if (v == 0) 1 else 0) }), icon = Ic.settingIcon(s.key), iconOn = v != null && v != 0) {
                if (busy) Spinner() else SettingSwitch(v != null && v != 0, enabled = v != null) { st.change(s, if (it) 1 else 0) }
            }
            CameraSetting.Kind.CHOICE -> ChoiceRow(s, v, busy) { st.change(s, it) }
            CameraSetting.Kind.FLAGS -> {
                LabelledRow(s.label, s.help, onClick = null, icon = Ic.settingIcon(s.key)) { if (busy) Spinner() }
                for (o in s.options) {
                    val on = v != null && (v and o.value) == o.value
                    LabelledRow(o.label, null, onClick = if (busy || v == null) null else ({ st.change(s, if (on) v and o.value.inv() else v or o.value) }), icon = Ic.settingOptionIcon(s.key, o.value), iconOn = on, indent = 16.dp) {
                        SettingSwitch(on, enabled = !busy && v != null) { st.change(s, if (it) (v ?: 0) or o.value else (v ?: 0) and o.value.inv()) }
                    }
                }
            }
        }
        if (err != null) Text("Not changed: $err", color = C.bad, fontSize = 12.5.sp, modifier = Modifier.padding(start = 42.dp, end = 14.dp, bottom = 10.dp))
    }
}

/**
 * A settings row: [icon] at the left (18 dp, like every settings icon; accent while a switch row is on, else muted), the
 * label and help, then [trailing]. An [indent]ed row (a flags option under its header) keeps the icon's slot when it
 * has none so the labels line up.
 */
@Composable
private fun LabelledRow(
    label: String, help: String?, onClick: (() -> Unit)?, icon: ImageVector? = null, iconOn: Boolean = false, indent: Dp = 0.dp,
    trailing: @Composable () -> Unit,
) {
    Row(
        Modifier.fillMaxWidth().let { if (onClick != null) it.clickable(onClick = onClick) else it }.padding(start = 14.dp + indent, end = 14.dp, top = 10.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null || indent > 0.dp) {
            if (icon != null) Icon(icon, null, tint = if (iconOn) C.accent else C.muted, modifier = Modifier.size(18.dp)) else Spacer(Modifier.width(18.dp))
            Spacer(Modifier.width(10.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(label, color = C.text, fontSize = 15.sp, fontWeight = FontWeight.Medium)
            if (help != null) Text(help, color = C.muted, fontSize = 12.5.sp)
        }
        Spacer(Modifier.width(10.dp))
        trailing()
    }
}

@Composable
private fun SettingSwitch(on: Boolean, enabled: Boolean, onChange: (Boolean) -> Unit) = Switch(
    on, onCheckedChange = onChange, enabled = enabled,
    colors = SwitchDefaults.colors(checkedThumbColor = Color.White, checkedTrackColor = C.accent, uncheckedThumbColor = C.muted, uncheckedTrackColor = C.panel2, uncheckedBorderColor = C.line),
)

@Composable
private fun Spinner() = Box(Modifier.size(48.dp, 32.dp), contentAlignment = Alignment.Center) {
    CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.accent)
}

@Composable
private fun ChoiceRow(s: CameraSetting, v: Int?, busy: Boolean, onPick: (Int) -> Unit) {
    var open by remember { mutableStateOf(false) }
    val current = s.options.firstOrNull { it.value == v }?.label ?: v?.toString() ?: "Unknown"
    Box {
        LabelledRow(s.label, s.help, onClick = if (busy) null else ({ open = true }), icon = Ic.settingIcon(s.key)) {
            if (busy) Spinner() else Row(verticalAlignment = Alignment.CenterVertically) {
                Text(current, color = C.accent, fontSize = 14.sp, fontWeight = FontWeight.Medium)
                Icon(Ic.down, null, tint = C.muted, modifier = Modifier.size(16.dp))
            }
        }
        DropdownMenu(open, onDismissRequest = { open = false }, containerColor = C.panel, modifier = Modifier.align(Alignment.TopEnd)) {
            for (o in s.options) DropdownMenuItem(
                text = { Text(o.label, color = if (o.value == v) C.accent else C.text) },
                onClick = { open = false; onPick(o.value) },
                trailingIcon = if (o.value == v) ({ Icon(Ic.check, null, tint = C.accent, modifier = Modifier.size(16.dp)) }) else null,
            )
        }
    }
}

// ---- snooze --------------------------------------------------------------------------------------------------

@Composable
private fun SnoozeRow(model: AppModel, sn: String) {
    var picking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var err by remember { mutableStateOf<String?>(null) }
    val active = Snoozes.active(sn)
    Column {
        LabelledRow(
            "Snooze notifications",
            active?.let { Snoozes.untilText(it) } ?: "Pause this camera's notifications for a while",
            onClick = if (busy || active != null) null else ({ picking = true }),
            icon = Ic.bellOff,
        ) {
            when {
                busy -> Spinner()
                active != null -> TextButton(onClick = {
                    busy = true; err = null
                    Snoozes.set(model.viewModelScope, model.backend, sn, 0) { e -> busy = false; err = e?.let { "Couldn't cancel the snooze: ${it.message ?: it}" } }
                }) { Text("Cancel snooze", color = C.accent) }
                else -> TextButton(onClick = { picking = true }) { Text("Snooze", color = C.accent) }
            }
        }
        err?.let { Text(it, color = C.bad, fontSize = 12.5.sp, modifier = Modifier.padding(start = 42.dp, end = 14.dp, bottom = 10.dp)) }
    }
    if (picking) SnoozeDialog(onDismiss = { picking = false }) { minutes ->
        picking = false
        busy = true; err = null
        Snoozes.set(model.viewModelScope, model.backend, sn, minutes) { e -> busy = false; err = e?.let { "Couldn't snooze: ${it.message ?: it}" } }
    }
}

/** How long to snooze for. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SnoozeDialog(onDismiss: () -> Unit, onPick: (Int) -> Unit) {
    AlertDialog(
        onDismissRequest = onDismiss,
        containerColor = C.panel,
        title = { Text("Snooze notifications", color = C.text) },
        text = {
            Column {
                Text("This camera won't send notifications for:", color = C.muted, fontSize = 13.sp)
                Spacer(Modifier.height(10.dp))
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                    for ((m, label) in Snoozes.CHOICES) {
                        val shape = RoundedCornerShape(50)
                        Text(
                            label, color = C.text, fontSize = 13.5.sp,
                            modifier = Modifier.clip(shape).background(C.panel2).border(1.dp, C.line, shape).clickable { onPick(m) }.padding(horizontal = 14.dp, vertical = 8.dp),
                        )
                    }
                }
            }
        },
        confirmButton = {},
        dismissButton = { TextButton(onClick = onDismiss) { Text("Close", color = C.muted) } },
    )
}

/** A small "snoozed" bell for the home card; tap: snooze or cancel. Shows nothing for a camera that can't be snoozed. */
@Composable
internal fun SnoozeButton(model: AppModel, sn: String) {
    var canSnooze by remember { mutableStateOf(false) }
    var picking by remember { mutableStateOf(false) }
    var asking by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    LaunchedEffect(sn) {
        runCatching { model.backend.cameraSettings(sn, false) }.getOrNull()?.let { canSnooze = it.canSnooze; Snoozes.bySn[sn] = it.snooze }
    }
    if (!canSnooze) return
    val active = Snoozes.active(sn)
    Box(
        Modifier.size(32.dp).clip(RoundedCornerShape(50)).clickable(enabled = !busy, onClickLabel = if (active != null) "Snoozed" else "Snooze") {
            if (active != null) asking = true else picking = true
        },
        contentAlignment = Alignment.Center,
    ) {
        if (busy) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = C.accent)
        else Icon(if (active != null) Ic.bellOff else Ic.bell, if (active != null) "Snoozed" else "Snooze", tint = if (active != null) C.warn else C.muted, modifier = Modifier.size(17.dp))
    }
    if (picking) SnoozeDialog(onDismiss = { picking = false }) { m ->
        picking = false
        busy = true
        Snoozes.set(model.viewModelScope, model.backend, sn, m) { busy = false }
    }
    if (asking && active != null) AlertDialog(
        onDismissRequest = { asking = false },
        containerColor = C.panel,
        title = { Text(Snoozes.untilText(active), color = C.text) },
        text = { Text("Notifications from this camera are paused.", color = C.muted, fontSize = 13.sp) },
        confirmButton = {
            TextButton(onClick = {
                asking = false
                busy = true
                Snoozes.set(model.viewModelScope, model.backend, sn, 0) { busy = false }
            }) { Text("Cancel snooze", color = C.accent) }
        },
        dismissButton = { TextButton(onClick = { asking = false }) { Text("Keep", color = C.muted) } },
    )
}

/**
 * Motion detection per camera as last read or set here: the home card's quick switch ([MotionButton]) and its
 * "Detection off" badge. Turning detection off stops events (clips and alerts) but leaves the camera on: live view
 * works and an S4 keeps recording 24/7.
 */
internal object Detections {
    val bySn = mutableStateMapOf<String, Boolean>()
    val busy = mutableStateMapOf<String, Boolean>()
}

/**
 * The home card's motion-detection switch, beside the snooze bell: one tap turns detection off (or back on) without
 * switching the camera off. Shows nothing until the camera's setting is known (or for one without it).
 */
@Composable
internal fun MotionButton(model: AppModel, sn: String) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    LaunchedEffect(sn) {
        if (Detections.busy[sn] == true) return@LaunchedEffect
        runCatching { model.backend.cameraSettings(sn, false) }.getOrNull()
            ?.settings?.firstOrNull { it.key == "motionDetection" }?.value
            ?.let { Detections.bySn[sn] = it != 0 }
    }
    val on = Detections.bySn[sn] ?: return
    val busy = Detections.busy[sn] == true
    Box(
        Modifier.size(32.dp).clip(RoundedCornerShape(50)).clickable(enabled = !busy, onClickLabel = if (on) "Turn motion detection off" else "Turn motion detection on") {
            val target = !on
            Detections.busy[sn] = true
            Detections.bySn[sn] = target // shown at once; put back if the HomeBase refuses
            model.viewModelScope.launch {
                try {
                    model.backend.setCameraSetting(sn, "motionDetection", if (target) 1 else 0)
                    haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.Confirm)
                } catch (e: kotlinx.coroutines.CancellationException) {
                    throw e
                } catch (e: Exception) {
                    Detections.bySn[sn] = on
                    haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.Reject)
                    android.widget.Toast.makeText(context, "Couldn't turn motion detection ${if (target) "on" else "off"}: ${e.message}", android.widget.Toast.LENGTH_LONG).show()
                } finally {
                    Detections.busy.remove(sn)
                }
            }
        },
        contentAlignment = Alignment.Center,
    ) {
        if (busy) CircularProgressIndicator(Modifier.size(14.dp), strokeWidth = 2.dp, color = C.accent)
        else Icon(if (on) Ic.walk else Ic.walkOff, if (on) "Motion detection on" else "Motion detection off", tint = if (on) C.muted else C.warn, modifier = Modifier.size(18.dp))
    }
}

// ---- Wi-Fi signal test (read-only) ------------------------------------------------------------------------

@Composable
private fun SignalTestRow(model: AppModel, sn: String) {
    var running by remember { mutableStateOf(false) }
    var first by remember { mutableStateOf<Int?>(null) }
    var result by remember { mutableStateOf<Int?>(null) }
    var err by remember { mutableStateOf<String?>(null) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    fun quality(r: Int) = when { r >= -50 -> "excellent"; r >= -60 -> "good"; r >= -70 -> "fair"; else -> "weak" }
    Column {
        LabelledRow(
            "Signal test",
            when {
                running -> "Measuring… (about 11 s)" + (first?.let { ", first reading $it dBm" } ?: "")
                result != null -> "${result} dBm (${quality(result!!)}), measured just now"
                else -> "Measures the camera's Wi-Fi signal (changes nothing)"
            },
            onClick = null,
            icon = Ic.wifi,
        ) {
            if (running) Spinner() else TextButton(onClick = {
                running = true; first = null; err = null
                scope.launch {
                    try {
                        result = model.backend.wifiSignalTest(sn) { v -> first = v }
                    } catch (e: kotlinx.coroutines.CancellationException) {
                        throw e
                    } catch (e: Exception) {
                        err = e.message ?: e.toString()
                    } finally {
                        running = false
                    }
                }
            }) { Text(if (result != null) "Test again" else "Test", color = C.accent) }
        }
        err?.let { Text("The test didn't finish: $it", color = C.bad, fontSize = 12.5.sp, modifier = Modifier.padding(start = 42.dp, end = 14.dp, bottom = 10.dp)) }
    }
}
