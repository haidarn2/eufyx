package dev.eufyfix.app.ui

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.core.api.AutoLock
import dev.eufyfix.core.api.Device
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/**
 * What the app last learnt about a lock faster than the cloud list: its own confirmed command, or a lock push
 * ("locked by keypad", …). Shown for a minute, or until the cloud's param agrees; process-wide so the push service
 * can feed it.
 */
object LockOverrides {
    private val map = mutableStateMapOf<String, Pair<Boolean, Long>>()

    fun set(sn: String, locked: Boolean) { map[sn] = locked to System.currentTimeMillis() }

    /** A lock push (event codes 257–269) for `sn`. */
    fun fromPush(sn: String?, code: Int?) {
        if (sn == null) return
        val locked = when (code) {
            null -> null
            in 262..268 -> true
            in 257..261, 269 -> false
            else -> null
        } ?: return
        set(sn, locked)
    }

    /** The bolt as best known: a fresh override, else the cloud's param 6000. */
    fun stateOf(d: Device): Boolean? {
        val o = map[d.sn]
        if (o != null && System.currentTimeMillis() - o.second < 60_000) return o.first
        return d.locked
    }

    /** Changes whenever an override is set (screens key a refresh on it). */
    fun version(sn: String): Long = map[sn]?.second ?: 0L
}

private fun stateText(locked: Boolean?) = when (locked) { true -> "Locked"; false -> "Unlocked"; null -> "State unknown" }
private fun stateColor(locked: Boolean?) = when (locked) { true -> C.ok; false -> C.warn; null -> C.muted }

/** The home screen's tile for a smart lock: state and battery; opens the lock page. */
@Composable
fun LockCard(d: Device, onClick: () -> Unit) {
    val locked = LockOverrides.stateOf(d)
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape).clickable(onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val pic = devicePicture(d.model)
        if (pic != null) DevicePicture(pic, 40.dp)
        else Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(stateColor(locked).copy(alpha = 0.16f)), contentAlignment = Alignment.Center) {
            Icon(if (locked == false) IcLock.open else Ic.lock, null, tint = stateColor(locked), modifier = Modifier.size(19.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(d.name, fontWeight = FontWeight.SemiBold, fontSize = 13.5.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(listOfNotNull(stateText(locked), d.battery?.let { "$it%" }).joinToString(" · "), fontSize = 12.sp, color = if (locked == null) C.muted else stateColor(locked), maxLines = 1)
        }
        Icon(Ic.right, null, tint = C.muted, modifier = Modifier.size(18.dp))
    }
}

/**
 * A lock's page: its state and battery, Lock (with a confirm) and Unlock (press and hold, then confirm), and its
 * auto-lock setting (read from the lock on request, changed only after a confirm).
 */
@Composable
fun LockScreen(model: AppModel, sn: String, onClose: () -> Unit) {
    BackHandler(onBack = onClose)
    val home by model.home.collectAsStateWithLifecycle()
    val d = remember(home, sn) { home.others.firstOrNull { it.sn == sn } }
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf<String?>(null) }
    var message by remember { mutableStateOf<Pair<String, Boolean>?>(null) } // text, is an error
    var confirm by remember { mutableStateOf<Boolean?>(null) } // true: lock, false: unlock
    var auto by remember { mutableStateOf<AutoLock?>(null) }
    var autoBusy by remember { mutableStateOf(false) }
    var autoError by remember { mutableStateOf<String?>(null) }
    var autoEdit by remember { mutableStateOf<AutoLock?>(null) }
    var autoConfirm by remember { mutableStateOf(false) }
    val name = d?.name ?: "Lock"

    // A lock push or a confirmed command: freshen the list soon (the cloud catches up within seconds).
    val version = LockOverrides.version(sn)
    LaunchedEffect(version) { if (version > 0) { delay(4_000); model.refresh(quiet = true) } }

    fun act(lock: Boolean) {
        busy = if (lock) "Locking…" else "Unlocking…"
        message = null
        scope.launch {
            try {
                val r = model.backend.lockDoor(sn, lock)
                if (r.confirmed) LockOverrides.set(sn, lock)
                message = r.message to (r.status != null && r.status != 0)
            } catch (e: Exception) {
                message = "Couldn't reach the lock: ${e.message ?: e}" to true
            } finally {
                busy = null
            }
            // The cloud's copy of the state follows within seconds.
            delay(3_000); model.refresh(quiet = true)
            delay(7_000); model.refresh(quiet = true)
        }
    }

    fun readAuto() {
        autoBusy = true
        autoError = null
        scope.launch {
            runCatching { model.backend.autoLock(sn) }
                .onSuccess { auto = it; autoEdit = it; if (it == null) autoError = "Not available for this lock" }
                .onFailure { autoError = it.message ?: it.toString() }
            autoBusy = false
        }
    }

    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = onClose) { Icon(Ic.back, "Back", tint = C.text, modifier = Modifier.size(22.dp)) }
            Text(name, fontWeight = FontWeight.SemiBold, fontSize = 18.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            IconButton(onClick = { model.refresh(quiet = true) }) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
        }
        Column(
            Modifier.fillMaxSize().verticalScroll(rememberScrollState()).wrapContentWidth(Alignment.CenterHorizontally).widthIn(max = 560.dp)
                .padding(horizontal = 20.dp, vertical = 8.dp).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Bottom)),
            horizontalAlignment = Alignment.CenterHorizontally,
        ) {
            if (d == null) {
                Text("This lock isn't in the device list.", color = C.muted, fontSize = 14.sp)
                return@Column
            }
            val locked = LockOverrides.stateOf(d)
            Spacer(Modifier.height(16.dp))
            Box(Modifier.size(128.dp).clip(CircleShape).background(stateColor(locked).copy(alpha = 0.14f)).border(2.dp, stateColor(locked).copy(alpha = 0.6f), CircleShape), contentAlignment = Alignment.Center) {
                Icon(if (locked == false) IcLock.open else Ic.lock, null, tint = stateColor(locked), modifier = Modifier.size(56.dp))
            }
            Spacer(Modifier.height(14.dp))
            Text(stateText(locked), color = C.text, fontSize = 22.sp, fontWeight = FontWeight.SemiBold)
            Text(
                listOfNotNull(d.battery?.let { "Battery $it%" }, d.model).joinToString(" · "),
                color = C.muted, fontSize = 13.sp, modifier = Modifier.padding(top = 4.dp),
            )
            Spacer(Modifier.height(28.dp))

            val b = busy
            if (b != null) {
                Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.height(56.dp)) {
                    CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp, color = C.text)
                    Spacer(Modifier.width(10.dp))
                    Text("$b (the lock can take a few seconds to wake)", color = C.text, fontSize = 14.sp)
                }
            } else Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                // Lock: a tap, then a confirm.
                Box(
                    Modifier.weight(1f).height(56.dp).clip(RoundedCornerShape(14.dp)).background(C.panel2).border(1.dp, C.line, RoundedCornerShape(14.dp))
                        .clickable { confirm = true },
                    contentAlignment = Alignment.Center,
                ) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Icon(Ic.lock, null, tint = C.text, modifier = Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text("Lock", color = C.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                    }
                }
                // Unlock: press and hold, then a confirm.
                HoldButton("Hold to unlock", Modifier.weight(1f)) { confirm = false }
            }
            message?.let { (text, error) ->
                Text(text, color = if (error) C.bad else C.text, fontSize = 13.sp, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 12.dp))
            }

            // Auto-lock.
            Spacer(Modifier.height(32.dp))
            Column(Modifier.fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(C.panel).border(1.dp, C.line, RoundedCornerShape(14.dp)).padding(16.dp)) {
                Text("Auto-lock", color = C.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
                Text("Read from the lock itself (it wakes for a few seconds).", color = C.muted, fontSize = 12.sp, modifier = Modifier.padding(top = 2.dp))
                Spacer(Modifier.height(10.dp))
                val a = auto
                val edit = autoEdit
                when {
                    autoBusy -> Row(verticalAlignment = Alignment.CenterVertically) {
                        CircularProgressIndicator(Modifier.size(18.dp), strokeWidth = 2.dp, color = C.text)
                        Spacer(Modifier.width(10.dp))
                        Text("Asking the lock…", color = C.text, fontSize = 14.sp)
                    }
                    a == null || edit == null -> TextButton(onClick = { readAuto() }) { Text("Check auto-lock") }
                    else -> {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Text("Lock automatically", color = C.text, fontSize = 14.sp, modifier = Modifier.weight(1f))
                            Switch(edit.enabled, onCheckedChange = { autoEdit = edit.copy(enabled = it) })
                        }
                        Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(top = 6.dp)) {
                            Text("After", color = if (edit.enabled) C.text else C.muted, fontSize = 14.sp, modifier = Modifier.weight(1f))
                            var open by remember { mutableStateOf(false) }
                            Box {
                                TextButton(onClick = { open = true }, enabled = edit.enabled) { Text(delayLabel(edit.delaySeconds)) }
                                DropdownMenu(open, onDismissRequest = { open = false }, containerColor = C.panel) {
                                    for (s in (DELAYS + a.delaySeconds).distinct().sorted()) DropdownMenuItem(
                                        text = { Text(delayLabel(s), color = C.text) },
                                        onClick = { autoEdit = edit.copy(delaySeconds = s); open = false },
                                    )
                                }
                            }
                        }
                        Row(Modifier.fillMaxWidth().padding(top = 6.dp), horizontalArrangement = Arrangement.End) {
                            TextButton(onClick = { readAuto() }) { Text("Read again") }
                            if (edit != a) TextButton(onClick = { autoConfirm = true }) { Text("Save") }
                        }
                    }
                }
                autoError?.let { Text(it, color = C.bad, fontSize = 13.sp, modifier = Modifier.padding(top = 6.dp)) }
            }
        }
    }

    confirm?.let { lock ->
        AlertDialog(
            onDismissRequest = { confirm = null },
            title = { Text(if (lock) "Lock $name?" else "Unlock $name?") },
            text = { Text(if (lock) "The bolt will close." else "The door will be unlocked. Anyone at the door can then open it.") },
            confirmButton = {
                TextButton(onClick = { confirm = null; act(lock) }) {
                    Text(if (lock) "Lock" else "Unlock", color = if (lock) C.accent else C.bad, fontWeight = FontWeight.SemiBold)
                }
            },
            dismissButton = { TextButton(onClick = { confirm = null }) { Text("Cancel") } },
            containerColor = C.panel,
        )
    }
    if (autoConfirm) autoEdit?.let { e ->
        AlertDialog(
            onDismissRequest = { autoConfirm = false },
            title = { Text("Change auto-lock?") },
            text = { Text(if (e.enabled) "$name will lock itself ${delayLabel(e.delaySeconds).lowercase()} after it's unlocked." else "$name will no longer lock itself.") },
            confirmButton = {
                TextButton(onClick = {
                    autoConfirm = false
                    autoBusy = true
                    autoError = null
                    scope.launch {
                        runCatching { model.backend.setAutoLock(sn, e.enabled, e.delaySeconds) }
                            .onSuccess { auto = it; autoEdit = it }
                            .onFailure { autoError = "Not changed: ${it.message ?: it}" }
                        autoBusy = false
                    }
                }) { Text("Save") }
            },
            dismissButton = { TextButton(onClick = { autoConfirm = false }) { Text("Cancel") } },
            containerColor = C.panel,
        )
    }
}

private val DELAYS = listOf(10, 30, 60, 120, 180, 300)

private fun delayLabel(s: Int) = when {
    s < 60 -> "$s seconds"
    s % 60 == 0 -> if (s == 60) "1 minute" else "${s / 60} minutes"
    else -> "${s / 60} min ${s % 60} s"
}

/** A button that fires only after being held for [holdMs], drawing its progress round the edge. */
@Composable
private fun HoldButton(label: String, modifier: Modifier, holdMs: Int = 1_500, onHeld: () -> Unit) {
    val progress = remember { Animatable(0f) }
    val scope = rememberCoroutineScope()
    val shape = RoundedCornerShape(14.dp)
    Box(
        modifier.height(56.dp).clip(shape).background(C.bad.copy(alpha = 0.12f)).border(1.dp, C.bad.copy(alpha = 0.5f), shape)
            .pointerInput(Unit) {
                detectTapGestures(onPress = {
                    val job = scope.launch {
                        progress.animateTo(1f, tween(holdMs, easing = LinearEasing))
                        onHeld()
                    }
                    tryAwaitRelease()
                    job.cancel()
                    scope.launch { progress.snapTo(0f) }
                })
            },
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.fillMaxSize()) {
            val p = progress.value
            if (p > 0f) drawRect(C.bad.copy(alpha = 0.28f), size = Size(size.width * p, size.height))
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(IcLock.open, null, tint = C.bad, modifier = Modifier.size(18.dp))
            Spacer(Modifier.width(8.dp))
            Text(label, color = C.text, fontSize = 15.sp, fontWeight = FontWeight.SemiBold)
        }
    }
}

/** Icons for the lock and event pages, in [Ic]'s line style. */
object IcLock {
    private fun icon(name: String, vararg paths: String, filled: Boolean = false): androidx.compose.ui.graphics.vector.ImageVector {
        val b = androidx.compose.ui.graphics.vector.ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f)
        for (d in paths) {
            val nodes = androidx.compose.ui.graphics.vector.PathParser().parsePathString(d).toNodes()
            if (filled) b.addPath(nodes, fill = androidx.compose.ui.graphics.SolidColor(Color.Black))
            else b.addPath(
                nodes, stroke = androidx.compose.ui.graphics.SolidColor(Color.Black), strokeLineWidth = 2f,
                strokeLineCap = StrokeCap.Round, strokeLineJoin = androidx.compose.ui.graphics.StrokeJoin.Round,
            )
        }
        return b.build()
    }

    val open by lazy { icon("unlock", "M7.5 10.5h9A2.5 2.5 0 0 1 19 13v5a2.5 2.5 0 0 1-2.5 2.5h-9A2.5 2.5 0 0 1 5 18v-5a2.5 2.5 0 0 1 2.5-2.5z", "M8 10.5V8a4 4 0 0 1 7.6-1.7M12 14.5v2") }
    private const val STAR = "M12 3.6l2.6 5.3 5.8.8-4.2 4.1 1 5.8L12 16.9l-5.2 2.7 1-5.8-4.2-4.1 5.8-.8z"
    val star by lazy { icon("star", STAR) }
    val starFilled by lazy { icon("starFilled", STAR, filled = true) }
    val people by lazy { icon("people", "M9 4.5a3 3 0 1 0 0 6a3 3 0 1 0 0 -6z", "M3.5 19.5a5.5 5.5 0 0 1 11 0", "M16 5a2.8 2.8 0 0 1 0 5.4", "M17.5 14a5 5 0 0 1 3 5.5") }
    val select by lazy { icon("select", "M4.5 4.5h15v15h-15z", "M8.5 12l2.5 2.5 5-5") }
}
