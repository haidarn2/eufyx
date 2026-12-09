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
import androidx.compose.foundation.layout.offset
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
import kotlin.math.roundToInt

/** At most this many live streams at once (each is its own live session on the HomeBase). */
const val GRID_MAX = 8

/** Which cameras the grid shows (saved on this phone), in the home screen's camera order. */
private class GridChoice(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("grid", Context.MODE_PRIVATE)
    var chosen: List<String>?
        get() = prefs.getString("cams", null)?.split(',')?.filter { it.isNotBlank() }
        set(v) = prefs.edit().apply { if (v == null) remove("cams") else putString("cams", v.joinToString(",")) }.apply()

    /** Each camera's live picture shape (width / height), as last seen. */
    fun shapes(): Map<String, Float> = prefs.all.mapNotNull { (k, v) -> if (k.startsWith("shape.") && v is Float) k.removePrefix("shape.") to v else null }.toMap()
    fun saveShape(sn: String, a: Float) = prefs.edit().putFloat("shape.$sn", a).apply()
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

/**
 * One camera's live tile: its own player and live stream (no sound). A stream that fails, drops or doesn't start
 * in time is started again after a growing pause (2, 4, 8, 16 s); after [GIVE_UP] tries in a row without a picture
 * the tile says so and a tap starts over.
 */
private class Tile(val sn: String, private val model: AppModel) {
    // compact: four decoders at once must fit in the phone's hardware (see VideoDecoder).
    val player = StreamPlayer(compact = true).apply { muted = true }
    var running = false
        private set
    /** Starts since the last picture (0: playing, or not tried yet). Bumped on every start, so a failure that comes
     *  back at once still counts as a new one. */
    var attempt by mutableStateOf(0)
        private set

    private fun open() {
        attempt++
        player.play { sink -> model.backend.live(sn, sink, audio = false, lens = dev.eufyfix.core.api.Lens.of(model.settings.lensView(sn))) }
    }

    fun start() {
        if (running) return
        running = true
        attempt = 0
        open()
    }

    fun stop() {
        running = false
        player.stopStream()
    }

    val gaveUp get() = attempt > GIVE_UP

    /** Why the last try didn't get a picture (shown while the next one starts). */
    var lastError by mutableStateOf<String?>(null)
        private set

    /** The stream failed, dropped or is taking too long: start it again (false: stopped, or given up). */
    fun retry(): Boolean {
        if (!running || gaveUp) return false
        lastError = player.state.value.error ?: "no picture in ${START_DEADLINE_MS / 1000} s"
        if (attempt == GIVE_UP) { attempt++; player.stopStream(); return false }
        open()
        return true
    }

    /** The picture is up: the next failure starts the count again. */
    fun playing() { attempt = 0; lastError = null }

    /** Tapped after giving up: from the start. */
    fun again() {
        attempt = 0
        if (running) open() else start()
    }

    companion object {
        const val GIVE_UP = 5
        /** A start with no picture by then is tried again (battery cameras wake in 1.5–3.3 s, ~5 s with others
         *  streaming over the HomeBase's radio; the start itself is re-sent every 3 s meanwhile). */
        const val START_DEADLINE_MS = 10_000L
        const val STAGGER_MS = 350L
    }

    fun release() {
        running = false
        player.release()
    }
}

/**
 * Live from several cameras at once (up to [GRID_MAX]): placed by [GridLayout] (best fit, PTZ cameras in their own block), a tap opens that camera's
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
    // Live pictures' shapes (width / height), as last seen: the layout is right from the start next time.
    val aspects = remember { androidx.compose.runtime.mutableStateMapOf<String, Float>().apply { putAll(choice.shapes()) } }
    fun learnShape(sn: String, a: Float) {
        val old = aspects[sn]
        if (old != null && kotlin.math.abs(old - a) / old < 0.03f) return
        aspects[sn] = a
        choice.saveShape(sn, a)
    }
    var leaving by remember { mutableStateOf(false) }
    BackHandler(onBack = onClose)

    // The tiles follow the chosen cameras: new ones start, dropped ones stop.
    LaunchedEffect(cams.map { it.sn }) {
        val want = cams.map { it.sn }.toSet()
        for (sn in tiles.keys.toList()) if (sn !in want) tiles.remove(sn)?.release()
        // One after another, a moment apart: four handshakes at the same instant collided on the HomeBase (two
        // sessions given the same port), and four battery cameras waking at once over its radio left one with no
        // video until it was asked again. The first starts at once.
        // Battery cameras first: they take longest to wake (2–3 s against ~1 s for a wired one).
        var first = true
        for (sn in want.sortedBy { sn -> cams.firstOrNull { it.sn == sn }?.battery == null }) {
            val t = tiles.getOrPut(sn) { Tile(sn, model) }
            if (t.running) continue
            if (!first) delay(Tile.STAGGER_MS)
            first = false
            t.start()
        }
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
            else if (e == androidx.lifecycle.Lifecycle.Event.ON_START) { main.removeCallbacks(goBackground); if (!leaving) tiles.values.toList().forEachIndexed { i, t -> main.postDelayed({ if (!leaving && tiles[t.sn] === t) t.start() }, i * Tile.STAGGER_MS) } }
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
        BoxWithConstraints(Modifier.fillMaxSize().padding(2.dp)) {
            val density = androidx.compose.ui.platform.LocalDensity.current
            val wPx = constraints.maxWidth.toFloat()
            val hPx = constraints.maxHeight.toFloat()
            val gapPx = with(density) { 4.dp.toPx() }
            // Each tile's shape: its live picture's (remembered for next time), else its last picture's, else a guess.
            val shapes = cams.map { d ->
                aspects[d.sn] ?: state.pictures[d.sn]?.image?.let { it.width.toFloat() / it.height }
                    ?: if (d.hasPtz) 1280f / 1440f else 16f / 9f
            }
            val ptz = cams.map { it.hasPtz }
            val cells = remember(cams.map { it.sn }, shapes, ptz, wPx, hPx) { GridLayout.arrange(shapes, ptz, wPx, hPx, gapPx) }
            for ((i, d) in cams.withIndex()) {
                val c = cells.getOrNull(i) ?: continue
                val t = tiles[d.sn] ?: continue
                // Keyed by camera: a tile's view (and its surface) never ends up showing another tile's player.
                androidx.compose.runtime.key(d.sn) {
                    Box(
                        Modifier.offset { androidx.compose.ui.unit.IntOffset(c.x.roundToInt(), c.y.roundToInt()) }
                            .size(with(density) { c.w.toDp() }, with(density) { c.h.toDp() }),
                    ) {
                        TileView(model, d, t, state.pictures[d.sn], onShape = { a -> learnShape(d.sn, a) }) {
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
    if (picking) CameraPicker(ordered(model, state.cameras).filter { it.state == CameraState.ON }, cams.map { it.sn }, onDone = { list ->
        picking = false
        if (list != null) {
            choice.chosen = list
            chosen = list
        }
    })
}

@Composable
private fun TileView(model: AppModel, d: Device, t: Tile, picture: dev.eufyfix.app.CardPicture?, onShape: (Float) -> Unit, onTap: () -> Unit) {
    val st by t.player.state.collectAsStateWithLifecycle()
    LaunchedEffect(st.width, st.height) { if (st.width > 0 && st.height > 0) onShape(st.width.toFloat() / st.height) }
    val attempt = t.attempt
    val gaveUp = t.gaveUp
    // A failed or dropped stream starts again after a pause that grows with each try in a row.
    LaunchedEffect(t, st.phase, attempt) {
        when (st.phase) {
            StreamPlayer.Phase.PLAYING -> t.playing()
            StreamPlayer.Phase.ERROR, StreamPlayer.Phase.ENDED -> {
                delay(1_000L shl attempt.coerceIn(1, 4))
                t.retry()
            }
            else -> {}
        }
    }
    // One that is still starting after a while (no answer, no picture): try again rather than spin.
    LaunchedEffect(t, attempt) {
        if (attempt == 0 || gaveUp) return@LaunchedEffect
        delay(Tile.START_DEADLINE_MS)
        if (t.player.state.value.phase == StreamPlayer.Phase.CONNECTING) t.retry()
    }
    Box(Modifier.fillMaxSize().clip(RoundedCornerShape(8.dp)).background(Color(0xFF07080A))) {
        VideoSurface(t.player, st.width, st.height, model.settings.lensView(d.sn), Modifier.fillMaxSize(), onTap = { _, _ -> onTap() })
        // Until the stream's first picture: the camera's last picture (the home screen's), so every tile shows
        // something at once instead of a black box with a spinner for the seconds a battery camera takes to wake.
        if (picture != null && (st.phase != StreamPlayer.Phase.PLAYING || st.width == 0)) androidx.compose.foundation.Image(
            picture.image, null, contentScale = androidx.compose.ui.layout.ContentScale.Fit,
            colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Color(0x59000000), androidx.compose.ui.graphics.BlendMode.SrcAtop),
            modifier = Modifier.fillMaxSize().clickable(onClick = onTap),
        )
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
                "Not connecting · tap to retry", color = C.muted, fontSize = 12.sp,
                modifier = Modifier.align(Alignment.Center).clip(RoundedCornerShape(12.dp)).clickable { t.again() }.padding(8.dp),
            )
            st.phase != StreamPlayer.Phase.PLAYING || st.width == 0 -> Column(Modifier.align(Alignment.Center), horizontalAlignment = Alignment.CenterHorizontally) {
                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp, color = Color.White)
                // Why it is starting again (the last try's error), and which try this is.
                if (attempt > 1) Text(
                    "Reconnecting (try $attempt)" + (t.lastError?.let { " · ${it.take(60)}" } ?: ""), color = C.muted, fontSize = 11.sp,
                    maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.padding(top = 6.dp, start = 8.dp, end = 8.dp),
                )
            }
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
