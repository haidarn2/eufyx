package dev.eufyfix.app.ui

import android.content.Context
import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.VectorConverter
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
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.zIndex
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

/** A picked-up tile waits at most this long for the live copies' first frames (frames come every 70 ms or so). */
private const val LIFT_WAIT_MS = 400L
/** How long a tile takes to slide to another place, and a card let go to settle into its own. */
private const val SLIDE_MS = 220

/** Which cameras the grid shows (saved on this phone), in the home screen's camera order. */
private class GridChoice(context: Context) {
    private val prefs = context.applicationContext.getSharedPreferences("grid", Context.MODE_PRIVATE)
    var chosen: List<String>?
        get() = prefs.getString("cams", null)?.split(',')?.filter { it.isNotBlank() }
        set(v) = prefs.edit().apply { if (v == null) remove("cams") else putString("cams", v.joinToString(",")) }.apply()

    /** Each camera's live picture shape (width / height), as last seen. */
    fun shapes(): Map<String, Float> = prefs.all.mapNotNull { (k, v) -> if (k.startsWith("shape.") && v is Float) k.removePrefix("shape.") to v else null }.toMap()
    fun saveShape(sn: String, a: Float) = prefs.edit().putFloat("shape.$sn", a).apply()

    /** The saved layout (see [GridOrder]); empty = the default. */
    var layout: List<String>
        get() = prefs.getString("layout", null)?.split(',')?.filter { it.isNotBlank() }.orEmpty()
        set(v) = prefs.edit().apply { if (v.isEmpty()) remove("layout") else putString("layout", v.joinToString(",")) }.apply()

    /** The saved layout's tiles in the big block (where PTZ cameras go by default); empty = the default. */
    var big: List<String>
        get() = prefs.getString("big", null)?.split(',')?.filter { it.isNotBlank() }.orEmpty()
        set(v) = prefs.edit().apply { if (v.isEmpty()) remove("big") else putString("big", v.joinToString(",")) }.apply()
}

/** The S4 (T8172): two lenses, both in one stacked frame. */
private fun isDual(d: Device) = d.dualLens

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
private class Tile(val sn: String, private val model: AppModel, /** The lens asked for ("both" for a dual-lens camera's two tiles). */ val lens: String) {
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
        player.play { sink -> model.backend.live(sn, sink, audio = false, lens = dev.eufyfix.core.api.Lens.of(lens)) }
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
    }

    fun release() {
        running = false
        player.release()
    }
}

/**
 * Live from several cameras at once (up to [GRID_MAX]): placed by [GridLayout] (best fit, PTZ cameras in their own
 * block), a tap opens that camera's player. Each camera is its own live stream, without sound; all stop when the app
 * goes to the background (as the player's does) and before a camera's player opens.
 *
 * A dual-lens camera is two tiles, one per lens, from its one stream. Press and hold a tile (unzoomed) to pick it up
 * like a card; held over another tile, that one slides into the card's place (an empty slot shows where the card would
 * land), and letting go there swaps them, the card settling into its slot. That order is a working layout: "Save"
 * keeps it for next time, "Reset" goes back to the default.
 */
@Composable
fun GridScreen(model: AppModel, onOpen: (sn: String) -> Unit, onClose: () -> Unit) {
    val context = LocalContext.current
    val state by model.home.collectAsStateWithLifecycle()
    val choice = remember { GridChoice(context) }
    var chosen by remember { mutableStateOf(choice.chosen) }
    val cams = remember(state.cameras, chosen) { gridCameras(model, state.cameras, chosen) }
    val camKeys = cams.map { it.sn to isDual(it) }
    // The working layout (tile keys), and the saved one.
    var saved by remember { mutableStateOf(choice.layout) }
    var order by remember { mutableStateOf(choice.layout) }
    // The tiles in the big block (null: the PTZ ones, the default), working and saved. A small tile dropped on a big
    // one takes its place there (and the big one goes where the small one was).
    var savedBig by remember { mutableStateOf(choice.big) }
    var big by remember { mutableStateOf(choice.big.takeIf { it.isNotEmpty() }) }
    val keys = GridOrder.fit(camKeys, order)
    val bigKeys = big?.let { GridOrder.bigFit(camKeys, it) }
    // A dual-lens camera's two tiles need both lenses in the frame.
    fun lensOf(sn: String) = if (cams.any { it.sn == sn && isDual(it) }) dev.eufyfix.core.api.Lens.BOTH.id else model.settings.lensView(sn)
    val lensFor by androidx.compose.runtime.rememberUpdatedState(::lensOf)
    val tiles = remember { androidx.compose.runtime.mutableStateMapOf<String, Tile>() }
    val hubs = remember { HashMap<String, LensHub>() }
    var picking by remember { mutableStateOf(false) }
    // Live pictures' shapes (width / height), as last seen: the layout is right from the start next time.
    val aspects = remember { androidx.compose.runtime.mutableStateMapOf<String, Float>().apply { putAll(choice.shapes()) } }
    fun learnShape(key: String, a: Float) {
        val old = aspects[key]
        if (old != null && kotlin.math.abs(old - a) / old < 0.03f) return
        aspects[key] = a
        choice.saveShape(key, a)
    }
    var leaving by remember { mutableStateOf(false) }
    // A tile picked up (its key), and how far it has been moved. Let go, the card settles into its place: from where
    // it was let go (dropFrom), dropAt of the way (0..1); then it's put down.
    var lifted by remember { mutableStateOf<String?>(null) }
    var liftBy by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    // Where in its tile it was picked up (the finger stays at that spot of the card as it shrinks).
    var liftAt by remember { mutableStateOf(androidx.compose.ui.geometry.Offset.Zero) }
    var dropFrom by remember { mutableStateOf<androidx.compose.ui.geometry.Rect?>(null) }
    val dropAt = remember { androidx.compose.animation.core.Animatable(0f) }
    // The held card's size, against its cell's (a big tile's shrinks).
    val liftScale = remember { androidx.compose.animation.core.Animatable(1f) }
    LaunchedEffect(dropFrom) {
        if (dropFrom == null) return@LaunchedEffect
        dropAt.snapTo(0f)
        dropAt.animateTo(1f, androidx.compose.animation.core.tween(SLIDE_MS, easing = androidx.compose.animation.core.FastOutSlowInEasing))
        lifted = null
        liftBy = androidx.compose.ui.geometry.Offset.Zero
        // (Back to the start for the next one: read before this effect starts again, it would put that card in
        // its place for a frame.)
        dropAt.snapTo(0f)
        dropFrom = null
    }
    // While a tile is picked up, every other tile is shown as a copy of its picture too (see below): which copies
    // have drawn.
    val copyShown = remember { androidx.compose.runtime.mutableStateMapOf<String, Boolean>() }
    // The lifted card's live copy has drawn, or the wait for the copies is over (they're see-through until then).
    var liftShown by remember { mutableStateOf(false) }
    var liftWaited by remember { mutableStateOf(false) }
    // Whether the grid showed as copies when the card was let go: it stays so while the card settles (the wait running
    // out mid-way would otherwise bring the backdrop in for its last moments).
    var dropReady by remember { mutableStateOf(false) }
    LaunchedEffect(lifted) { liftWaited = false; if (lifted != null) { delay(LIFT_WAIT_MS); liftWaited = true } }
    // After a reset: the layouts it replaced (working, saved), for Undo.
    var undo by remember { mutableStateOf<GridUndo?>(null) }
    LaunchedEffect(undo) { if (undo != null) { delay(6_000); undo = null } }
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    BackHandler(onBack = onClose)

    // The tiles follow the chosen cameras: new ones start, dropped ones stop.
    LaunchedEffect(cams.map { it.sn }) {
        val want = cams.map { it.sn }.toSet()
        for (sn in tiles.keys.toList()) if (sn !in want) tiles.remove(sn)?.release()
        // All at once: the core gives their handshakes to the HomeBase one at a time (lookups that arrive together
        // get the same port), so the starts, and battery cameras waking over its radio, still come apart.
        // Battery cameras first: they take longest to wake (2–3 s against ~1 s for a wired one).
        for (sn in want.sortedBy { sn -> cams.firstOrNull { it.sn == sn }?.battery == null }) {
            val t = tiles.getOrPut(sn) { Tile(sn, model, lensFor(sn)) }
            if (!t.running) t.start()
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
            else if (e == androidx.lifecycle.Lifecycle.Event.ON_START) { main.removeCallbacks(goBackground); if (!leaving) tiles.values.toList().forEach { it.start() } }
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
            // The layout: back to the default, keep this one.
            val bigNow = bigKeys.orEmpty().filter { it in keys }.sorted()
            val canReset = keys != GridOrder.default(camKeys) || saved.isNotEmpty() || big != null || savedBig.isNotEmpty()
            val canSave = keys != GridOrder.fit(camKeys, saved) || bigNow != GridOrder.bigFit(camKeys, savedBig).filter { it in keys }.sorted()
            HeaderIcon(Ic.replay, "Reset to the default layout", canReset) {
                undo = GridUndo(keys, big, saved, savedBig)
                choice.layout = emptyList()
                choice.big = emptyList()
                saved = emptyList()
                savedBig = emptyList()
                order = emptyList()
                big = null
            }
            HeaderIcon(Ic.save, "Save this layout", canSave) {
                choice.layout = keys
                choice.big = bigNow
                saved = keys
                savedBig = bigNow
                android.widget.Toast.makeText(context, "Layout saved", android.widget.Toast.LENGTH_SHORT).show()
            }
            if (ordered(model, state.cameras).count { it.state == CameraState.ON } > 1) {
                HeaderIcon(Ic.cams, "Choose the cameras", true) { picking = true }
            }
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
            val shapes = keys.map { k ->
                val sn = GridOrder.snOf(k)
                val part = GridOrder.partOf(k)
                aspects[k] ?: state.pictures[sn]?.image?.let { if (part != null && LensView.stacked(it.width, it.height)) it.width * 2f / it.height else it.width.toFloat() / it.height }
                    ?: (16f / 9f)
            }
            // In the big block: the PTZ tiles, unless the user moved others there. (A camera saved there whole, before
            // its lenses were always apart: its PTZ lens.)
            val ptz = bigKeys?.let { b -> keys.map { it in b } }
                ?: keys.map { k -> GridOrder.partOf(k)?.let { it == "ptz" } ?: cams.first { it.sn == GridOrder.snOf(k) }.hasPtz }
            val cells = remember(keys, shapes, ptz, wPx, hPx) { GridLayout.arrange(shapes, ptz, wPx, hPx, gapPx) }
            fun rectOf(c: Cell) = androidx.compose.ui.geometry.Rect(c.x, c.y, c.x + c.w, c.y + c.h)
            val from = keys.indexOf(lifted)
            val dropping = dropFrom != null
            // The finger, holding a tile.
            val finger = cells.getOrNull(from)?.let { androidx.compose.ui.geometry.Offset(it.x + liftAt.x + liftBy.x, it.y + liftAt.y + liftBy.y) }
            // Where a lifted tile would land: the tile under the finger (none once it's let go).
            val target = if (finger == null || dropping) -1
                else cells.indices.firstOrNull { j -> j != from && cells[j].let { finger.x >= it.x && finger.x <= it.x + it.w && finger.y >= it.y && finger.y <= it.y + it.h } } ?: -1
            // The layout as it will be once the card is let go there: the two tiles swapped, the big block's places
            // staying where they are (a tile dropped on a big place becomes big), and laid out again. Shown while the
            // card is held there, so letting go changes nothing more.
            val previewKeys = if (target < 0) keys else keys.toMutableList().also { it[from] = keys[target]; it[target] = keys[from] }
            val previewCells = remember(cells, target) {
                if (target < 0) cells
                else GridLayout.arrange(shapes.toMutableList().also { it[from] = shapes[target]; it[target] = shapes[from] }, ptz, wPx, hPx, gapPx)
            }
            fun previewRect(k: String) = previewCells.getOrNull(previewKeys.indexOf(k))?.let(::rectOf)
            // Held, a big tile's card shrinks to about a small tile's size, so it doesn't hide where it could go.
            val shrink = cells.getOrNull(from)?.let { c ->
                val smallest = cells.filterIndexed { j, _ -> j != from }.minOfOrNull { it.w * it.h } ?: (c.w * c.h)
                kotlin.math.sqrt(smallest / (c.w * c.h)).coerceAtMost(1f)
            } ?: 1f
            // The card: under the finger, a little larger than its cell (or shrunk); let go, on its way to its (new)
            // cell.
            val card = cells.getOrNull(from)?.let { c ->
                dropFrom?.let { androidx.compose.ui.geometry.lerp(it, rectOf(c), dropAt.value) }
                    ?: (liftScale.value * 1.03f).let { s ->
                        val f = finger ?: return@let null
                        androidx.compose.ui.geometry.Rect(androidx.compose.ui.geometry.Offset(f.x - liftAt.x * s, f.y - liftAt.y * s), androidx.compose.ui.geometry.Size(c.w * s, c.h * s))
                    }
            }
            fun live(sn: String) = tiles[sn]?.player?.state?.value?.let { it.phase == StreamPlayer.Phase.PLAYING && it.width > 0 } == true
            // Picked up, the grid is shown as copies (the card, and the others moving to their places in the preview)
            // over a backdrop: the video surfaces themselves can't move freely (one moved can go under the others,
            // and moving the one held would disturb the finger's gesture). That starts once every live copy has drawn
            // (they're see-through until then, the tiles showing under them), so nothing flashes.
            val liftLive = from >= 0 && live(GridOrder.snOf(keys[from]))
            val others = if (from < 0) emptyList() else keys.filterIndexed { i, _ -> i != from }
            val liftReady = from >= 0 && (if (dropping) dropReady else liftWaited || ((liftShown || !liftLive) && others.all { copyShown[it] == true || !live(GridOrder.snOf(it)) }))
            // (It shrinks once it shows as a card.)
            LaunchedEffect(lifted, liftReady) {
                if (lifted == null) liftScale.snapTo(1f)
                else if (liftReady) liftScale.animateTo(shrink, androidx.compose.animation.core.tween(SLIDE_MS, easing = androidx.compose.animation.core.FastOutSlowInEasing))
            }
            // (Read when the tile is let go: the gesture holds the callbacks it started with.)
            val dropOn = androidx.compose.runtime.rememberUpdatedState(target)
            val keysNow = androidx.compose.runtime.rememberUpdatedState(keys)
            val bigNow = androidx.compose.runtime.rememberUpdatedState(ptz)
            val cardNow = androidx.compose.runtime.rememberUpdatedState(card)
            val readyNow = androidx.compose.runtime.rememberUpdatedState(liftReady)
            // The tiles (and their copies below) are composed in a fixed order, whatever their places: a reorder of
            // keyed views moves them in the view tree, which made a moved tile's picture go blank for a frame.
            val fixed = keys.sorted()
            for (k in fixed) {
                val i = keys.indexOf(k)
                val c = cells.getOrNull(i) ?: continue
                val sn = GridOrder.snOf(k)
                val d = cams.firstOrNull { it.sn == sn } ?: continue
                val t = tiles[sn] ?: continue
                val part = GridOrder.partOf(k)
                // A dual-lens camera: the fixed lens's tile owns the decoder's output, the PTZ one draws the same frames.
                // (Every tile shares its picture: picked up, the grid shows copies of them.)
                val mirror = LensMirror(hubs.getOrPut(sn) { LensHub() }, if (part == "ptz") "ptz" else null)
                val lift = Lift(
                    start = start@{ at ->
                        if (lifted != null) return@start false
                        liftAt = at
                        haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                        lifted = k
                        liftShown = false
                        copyShown.clear()
                        liftBy = androidx.compose.ui.geometry.Offset.Zero
                        true
                    },
                    move = { liftBy += it },
                    end = {
                        val now = keysNow.value
                        val a = now.indexOf(k)
                        val target = dropOn.value
                        if (a >= 0 && target in now.indices && lifted == k) {
                            // Between the big block and the rest: the big place stays, the tile dropped there is big.
                            val flags = bigNow.value
                            if (flags.getOrNull(a) != flags.getOrNull(target)) {
                                big = now.filterIndexed { i, _ -> if (i == a) flags[target] else if (i == target) flags[a] else flags.getOrElse(i) { false } }
                            }
                            val m = now.toMutableList()
                            m[a] = now[target].also { m[target] = now[a] }
                            order = m
                        }
                        // The card settles into its place from here, then it's put down.
                        val r = cardNow.value
                        if (lifted == k && r != null) { dropReady = readyNow.value; dropFrom = r }
                        else if (lifted == k) { lifted = null; liftBy = androidx.compose.ui.geometry.Offset.Zero }
                    },
                )
                // Keyed by tile: a tile's view (and its surface) never ends up showing another tile's player.
                androidx.compose.runtime.key(k) {
                    Box(
                        Modifier.offset { androidx.compose.ui.unit.IntOffset(c.x.roundToInt(), c.y.roundToInt()) }
                            .size(with(density) { c.w.toDp() }, with(density) { c.h.toDp() }),
                    ) {
                        TileView(model, d, t, part, mirror, lift, state.pictures[sn], owner = part != "ptz", onShape = { a -> learnShape(k, a) }) {
                            // One live session per camera: the grid's go before the player opens its own.
                            leaving = true
                            tiles.values.forEach { it.release() }
                            tiles.clear()
                            onOpen(sn)
                        }
                    }
                }
            }
            if (from >= 0) {
                val k = keys[from]
                // The backdrop over the tiles, and the empty slot where the card goes.
                if (liftReady) {
                    Box(Modifier.fillMaxSize().zIndex(1f).background(Color.Black))
                    previewRect(k)?.let { s ->
                        Box(
                            Modifier.offset { androidx.compose.ui.unit.IntOffset(s.left.roundToInt(), s.top.roundToInt()) }
                                .size(with(density) { s.width.toDp() }, with(density) { s.height.toDp() }).zIndex(1f),
                        ) { EmptySlot() }
                    }
                }
                // The other tiles, sliding to their places in the preview.
                for (g in fixed) {
                    val i = keys.indexOf(g)
                    if (i == from) continue
                    val goal = previewRect(g) ?: continue
                    val sn = GridOrder.snOf(g)
                    androidx.compose.runtime.key(g) {
                        val at = remember { androidx.compose.animation.core.Animatable(rectOf(cells[i]), androidx.compose.ui.geometry.Rect.VectorConverter) }
                        LaunchedEffect(goal, liftReady) {
                            if (liftReady) at.animateTo(goal, androidx.compose.animation.core.tween(SLIDE_MS, easing = androidx.compose.animation.core.FastOutSlowInEasing))
                            else at.snapTo(goal)
                        }
                        val r = at.value
                        Box(
                            Modifier.offset { androidx.compose.ui.unit.IntOffset(r.left.roundToInt(), r.top.roundToInt()) }
                                .size(with(density) { r.width.toDp() }, with(density) { r.height.toDp() }).zIndex(2f)
                                .clip(RoundedCornerShape(8.dp)).then(if (liftReady) Modifier.background(Color(0xFF07080A)) else Modifier),
                        ) {
                            TileCopy(hubs[sn], g, tileName(cams.first { it.sn == sn }, GridOrder.partOf(g)), live(sn), state.pictures[sn], shown = copyShown[g] == true, ready = liftReady) { copyShown[g] = true }
                        }
                    }
                }
            }
            // The card being moved: a little larger, with a shadow, the camera's name and its live picture.
            if (card != null) {
                val k = keys[from]
                val sn = GridOrder.snOf(k)
                // (Keyed by tile: another tile's card gets a copy of its own, never this one's view showing this tile.)
                androidx.compose.runtime.key(k) {
                    Box(
                        Modifier.offset { androidx.compose.ui.unit.IntOffset(card.left.roundToInt(), card.top.roundToInt()) }
                            .size(with(density) { card.width.toDp() }, with(density) { card.height.toDp() })
                            .zIndex(3f)
                            .then(if (liftReady) Modifier.shadow(16.dp, RoundedCornerShape(10.dp)) else Modifier)
                            .clip(RoundedCornerShape(10.dp))
                            .then(if (liftReady) Modifier.background(C.panel2).border(1.5.dp, Color.White.copy(alpha = 0.5f), RoundedCornerShape(10.dp)) else Modifier),
                    ) {
                        TileCopy(hubs[sn], k, tileName(cams.first { it.sn == sn }, GridOrder.partOf(k)), liftLive, state.pictures[sn], shown = liftShown, ready = liftReady) { liftShown = true }
                    }
                }
            }
            // After a reset: undo it.
            undo?.let { u ->
                Row(
                    Modifier.align(Alignment.BottomCenter).padding(bottom = 16.dp).clip(RoundedCornerShape(12.dp)).background(C.panel2)
                        .clickable { choice.layout = u.saved; choice.big = u.savedBig; saved = u.saved; savedBig = u.savedBig; order = u.order; big = u.big; undo = null }.padding(horizontal = 14.dp, vertical = 9.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text("Back to the default layout", color = C.text, fontSize = 13.sp)
                    Spacer(Modifier.width(14.dp))
                    Text("Undo", color = C.accent, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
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

/** Where a picked-up tile will go (the empty slot the card settles into). */
@Composable
private fun EmptySlot() = Box(Modifier.fillMaxSize().clip(RoundedCornerShape(8.dp)).background(C.panel).border(1.dp, C.line, RoundedCornerShape(8.dp)))

/**
 * A tile drawn over the video while one is picked up (that one, or another moving to its place): a live copy of its picture (see [VideoCopy]),
 * its last picture until the copy is `shown` (once `ready`: before that it's see-through, the tile itself showing
 * under it), and its name with the live dot as on the tile.
 */
@Composable
private fun TileCopy(hub: LensHub?, key: String, name: String, live: Boolean, picture: dev.eufyfix.app.CardPicture?, shown: Boolean, ready: Boolean, onShown: () -> Unit) {
    val part = GridOrder.partOf(key)
    Box(Modifier.fillMaxSize()) {
        if (ready && !shown) picture?.image?.let { img ->
            if (part != null && LensView.stacked(img.width, img.height)) {
                // One lens of a stacked picture: its half.
                androidx.compose.foundation.Canvas(Modifier.fillMaxSize()) {
                    val half = img.height / 2
                    drawImage(img, srcOffset = androidx.compose.ui.unit.IntOffset(0, if (part == "ptz") half else 0), srcSize = androidx.compose.ui.unit.IntSize(img.width, half), dstSize = androidx.compose.ui.unit.IntSize(size.width.roundToInt(), size.height.roundToInt()))
                }
            } else androidx.compose.foundation.Image(img, null, contentScale = androidx.compose.ui.layout.ContentScale.Crop, modifier = Modifier.fillMaxSize())
        }
        if (hub != null) VideoCopy(hub, "copy:$key", if (part == "ptz") "ptz" else null, Modifier.fillMaxSize(), onShown)
        if (ready) Row(
            Modifier.align(Alignment.TopStart).padding(6.dp).clip(RoundedCornerShape(12.dp)).background(Color(0x80000000)).padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (live) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(Color(0xFFFF453A)))
                Spacer(Modifier.width(5.dp))
            }
            Text(name, color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** What a reset replaced (working order and big block, and the saved ones), for Undo. */
private class GridUndo(val order: List<String>, val big: List<String>?, val saved: List<String>, val savedBig: List<String>)

/** An icon button in the grid's header (dimmed while there's nothing to do). */
@Composable
private fun HeaderIcon(icon: androidx.compose.ui.graphics.vector.ImageVector, label: String, enabled: Boolean, onClick: () -> Unit) {
    Box(Modifier.size(40.dp).clip(CircleShape).clickable(enabled = enabled, onClickLabel = label, onClick = onClick), contentAlignment = Alignment.Center) {
        Icon(icon, label, tint = if (enabled) C.text else C.muted.copy(alpha = 0.5f), modifier = Modifier.size(20.dp))
    }
}

private fun tileName(d: Device, part: String?) = when (part) {
    "wide" -> "${d.name} (Fixed)"
    "ptz" -> "${d.name} (PTZ)"
    else -> d.name
}

@Composable
private fun TileView(
    model: AppModel, d: Device, t: Tile, part: String?, mirror: LensMirror?, lift: Lift, picture: dev.eufyfix.app.CardPicture?,
    /** This tile looks after the stream (restarts); a camera's second lens tile only shows it. */
    owner: Boolean,
    onShape: (Float) -> Unit,
    onTap: () -> Unit,
) {
    val st by t.player.state.collectAsStateWithLifecycle()
    // One lens of a stacked frame is half its height.
    LaunchedEffect(st.width, st.height) {
        if (st.width > 0 && st.height > 0) onShape(st.width.toFloat() / (if (part != null && LensView.stacked(st.width, st.height)) st.height / 2f else st.height.toFloat()))
    }
    val attempt = t.attempt
    val gaveUp = t.gaveUp
    // A failed or dropped stream starts again after a pause that grows with each try in a row.
    if (owner) LaunchedEffect(t, st.phase, attempt) {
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
    if (owner) LaunchedEffect(t, attempt) {
        if (attempt == 0 || gaveUp) return@LaunchedEffect
        delay(Tile.START_DEADLINE_MS)
        if (t.player.state.value.phase == StreamPlayer.Phase.CONNECTING) t.retry()
    }
    Box(Modifier.fillMaxSize().clip(RoundedCornerShape(8.dp)).background(Color(0xFF07080A))) {
        VideoSurface(t.player, st.width, st.height, part ?: model.settings.lensView(d.sn), Modifier.fillMaxSize(), onTap = { _, _ -> onTap() }, lift = lift, mirror = mirror)
        // Until the stream's first picture: the camera's last picture (the home screen's), so every tile shows
        // something at once instead of a black box with a spinner for the seconds a battery camera takes to wake.
        // (No touch handling of its own: taps and holds reach the video under it.)
        if (picture != null && (st.phase != StreamPlayer.Phase.PLAYING || st.width == 0)) androidx.compose.foundation.Image(
            picture.image, null, contentScale = androidx.compose.ui.layout.ContentScale.Fit,
            colorFilter = androidx.compose.ui.graphics.ColorFilter.tint(Color(0x59000000), androidx.compose.ui.graphics.BlendMode.SrcAtop),
            modifier = Modifier.fillMaxSize(),
        )
        Row(
            Modifier.align(Alignment.TopStart).padding(6.dp).clip(RoundedCornerShape(12.dp)).background(Color(0x80000000)).padding(horizontal = 8.dp, vertical = 3.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            if (st.phase == StreamPlayer.Phase.PLAYING) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(Color(0xFFFF453A)))
                Spacer(Modifier.width(5.dp))
            }
            Text(tileName(d, part), color = Color.White, fontSize = 12.sp, fontWeight = FontWeight.SemiBold, maxLines = 1, overflow = TextOverflow.Ellipsis)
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
