package dev.eufyfix.app.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.media.StreamPlayer
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.Device
import kotlinx.coroutines.delay

/** At most this many live streams at once (each is its own live session on the HomeBase). */
const val GRID_MAX = 4

/** Which cameras the grid shows (saved on this phone), in the home screen's camera order. */
private class GridChoice(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("grid", Context.MODE_PRIVATE)
    var chosen: List<String>?
        get() = prefs.getString("cams", null)?.split(',')?.filter { it.isNotBlank() }
        set(v) = prefs.edit().apply { if (v == null) remove("cams") else putString("cams", v.joinToString(",")) }.apply()
}

private fun ordered(model: AppModel, cams: List<Device>): List<Device> {
    val order = model.settings.cameraOrder
    return cams.sortedWith(compareBy<Device>({ order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } }, { it.name.lowercase() }))
}

/** The grid's cameras: the chosen ones that are on, else the first that are on; never more than [GRID_MAX]. */
private fun gridCameras(model: AppModel, cams: List<Device>, chosen: List<String>?): List<Device> {
    val on = ordered(model, cams).filter { it.state == CameraState.ON }
    val picked = chosen?.let { c -> on.filter { it.sn in c } }?.takeIf { it.isNotEmpty() } ?: on
    return picked.take(GRID_MAX)
}

/** The home screen's way in: shown when two or more cameras are on. */
@Composable
fun GridEntry(model: AppModel, onOpen: () -> Unit) {
    val state by model.home.collectAsStateWithLifecycle()
    if (state.cameras.count { it.state == CameraState.ON } < 2) return
    Row(
        Modifier.clip(RoundedCornerShape(16.dp)).background(C.panel2).border(1.dp, C.line, RoundedCornerShape(16.dp))
            .clickable(onClickLabel = "Live from several cameras", onClick = onOpen).padding(horizontal = 10.dp, vertical = 5.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(IcX.grid, null, tint = C.text, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(6.dp))
        Text("Live grid", color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

/** One camera's live tile: its own player and live stream (no sound), retried a few times if it drops. */
private class Tile(val sn: String, private val model: AppModel) {
    val player = StreamPlayer().apply { muted = true }
    private var running = false
    private val retries = ArrayDeque<Long>()

    fun start() {
        if (running) return
        running = true
        player.play { sink -> model.backend.live(sn, sink, audio = false, lens = dev.eufyfix.core.api.Lens.of(model.settings.lensView(sn))) }
    }

    fun stop() {
        running = false
        player.stopStream()
    }

    /** The stream ended or failed: start it again, at most 3 times a minute (false: giving up). */
    fun retry(): Boolean {
        if (!running) return true // stopped on purpose (background): it starts again on the way back
        val now = System.currentTimeMillis()
        while (retries.isNotEmpty() && now - retries.first() > 60_000) retries.removeFirst()
        if (retries.size >= 3) return false
        retries.addLast(now)
        player.play { sink -> model.backend.live(sn, sink, audio = false, lens = dev.eufyfix.core.api.Lens.of(model.settings.lensView(sn))) }
        return true
    }

    fun release() {
        running = false
        player.release()
    }
}

/**
 * Live from several cameras at once (up to [GRID_MAX]): two across when there's room, a tap opens that camera's
 * player. Each tile is its own live stream, without sound; all stop when the app goes to the background (as the
 * player's does) and before a camera's player opens.
 */
@Composable
fun GridScreen(model: AppModel, onOpen: (sn: String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    val state by model.home.collectAsStateWithLifecycle()
    val choice = remember { GridChoice(context) }
    var chosen by remember { mutableStateOf(choice.chosen) }
    val cams = remember(state.cameras, chosen) { gridCameras(model, state.cameras, chosen) }
    val tiles = remember { androidx.compose.runtime.mutableStateMapOf<String, Tile>() }
    var picking by remember { mutableStateOf(false) }
    var leaving by remember { mutableStateOf(false) }
    BackHandler(onBack = onClose)

    // The tiles follow the chosen cameras: new ones start, dropped ones stop.
    LaunchedEffect(cams.map { it.sn }) {
        val want = cams.map { it.sn }.toSet()
        for (sn in tiles.keys.toList()) if (sn !in want) tiles.remove(sn)?.release()
        for (sn in want) tiles.getOrPut(sn) { Tile(sn, model) }.start()
    }
    DisposableEffect(Unit) {
        model.playerOpen = true // (the home screen's background refresh waits meanwhile, as for the player)
        onDispose {
            model.playerOpen = false
            tiles.values.forEach { it.release() }
            tiles.clear()
        }
    }
    val lifecycle = androidx.lifecycle.compose.LocalLifecycleOwner.current.lifecycle
    DisposableEffect(lifecycle) {
        val main = android.os.Handler(android.os.Looper.getMainLooper())
        val goBackground = Runnable { tiles.values.forEach { it.stop() } }
        val obs = androidx.lifecycle.LifecycleEventObserver { _, e ->
            if (e == androidx.lifecycle.Lifecycle.Event.ON_STOP) main.postDelayed(goBackground, BACKGROUND_GRACE_MS)
            else if (e == androidx.lifecycle.Lifecycle.Event.ON_START) { main.removeCallbacks(goBackground); if (!leaving) tiles.values.forEach { it.start() } }
        }
        lifecycle.addObserver(obs)
        onDispose { main.removeCallbacks(goBackground); lifecycle.removeObserver(obs) }
    }

    Column(Modifier.fillMaxSize().background(Color.Black).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal + WindowInsetsSides.Bottom))) {
        Row(Modifier.fillMaxWidth().height(52.dp).padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(40.dp).clip(CircleShape).clickable(onClick = onClose), contentAlignment = Alignment.Center) {
                Icon(Ic.back, "Back", tint = Color.White, modifier = Modifier.size(20.dp))
            }
            Text("Live", color = Color.White, fontSize = 17.sp, fontWeight = FontWeight.SemiBold, modifier = Modifier.weight(1f).padding(start = 4.dp))
            if (ordered(model, state.cameras).count { it.state == CameraState.ON } > 1) Text(
                "Cameras", color = C.text, fontSize = 13.sp, fontWeight = FontWeight.SemiBold,
                modifier = Modifier.clip(RoundedCornerShape(14.dp)).background(C.panel2).clickable { picking = true }.padding(horizontal = 12.dp, vertical = 6.dp),
            )
        }
        if (cams.isEmpty()) {
            Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                Text(if (state.loading) "Loading cameras…" else "No camera is on.", color = C.muted, fontSize = 14.sp)
            }
            return@Column
        }
        BoxWithConstraints(Modifier.fillMaxSize().padding(4.dp)) {
            val n = cams.size
            val cols = when {
                n == 1 -> 1
                n == 2 -> if (maxWidth > maxHeight) 2 else 1
                else -> 2
            }
            val rows = (n + cols - 1) / cols
            Column(Modifier.fillMaxSize(), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                for (r in 0 until rows) Row(Modifier.fillMaxWidth().weight(1f), horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                    for (c in 0 until cols) {
                        val d = cams.getOrNull(r * cols + c)
                        Box(Modifier.weight(1f).fillMaxSize()) {
                            val t = d?.let { tiles[it.sn] }
                            if (d != null && t != null) TileView(model, d, t) {
                                // One live session per camera: the grid's go before the player opens its own.
                                leaving = true
                                tiles.values.forEach { it.release() }
                                tiles.clear()
                                onOpen(d.sn)
                            }
                        }
                    }
                }
            }
        }
    }
    if (picking) CameraPicker(ordered(model, state.cameras).filter { it.state == CameraState.ON }, cams.map { it.sn }, onDone = { list ->
        picking = false
        if (list != null) {
            choice.chosen = list
            chosen = list
        }
    })
}

@Composable
private fun TileView(model: AppModel, d: Device, t: Tile, onTap: () -> Unit) {
    val st by t.player.state.collectAsStateWithLifecycle()
    // A dropped stream starts again after a moment (a few times).
    var gaveUp by remember(t) { mutableStateOf(false) }
    LaunchedEffect(t, st.phase) {
        if (st.phase == StreamPlayer.Phase.ERROR || st.phase == StreamPlayer.Phase.ENDED) {
            delay(3_000)
            if (!t.retry()) gaveUp = true
        } else if (st.phase == StreamPlayer.Phase.PLAYING) gaveUp = false
    }
    Box(Modifier.fillMaxSize().clip(RoundedCornerShape(8.dp)).background(Color(0xFF07080A))) {
        VideoSurface(t.player, st.width, st.height, model.settings.lensView(d.sn), Modifier.fillMaxSize(), onTap = { _, _ -> onTap() })
        Row(
            Modifier.align(Alignment.TopStart).padding(6.dp).clip(RoundedCornerShape(12.dp)).background(Color(0x80000000)).padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (st.phase == StreamPlayer.Phase.PLAYING) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(Color(0xFFFF453A)))
                Spacer(Modifier.width(5.dp))
            }
            Text(d.name, color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        when {
            gaveUp -> Text(
                "Not connecting · tap to open", color = C.muted, fontSize = 12.sp,
                modifier = Modifier.align(Alignment.Center).clickable(onClick = onTap).padding(8.dp),
            )
            st.phase == StreamPlayer.Phase.CONNECTING || st.phase == StreamPlayer.Phase.IDLE || st.width == 0 ->
                CircularProgressIndicator(Modifier.align(Alignment.Center).size(22.dp), strokeWidth = 2.dp, color = Color.White)
            else -> {}
        }
    }
}

@Composable
private fun CameraPicker(cams: List<Device>, current: List<String>, onDone: (List<String>?) -> Unit) {
    val picked = remember { mutableStateListOf<String>().apply { addAll(current) } }
    AlertDialog(
        onDismissRequest = { onDone(null) },
        containerColor = C.panel,
        title = { Text("Cameras in the grid", color = C.text) },
        text = {
            Column {
                Text("Up to $GRID_MAX at once (each is its own live stream).", color = C.muted, fontSize = 12.5.sp)
                Spacer(Modifier.height(8.dp))
                for (d in cams) {
                    val on = d.sn in picked
                    val can = on || picked.size < GRID_MAX
                    Row(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(8.dp)).clickable(enabled = can) { if (on) picked.remove(d.sn) else picked.add(d.sn) },
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Checkbox(on, onCheckedChange = null, enabled = can, colors = CheckboxDefaults.colors(checkedColor = C.accent, uncheckedColor = C.muted))
                        Text(d.name, color = if (can) C.text else C.muted, fontSize = 14.sp)
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { onDone(cams.map { it.sn }.filter { it in picked }) }, enabled = picked.isNotEmpty()) { Text("Show", color = C.accent) } },
        dismissButton = { TextButton(onClick = { onDone(null) }) { Text("Cancel", color = C.muted) } },
    )
}
