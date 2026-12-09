package dev.eufyfix.app.ui

import android.content.Context
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Switch
import androidx.compose.material3.SwitchDefaults
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.SheetValue
import androidx.compose.material3.rememberBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.lifecycle.viewModelScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.eufyfix.core.api.PtzOp
import dev.eufyfix.core.api.PtzPreset
import dev.eufyfix.core.api.PtzSettings
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * The PTZ pad's less common controls, one tap further (the web player's "more" panel): turn speed, auto-tracking and
 * bullet→PTZ linkage, calibration, cruising (auto-cruise, the route once, a 360° look), returning to the default
 * angle, and the saved views with their pictures (go, make home, delete).
 *
 * Nothing here is sent except on the user's tap; delete and calibrate ask first. Values shown: what the camera
 * reports in its params, else what was last set from this phone, else eufy's default.
 */
class PtzExtras(private val ctl: PlayerController, context: Context, private val scope: CoroutineScope) {
    private val prefs = context.applicationContext.getSharedPreferences("ptzExtras", Context.MODE_PRIVATE)
    private val sn get() = ctl.sn
    private val backend get() = ctl.model.backend

    var presets by mutableStateOf<List<PtzPreset>?>(null)
        private set
    /** Preset pictures by slot; a missing key = not asked yet, null = none / failed. */
    val pictures = mutableStateMapOf<Int, ImageBitmap?>()

    /** What to show for a slot now: its picture read here, else the pad's (saved last time, or read this visit). */
    fun picture(id: Int): ImageBitmap? = pictures[id] ?: ctl.presetPictures[id]
    var reported by mutableStateOf(PtzSettings())
        private set
    var loadError by mutableStateOf<String?>(null)
        private set
    /** What's under way ("calibrating", "making preset 2 home"…), or null. */
    var busy by mutableStateOf<String?>(null)
        private set
    var note by mutableStateOf<String?>(null)
        private set
    private var noteJob: Job? = null
    private var pictureJob: Job? = null

    fun say(text: String?) {
        note = text
        noteJob?.cancel()
        if (text != null) noteJob = scope.launch { delay(6_000); note = null }
    }

    // ---- values shown ----

    data class Shown<T>(val value: T, val source: String)

    private fun key(name: String) = "$sn.$name"
    private fun saved(name: String): Int? = if (prefs.contains(key(name))) prefs.getInt(key(name), 0) else null
    private fun save(name: String, v: Int) = prefs.edit().putInt(key(name), v).apply()

    private fun flag(reported: Boolean?, name: String, default: Boolean) =
        reported?.let { Shown(it, "camera") } ?: saved(name)?.let { Shown(it != 0, "set here") } ?: Shown(default, "default")

    val speed: Int? get() = reported.speed ?: saved("speed")
    val tracking get() = flag(reported.tracking, "tracking", true)
    val linkage get() = flag(reported.linkage, "linkage", false)
    val autoCruise get() = flag(reported.autoCruise, "autoCruise", false)
    val defaultAngle get() = flag(reported.defaultAngle, "defaultAngle", false)
    val idleSeconds: Int get() = reported.idleSeconds ?: saved("idle") ?: 60

    /** Local overrides shown at once (the camera's params refresh only with the device list). */
    private val local = mutableStateMapOf<String, Int>()

    fun shownFlag(name: String, s: Shown<Boolean>): Shown<Boolean> = local[name]?.let { Shown(it != 0, "set here") } ?: s

    // ---- loading (read-only) ----

    fun load() {
        scope.launch {
            reported = try { backend.ptzSettings(sn) } catch (e: CancellationException) { throw e } catch (_: Exception) { PtzSettings() }
        }
        refreshPresets()
    }

    fun refreshPresets() {
        scope.launch {
            try {
                presets = backend.ptzPresets(sn)
                loadError = null
                loadPictures()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                loadError = "Couldn't list the presets: ${e.message}"
            }
        }
    }

    /** One at a time (each is a query and a notify on the HomeBase session). */
    private fun loadPictures(force: Boolean = false) {
        pictureJob?.cancel()
        val want = presets.orEmpty().filter { it.enabled }.map { it.id }
        pictureJob = scope.launch {
            for (id in want) {
                if (!force && pictures.containsKey(id)) continue
                pictures[id] = try {
                    backend.presetPicture(sn, id)?.jpeg?.let { android.graphics.BitmapFactory.decodeByteArray(it, 0, it.size)?.asImageBitmap() }
                } catch (e: CancellationException) {
                    throw e
                } catch (_: Exception) {
                    null
                }
            }
        }
    }

    // ---- actions (only on the user's tap) ----

    private fun act(label: String?, op: PtzOp, then: () -> Unit = {}) {
        scope.launch {
            try {
                backend.ptz(sn, op)
                then()
                if (label != null) say(label)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say("${label?.substringBefore(':') ?: "PTZ"}: ${e.message}")
            }
        }
    }

    fun setSpeed(v: Int, label: String) = act("Turn speed: $label.", PtzOp.TurnSpeed(v)) { save("speed", v); local["speed"] = v }

    fun setFlag(name: String, on: Boolean) {
        val (label, op) = when (name) {
            "tracking" -> "Auto-tracking" to PtzOp.Tracking(on)
            "linkage" -> "Bullet → PTZ linkage" to PtzOp.Linkage(on)
            "autoCruise" -> "Auto-cruise" to PtzOp.AutoCruise(on)
            else -> "Return to the default angle" to PtzOp.DefaultAngle(on)
        }
        local[name] = if (on) 1 else 0 // shown at once; put back if the camera refuses
        scope.launch {
            try {
                backend.ptz(sn, op)
                save(name, if (on) 1 else 0)
                say("$label ${if (on) "on" else "off"}.")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                local.remove(name)
                say("$label: ${e.message}")
            }
        }
    }

    fun setIdle(seconds: Int) = act("Returns after ${idleLabel(seconds)} without moves.", PtzOp.DefaultAngleIdle(seconds)) { save("idle", seconds); local["idle"] = seconds }

    val shownIdle: Int get() = local["idle"] ?: idleSeconds
    val shownSpeed: Int? get() = local["speed"] ?: speed

    fun cruiseOnce() { if (!ctl.ptzLocked()) act("Playing the cruise route…", PtzOp.CruiseOnce) { ctl.markPtzAway(true) } }
    fun lookAround() { if (!ctl.ptzLocked()) act("Looking around…", PtzOp.LookAround) { ctl.markPtzAway(true) } }

    fun goTo(p: PtzPreset) = ctl.goToPreset(p.id)

    /** The camera makes home the preset it's parked on: go there (at its zoom), give it a moment, then set it. */
    fun makeHome(p: PtzPreset) {
        if (busy != null || ctl.ptzLocked()) return
        busy = "making preset ${p.id + 1} home"
        scope.launch {
            try {
                say("Moving to preset ${p.id + 1} to make it home…")
                val move = ctl.goToPreset(p.id)
                move?.join()
                // Only once the camera took the move: set after a move that failed (or with the player closed), home
                // would be wherever it stands.
                if (move == null || move.isCancelled || !ctl.presetMoved) {
                    say("Couldn't move to preset ${p.id + 1}: home is unchanged.")
                    return@launch
                }
                delay(4_000)
                backend.ptz(sn, PtzOp.SetHomePreset(p.id))
                ctl.markPtzAway(false) // parked on the new home
                say("Preset ${p.id + 1} is now home.")
                delay(1_500)
                refreshPresets()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say("Make home: ${e.message}")
            } finally {
                busy = null
            }
        }
    }

    fun delete(p: PtzPreset) {
        scope.launch {
            try {
                backend.ptz(sn, PtzOp.DeletePreset(p.id))
                say("Deleted preset ${p.id + 1}.")
                pictures.remove(p.id)
                delay(1_500)
                refreshPresets()
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say("Delete: ${e.message}")
            }
        }
    }

    /** Up to a minute; moves are held back meanwhile. */
    fun calibrate() {
        if (busy != null) return
        busy = "calibrating"
        ctl.lockPtz(75_000, "calibrating")
        say("Calibrating: the camera sweeps its motors for up to a minute…")
        scope.launch {
            try {
                val r = backend.calibratePtz(sn)
                say(if (r.done) "Calibration done (${r.ms / 1000} s)." else "Calibration finished with code ${r.code}.")
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                say("Calibration: ${e.message}")
            } finally {
                ctl.unlockPtz()
                busy = null
            }
        }
    }

    companion object {
        val SPEEDS = listOf(1 to "Slow", 3 to "Mid", 5 to "Fast")
        val IDLE = listOf(10, 20, 40, 60, 120, 300)
        fun idleLabel(s: Int) = if (s < 60) "$s s" else "${s / 60} min"
    }
}

/** A small round button on the open PTZ pad that opens [PtzMoreSheet]. */
@Composable
fun PtzMoreButton(modifier: Modifier = Modifier, onClick: () -> Unit) {
    Box(modifier.size(32.dp).clip(CircleShape).clickable(onClickLabel = "More pan and tilt controls", onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(IcX.sliders, "More pan and tilt controls", tint = Color(0xB3FFFFFF), modifier = Modifier.size(16.dp))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PtzMoreSheet(ctl: PlayerController, onDismiss: () -> Unit) {
    val context = LocalContext.current
    // The player's model's scope, not the sheet's: an action under way (make home, calibrate) finishes even if the
    // sheet is closed meanwhile.
    val x = remember(ctl.sn) { PtzExtras(ctl, context, ctl.model.viewModelScope) }
    LaunchedEffect(x) { x.load() }
    var confirmDelete by remember { mutableStateOf<PtzPreset?>(null) }
    var confirmCalibrate by remember { mutableStateOf(false) }
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberBottomSheetState(SheetValue.Hidden, setOf(SheetValue.Hidden, SheetValue.Expanded)),
        containerColor = C.panel,
        contentColor = C.text,
    ) {
        Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = 18.dp).padding(bottom = 18.dp).navigationBarsPadding(), verticalArrangement = Arrangement.spacedBy(16.dp)) {
            Text("Pan and tilt", fontWeight = FontWeight.SemiBold, fontSize = 17.sp, color = C.text)
            (x.note ?: x.busy?.let { "The camera is $it…" })?.let { Text(it, color = C.muted, fontSize = 13.sp) }

            PtzSection("Turn speed", Ic.gauge) {
                Segmented(PtzExtras.SPEEDS.map { it.first.toString() to it.second }, x.shownSpeed?.toString() ?: "", small = true) { v ->
                    PtzExtras.SPEEDS.firstOrNull { it.first.toString() == v }?.let { x.setSpeed(it.first, it.second) }
                }
            }

            // The S4's own controls: built from its plugin and measured on it alone.
            if (ctl.dualLens) {
                PtzSection("Tracking", Ic.track) {
                    PtzSwitchRow("Auto-tracking", "The PTZ lens follows a person it detects", x.shownFlag("tracking", x.tracking), Ic.track) { x.setFlag("tracking", it) }
                    PtzSwitchRow("Bullet → PTZ linkage", "The PTZ lens turns to what the wide lens detects", x.shownFlag("linkage", x.linkage), Ic.linkage) { x.setFlag("linkage", it) }
                    PtzActionRow(Ic.wrench, if (x.busy == "calibrating") "Calibrating…" else "Calibrate pan/tilt", "Re-homes the motors: the camera sweeps for up to a minute", busy = x.busy == "calibrating", enabled = x.busy == null) { confirmCalibrate = true }
                }

                PtzSection("Cruise", IcX.route) {
                    PtzSwitchRow("Auto-cruise", "Tours the saved views on its own", x.shownFlag("autoCruise", x.autoCruise), IcX.route) { x.setFlag("autoCruise", it) }
                    PtzActionRow(Ic.play, "Play the cruise route", "Visits each saved view once", enabled = x.busy == null) { x.cruiseOnce() }
                    PtzActionRow(IcX.rotate, "Look around 360°", "One full turn", enabled = x.busy == null) { x.lookAround() }
                }

                PtzSection("Return to the default angle", Ic.home) {
                    PtzSwitchRow("Return home when idle", "Goes back to the home view after a while without moves", x.shownFlag("defaultAngle", x.defaultAngle), Ic.home) { x.setFlag("defaultAngle", it) }
                    Segmented(PtzExtras.IDLE.map { it.toString() to PtzExtras.idleLabel(it) }, x.shownIdle.toString(), small = true) { v -> v.toIntOrNull()?.let { x.setIdle(it) } }
                }
            }

            PtzSection("Saved views", Ic.bookmark) {
                val list = x.presets
                when {
                    list == null && x.loadError == null -> Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.muted)
                        Spacer(Modifier.width(8.dp))
                        Text("Asking the camera…", color = C.muted, fontSize = 13.sp)
                    }
                    list == null -> Text(x.loadError ?: "", color = C.bad, fontSize = 13.sp)
                    list.none { it.enabled } -> Text("No saved views yet: hold a preset number on the pad to save one.", color = C.muted, fontSize = 13.sp)
                    else -> Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        for (p in list.filter { it.enabled }) PresetCard(x, p, onDelete = { confirmDelete = p })
                    }
                }
            }
        }
    }
    confirmDelete?.let { p ->
        AlertDialog(
            onDismissRequest = { confirmDelete = null },
            containerColor = C.panel,
            title = { Text("Delete preset ${p.id + 1}?", color = C.text) },
            text = { Text("The camera forgets this saved view${if (p.isDefault) " (it's the home view)" else ""}.", color = C.muted) },
            confirmButton = { TextButton(onClick = { confirmDelete = null; x.delete(p) }) { Text("Delete", color = C.bad) } },
            dismissButton = { TextButton(onClick = { confirmDelete = null }) { Text("Cancel", color = C.muted) } },
        )
    }
    if (confirmCalibrate) {
        AlertDialog(
            onDismissRequest = { confirmCalibrate = false },
            containerColor = C.panel,
            title = { Text("Calibrate pan/tilt?", color = C.text) },
            text = { Text("The camera sweeps its motors through their whole range for up to a minute, then settles.", color = C.muted) },
            confirmButton = { TextButton(onClick = { confirmCalibrate = false; x.calibrate() }) { Text("Calibrate", color = C.accent) } },
            dismissButton = { TextButton(onClick = { confirmCalibrate = false }) { Text("Cancel", color = C.muted) } },
        )
    }
}

@Composable
private fun PtzSection(title: String, icon: ImageVector? = null, content: @Composable () -> Unit) {
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) {
                Icon(icon, null, tint = C.muted, modifier = Modifier.size(18.dp))
                Spacer(Modifier.width(10.dp))
            }
            Text(title, color = C.muted, fontSize = 12.sp, fontWeight = FontWeight.Medium)
        }
        content()
    }
}

@Composable
private fun PtzSwitchRow(label: String, tip: String, s: PtzExtras.Shown<Boolean>, icon: ImageVector? = null, onChange: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable { onChange(!s.value) }.padding(vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
        if (icon != null) {
            // Where the action rows' icons sit (inside their 12 dp padding), so the labels line up.
            Spacer(Modifier.width(12.dp))
            Icon(icon, null, tint = if (s.value) C.accent else C.muted, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(10.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(label, color = C.text, fontSize = 14.sp)
            Text(tip + if (s.source == "default") " · showing eufy's default (the camera doesn't report it)" else "", color = C.muted, fontSize = 11.5.sp)
        }
        Spacer(Modifier.width(10.dp))
        Switch(
            s.value, onCheckedChange = onChange,
            colors = SwitchDefaults.colors(checkedThumbColor = Color.White, checkedTrackColor = C.accent, uncheckedThumbColor = C.muted, uncheckedTrackColor = C.panel2, uncheckedBorderColor = C.line),
        )
    }
}

@Composable
private fun PtzActionRow(icon: ImageVector, label: String, tip: String, busy: Boolean = false, enabled: Boolean = true, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp)).background(C.panel2).clickable(enabled = enabled, onClick = onClick).padding(horizontal = 12.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (busy) CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.text)
        else Icon(icon, null, tint = if (enabled) C.text else C.muted, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Column {
            Text(label, color = if (enabled) C.text else C.muted, fontSize = 14.sp)
            Text(tip, color = C.muted, fontSize = 11.5.sp)
        }
    }
}

@Composable
private fun PresetCard(x: PtzExtras, p: PtzPreset, onDelete: () -> Unit) {
    Column(Modifier.width(150.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2).border(1.dp, C.line, RoundedCornerShape(10.dp))) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).background(Color.Black).clickable(onClickLabel = "Go to preset ${p.id + 1}") { x.goTo(p) }, contentAlignment = Alignment.Center) {
            // The pad's picture shows at once; the one read here replaces it when it comes.
            val pic = x.picture(p.id)
            when {
                pic != null -> Image(pic, "Preset ${p.id + 1}", contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
                !x.pictures.containsKey(p.id) -> CircularProgressIndicator(Modifier.size(16.dp), strokeWidth = 2.dp, color = C.muted)
                else -> Text("no picture", color = C.muted, fontSize = 11.sp)
            }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            Text("#${p.id + 1}", color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f))
            if (p.isDefault) Text("home", color = C.ok, fontSize = 11.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.padding(end = 4.dp))
            else MiniButton(Ic.home, "Make preset ${p.id + 1} the home view", enabled = x.busy == null) { x.makeHome(p) }
            MiniButton(IcX.trash, "Delete preset ${p.id + 1}") { onDelete() }
        }
    }
}

@Composable
private fun MiniButton(icon: ImageVector, desc: String, enabled: Boolean = true, onClick: () -> Unit) {
    Box(Modifier.size(32.dp).clip(CircleShape).clickable(enabled = enabled, onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(icon, desc, tint = if (enabled) C.text else C.muted, modifier = Modifier.size(17.dp))
    }
}
