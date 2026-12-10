package dev.eufyfix.app.ui

import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics

import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.GridItemSpan
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.items
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ColorFilter
import androidx.compose.ui.graphics.ColorMatrix
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import dev.eufyfix.app.AppModel
import dev.eufyfix.app.CardPicture
import dev.eufyfix.core.api.CameraState
import dev.eufyfix.core.api.Device
import dev.eufyfix.core.api.DeviceKind
import dev.eufyfix.core.api.RecordedEvent
import java.time.LocalDate
import androidx.compose.foundation.gestures.awaitLongPressOrCancellation
import androidx.compose.foundation.gestures.awaitFirstDown
import androidx.compose.foundation.gestures.awaitEachGesture
import androidx.compose.runtime.setValue
import androidx.compose.runtime.mutableStateOf
import kotlinx.coroutines.launch
import androidx.compose.ui.zIndex
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.animation.core.VectorConverter

private val WIRED_MODELS = setOf("T8172", "T8600")

@Composable
fun HomeScreen(model: AppModel, onOpen: (sn: String, tab: String, event: RecordedEvent?) -> Unit) {
    val state by model.home.collectAsStateWithLifecycle()
    // Camera order: press and hold a card, then drag it. Saved on this phone; cameras added later go last.
    val gridState = androidx.compose.foundation.lazy.grid.rememberLazyGridState()
    val order = remember { androidx.compose.runtime.mutableStateListOf<String>().apply { addAll(model.settings.cameraOrder) } }
    val cams = remember(state.cameras, order.toList()) {
        state.cameras.sortedWith(compareBy<Device>({ order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } }, { it.name.lowercase() }))
    }
    val currentCams by androidx.compose.runtime.rememberUpdatedState(cams)
    // Other devices: HomeBases first, then by kind and name, until arranged the same way (keys "o" + serial).
    val otherOrder = remember { androidx.compose.runtime.mutableStateListOf<String>().apply { addAll(model.settings.otherOrder) } }
    val others = remember(state.others, otherOrder.toList()) { sortOthers(state.others, otherOrder) }
    val currentOthers by androidx.compose.runtime.rememberUpdatedState(others)
    /** The keys a held item moves among: the cameras' or the other devices'. */
    fun groupOf(key: String?): List<String> = currentCams.map { it.sn }.let { c -> if (key == null || key in c) c else currentOthers.map { "o" + it.sn } }
    // Reordering. Everything is in the list's own coordinates (the ones its layout info uses): `want` is where the
    // held card's top-left should be drawn; the card is translated there from its slot at draw time, using that
    // frame's layout, so it never lags a frame behind a swap or a scroll (that lag was the flicker).
    var dragging by remember { mutableStateOf<String?>(null) }
    var want by remember { mutableStateOf(Offset.Zero) }
    var finger by remember { mutableStateOf(Offset.Zero) } // grid pointer coordinates
    var grab by remember { mutableStateOf(Offset.Zero) } // finger minus card top-left, at pickup
    var gridH by remember { androidx.compose.runtime.mutableFloatStateOf(0f) }
    // After letting go, the card glides into its slot.
    var settling by remember { mutableStateOf<String?>(null) }
    val settle = remember { androidx.compose.animation.core.Animatable(Offset.Zero, Offset.VectorConverter) }
    val scope = androidx.compose.runtime.rememberCoroutineScope()
    val haptics = androidx.compose.ui.platform.LocalHapticFeedback.current
    val density = androidx.compose.ui.platform.LocalDensity.current
    val pad = with(density) { 16.dp.toPx() } // the grid's content padding: pointer = layout offset + pad
    fun slot(key: String) = gridState.layoutInfo.visibleItemsInfo.firstOrNull { it.key == key }
    fun move(from: String, to: String) {
        val list = groupOf(from).toMutableList()
        val i = list.indexOf(from)
        val j = list.indexOf(to)
        if (i < 0 || j < 0) return
        // A lazy list keeps its first visible item's *key* in place. When that card is the one moving, the list
        // scrolls after it, the finger lands on the next card, it moves again... all the way to the bottom.
        // Pin the scroll position by index instead.
        val idx = gridState.firstVisibleItemIndex
        val off = gridState.firstVisibleItemScrollOffset
        list.add(j, list.removeAt(i))
        if (from in currentCams.map { it.sn }) {
            order.clear()
            order.addAll(list)
        } else {
            otherOrder.clear()
            otherOrder.addAll(list.map { it.removePrefix("o") })
        }
        gridState.requestScrollToItem(idx, off)
    }
    /** Keep the held card under the finger; once its centre is over another card's slot, take that slot. */
    fun follow() {
        val key = dragging ?: return
        want = finger - grab
        val info = gridState.layoutInfo.visibleItemsInfo
        val keys = groupOf(key)
        val size = (info.firstOrNull { it.key == key } ?: info.firstOrNull { it.key in keys })?.size ?: return
        val cx = want.x + size.width / 2f
        val cy = want.y + size.height / 2f
        val over = info.firstOrNull {
            it.key != key && it.key in keys &&
                cx >= it.offset.x && cx <= it.offset.x + it.size.width && cy >= it.offset.y && cy <= it.offset.y + it.size.height
        }
        if (over != null) move(key, over.key as String)
    }
    // While a card is held, every frame: follow, and if the finger rests near the top/bottom edge, scroll after a
    // short pause, slowly at first and faster the deeper and the longer it stays there.
    androidx.compose.runtime.LaunchedEffect(dragging) {
        if (dragging == null) return@LaunchedEffect
        val edge = with(density) { 88.dp.toPx() }
        val slow = with(density) { 140.dp.toPx() } // px/s on entering the edge zone
        val fast = with(density) { 900.dp.toPx() } // px/s at the very edge after a while
        var entered = 0L
        var last = 0L
        while (dragging != null) {
            val now = androidx.compose.runtime.withFrameMillis { it }
            val dt = if (last == 0L) 0f else (now - last).coerceAtMost(50L) / 1000f
            last = now
            val depth = when {
                finger.y < edge -> -(1f - finger.y.coerceAtLeast(0f) / edge)
                finger.y > gridH - edge -> 1f - (gridH - finger.y).coerceAtLeast(0f) / edge
                else -> 0f
            }
            // Only while there are camera cards off screen that way: the card can't go past the first/last camera,
            // so scrolling on into the feed below (or the header above) would just leave it behind.
            val keys = groupOf(dragging)
            val start = gridState.layoutInfo.viewportStartOffset.toFloat()
            val end = gridState.layoutInfo.viewportEndOffset.toFloat()
            val first = keys.firstOrNull()?.let { slot(it) }
            val lastCam = keys.lastOrNull()?.let { slot(it) }
            val can = (depth < 0f && (first == null || first.offset.y < start)) ||
                (depth > 0f && (lastCam == null || lastCam.offset.y + lastCam.size.height > end))
            if (can) {
                if (entered == 0L) entered = now
                val held = now - entered - 450L // the pause
                if (held > 0) {
                    val ramp = (held / 1500f).coerceAtMost(1f)
                    val d = kotlin.math.abs(depth)
                    val speed = slow + (fast - slow) * ramp * d
                    gridState.scrollBy(kotlin.math.sign(depth) * speed * (0.4f + 0.6f * d) * dt)
                }
            } else entered = 0L
            follow()
        }
    }
    fun drop() {
        val key = dragging ?: return
        val me = slot(key)
        val from = if (me != null) Offset(want.x - me.offset.x, want.y - me.offset.y) else Offset.Zero
        dragging = null
        settling = key
        if (key in currentCams.map { it.sn }) model.settings.cameraOrder = currentCams.map { it.sn }
        else model.settings.otherOrder = currentOthers.map { it.sn }
        scope.launch {
            settle.snapTo(from)
            settle.animateTo(Offset.Zero, androidx.compose.animation.core.spring(dampingRatio = 0.8f, stiffness = androidx.compose.animation.core.Spring.StiffnessMediumLow))
            if (settling == key) settling = null
        }
    }
    /** The held item follows the finger (from this frame's slot, read at draw time); a dropped one glides home. */
    fun Modifier.held(key: String): Modifier {
        val isDragged = dragging == key
        val isSettling = settling == key
        return zIndex(if (isDragged || isSettling) 1f else 0f).graphicsLayer {
            if (isDragged) {
                val me = slot(key)
                if (me != null) {
                    translationX = want.x - me.offset.x
                    translationY = want.y - me.offset.y
                }
                scaleX = 1.03f
                scaleY = 1.03f
                shadowElevation = 28f
            } else if (isSettling) {
                val t = settle.value
                translationX = t.x
                translationY = t.y
                val k = (kotlin.math.abs(t.x) + kotlin.math.abs(t.y)).coerceAtMost(40f) / 40f
                scaleX = 1f + 0.03f * k
                scaleY = scaleX
                shadowElevation = 28f * k
            }
        }
    }
    Column(Modifier.fillMaxSize().background(C.bg).insetsPadding(WindowInsets.safeDrawing.only(WindowInsetsSides.Top + WindowInsetsSides.Horizontal))) {
        TopBar(onRefresh = model::refresh)
        LazyVerticalGrid(
            state = gridState,
            modifier = Modifier.fillMaxSize().pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    gridH = size.height.toFloat()
                    // A long press on a camera card picks it up (a scroll that starts first cancels this).
                    val lp = awaitLongPressOrCancellation(down.id) ?: return@awaitEachGesture
                    if (dragging != null) return@awaitEachGesture
                    val keys = currentCams.map { it.sn } + currentOthers.map { "o" + it.sn }
                    val px = lp.position.x - pad
                    val py = lp.position.y - pad
                    val hit = gridState.layoutInfo.visibleItemsInfo.firstOrNull {
                        it.key in keys && px >= it.offset.x && px <= it.offset.x + it.size.width &&
                            py >= it.offset.y && py <= it.offset.y + it.size.height
                    } ?: return@awaitEachGesture
                    haptics.performHapticFeedback(androidx.compose.ui.hapticfeedback.HapticFeedbackType.LongPress)
                    finger = lp.position
                    // finger - grab = the card's top-left in layout coordinates
                    grab = Offset(lp.position.x - hit.offset.x, lp.position.y - hit.offset.y)
                    want = Offset(hit.offset.x.toFloat(), hit.offset.y.toFloat())
                    settling = null
                    dragging = hit.key as String
                    lp.consume()
                    // From here the drag is ours: take the events before the list's own scrolling sees them.
                    while (true) {
                        val ev = awaitPointerEvent(androidx.compose.ui.input.pointer.PointerEventPass.Initial)
                        val c = ev.changes.firstOrNull { it.id == lp.id } ?: break
                        if (!c.pressed) { c.consume(); break }
                        finger = c.position
                        c.consume()
                        follow()
                    }
                    drop()
                }
            },
            // A phone on its side: smaller cards (three across) so a whole card fits the short height.
            columns = GridCells.Adaptive(minSize = if (shortScreen()) 240.dp else 300.dp),
            contentPadding = PaddingValues(start = 16.dp, top = 16.dp, end = 16.dp, bottom = 16.dp + LocalBottomClearance.current),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }, key = "head") {
                // "Cameras", and how many, on one line.
                Row(verticalAlignment = Alignment.Bottom) {
                    Text("Cameras", style = androidx.compose.material3.MaterialTheme.typography.titleLarge, color = C.text, modifier = Modifier.weight(1f))
                    GridEntry(model) { onOpen("", "grid", null) }
                    Spacer(Modifier.width(10.dp))
                    if (state.cameras.isNotEmpty()) Text(plural(state.cameras.size, "camera"), fontSize = 13.sp, color = C.muted, modifier = Modifier.padding(bottom = 3.dp))
                }
            }
            state.error?.let { err ->
                item(span = { GridItemSpan(maxLineSpan) }, key = "error") {
                    Text("Couldn't load devices: $err", color = C.bad, fontSize = 13.sp)
                }
            }
            if (state.loading && state.cameras.isEmpty()) {
                items(4, key = { "skel$it" }) { SkeletonCard() }
            }
            items(cams, key = { it.sn }) { d ->
                Box(Modifier.then(if (dragging == d.sn || settling == d.sn) Modifier else Modifier.animateItem()).held(d.sn)) {
                    CameraCard(
                        d,
                        state.pictures[d.sn],
                        noPicture = d.sn in state.noPicture,
                        continuous = model.recordsContinuously(d.sn),
                        onOpen = { tab -> onOpen(d.sn, tab, null) },
                        powerPending = model.powerPending[d.sn],
                        onPower = { on, done -> model.setPower(d.sn, on, done) },
                        snooze = { SnoozeButton(model, d.sn) },
                        motion = { MotionButton(model, d.sn) },
                    )
                }
            }
            if (others.isNotEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }, key = "othersHead") {
                    Text("Other devices", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = C.text, modifier = Modifier.padding(top = 8.dp))
                }
                // Press and hold to reorder, like the cameras; a HomeBase opens its own page.
                items(others, key = { "o" + it.sn }) { d ->
                    val k = "o" + d.sn
                    Box(Modifier.then(if (dragging == k || settling == k) Modifier else Modifier.animateItem()).held(k)) {
                        if (d.kind == DeviceKind.LOCK) LockCard(d) { onOpen(d.sn, "lock", null) }
                        else DeviceTile(d, onClick = if (d.kind == DeviceKind.HOMEBASE) ({ onOpen(d.sn, "homebase", null) }) else null)
                    }
                }
            }
        }
    }
}

@Composable
private fun shortScreen(): Boolean = androidx.compose.ui.platform.LocalConfiguration.current.let { it.screenHeightDp < 480 && it.screenWidthDp > it.screenHeightDp }

@Composable
private fun TopBar(onRefresh: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(30.dp).clip(RoundedCornerShape(9.dp)).background(Brush.linearGradient(listOf(Color(0xFF5B9BFF), Color(0xFF3A6FE0)))),
            contentAlignment = Alignment.Center,
        ) { Icon(Ic.home, null, tint = Color.White, modifier = Modifier.size(18.dp)) }
        Spacer(Modifier.width(10.dp))
        Text(Wordmark, fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = C.text)
        VersionAndUpdate()
        Spacer(Modifier.weight(1f))
        IconButton(onClick = onRefresh) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
    }
}

/**
 * After the name: this app's version, and while a newer release is out a button that installs it (then how far that
 * has got, or that it failed, to try again). A debug build can't install a release over itself (another key): its
 * button opens the releases page.
 */
@Composable
private fun VersionAndUpdate() {
    val context = androidx.compose.ui.platform.LocalContext.current
    val version = remember { runCatching { context.packageManager.getPackageInfo(context.packageName, 0).versionName }.getOrNull() }
    val state by dev.eufyfix.app.Updates.state.collectAsStateWithLifecycle()
    if (version != null) Text("v$version", color = C.muted, fontSize = 12.5.sp, modifier = Modifier.padding(start = 8.dp, top = 2.dp))
    val s = state
    val label = when (s) {
        is dev.eufyfix.app.Updates.State.Available -> "Update to ${s.release.version}"
        is dev.eufyfix.app.Updates.State.Downloading -> "Updating… ${(s.progress * 100).toInt()}%"
        is dev.eufyfix.app.Updates.State.Installing -> "Installing…"
        // (Why: in Settings → About.)
        is dev.eufyfix.app.Updates.State.Failed -> "Couldn't update · Retry"
        else -> return
    }
    val failed = s is dev.eufyfix.app.Updates.State.Failed
    val color = if (failed) C.bad else C.accent
    Text(
        label, color = color, fontSize = 12.5.sp, fontWeight = FontWeight.SemiBold, maxLines = 1,
        modifier = Modifier.padding(start = 10.dp).clip(RoundedCornerShape(50)).background(color.copy(alpha = 0.18f))
            .clickable(enabled = failed || s is dev.eufyfix.app.Updates.State.Available, onClickLabel = if (failed) "Check for updates again" else "Update eufyX") {
                when {
                    failed -> dev.eufyfix.app.Updates.check(context, asked = true)
                    dev.eufyfix.app.Updates.debuggable(context) -> context.startActivity(android.content.Intent(android.content.Intent.ACTION_VIEW, android.net.Uri.parse(dev.eufyfix.app.Updates.RELEASES_PAGE)))
                    else -> dev.eufyfix.app.Updates.install(context)
                }
            }
            .padding(horizontal = 11.dp, vertical = 5.dp),
    )
}

private val grayscale = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) })

@Composable
private fun CameraCard(
    d: Device, pic: CardPicture?, noPicture: Boolean, continuous: Boolean, onOpen: (String) -> Unit,
    powerPending: Boolean?, onPower: (Boolean, (Throwable?) -> Unit) -> Unit,
    snooze: @Composable () -> Unit = {},
    motion: @Composable () -> Unit = {},
) {
    val state = d.state
    val off = state != CameraState.ON
    val shape = RoundedCornerShape(14.dp)
    Column(Modifier.clip(shape).background(C.panel).border(1.dp, C.line, shape)) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(16f / 9f).background(Color(0xFF0A0B0E)).clickable { onOpen(if (off) "playback" else "live") },
            contentAlignment = Alignment.Center,
        ) {
            if (pic != null) {
                Image(
                    pic.image, null, contentScale = ContentScale.Crop, alignment = Alignment.TopCenter,
                    colorFilter = if (off) grayscale else null,
                    alpha = if (off) 0.6f else 1f,
                    modifier = Modifier.fillMaxSize(),
                )
            } else if (noPicture) Text("No picture yet", color = C.muted, fontSize = 12.sp)
            else Shimmer(Modifier.fillMaxSize())
            // top shade + chips
            Row(
                Modifier.align(Alignment.TopStart).fillMaxWidth().background(Brush.verticalGradient(listOf(Color(0x73000000), Color.Transparent))).padding(10.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                // Detection switched off from the card (or the camera's page): the camera is on but won't record events.
                if (!off && Detections.bySn[d.sn] == false) {
                    Text(
                        "Detection off", color = Color(0xFF1A1300), fontSize = 11.sp, fontWeight = FontWeight.Bold,
                        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(C.warn).padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                if (off) {
                    Text(
                        if (state == CameraState.OFFLINE) "Offline" else "Off",
                        color = if (state == CameraState.OFFLINE) Color(0xFFFF8A83) else Color(0xFFC7CCD6),
                        fontSize = 11.sp, fontWeight = FontWeight.Bold,
                        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(Color(0xBF14161C)).padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                Spacer(Modifier.weight(1f))
                // On/off (where the camera can be switched from here and is reachable). Its 44 dp touch area overhangs
                // the shade's padding rather than making the shade taller.
                if (d.canSwitchPower && state != CameraState.OFFLINE) {
                    PowerSwitch(
                        on = state == CameraState.ON, name = d.name, pending = powerPending, onSwitch = onPower,
                        modifier = Modifier.offset(x = 5.dp).height(32.dp).wrapContentHeight(unbounded = true),
                    )
                }
            }
            // Live · Playback · Events along the bottom (whichever this camera has; see cardActions).
            CardActions(
                cardActions(on = !off, continuous = continuous), onOpen,
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Brush.verticalGradient(listOf(Color.Transparent, Color(0x8C000000)))).padding(10.dp),
            )
        }
        Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp, bottom = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(when (state) { CameraState.ON -> C.ok; CameraState.OFF -> Color(0xFF59606E); CameraState.OFFLINE -> C.bad }))
                Spacer(Modifier.width(8.dp))
                // The name opens the camera's page (everything about it, and renaming it).
                Box(Modifier.weight(1f)) {
                    Text(
                        d.name, fontWeight = FontWeight.SemiBold, fontSize = 14.5.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.clip(RoundedCornerShape(6.dp)).clickable(onClickLabel = "Camera details") { onOpen("details") }.padding(vertical = 2.dp, horizontal = 2.dp),
                    )
                }
                // Snooze this camera's notifications (a bell; struck through while snoozed).
                if (state != CameraState.OFFLINE) { motion(); snooze(); Spacer(Modifier.width(4.dp)) }
                if (state == CameraState.OFFLINE) WifiBars(null)
                else if (!off) d.wifiRssi?.takeIf { it > -100 }?.let { WifiBars(it) }
                Spacer(Modifier.width(10.dp))
                if (d.model in WIRED_MODELS) Icon(Ic.plug, "Wired power", tint = C.muted, modifier = Modifier.size(16.dp))
                else d.battery?.let { Battery(it) }
            }
        }
    }
}

private val PILL_GAP = 8.dp
private val PILL_PAD = 12.dp
private val PILL_ICON = 15.dp
private val PILL_SPACE = 5.dp
private val PILL_MAX = 132.dp
private val PILL_ICON_ONLY = 44.dp
private val pillText = androidx.compose.ui.text.TextStyle(fontSize = 13.sp, fontWeight = FontWeight.SemiBold)

/**
 * A card's buttons: equal-width pills, centred, Live white and the rest see-through. When the card is too narrow
 * for every label (a phone on its side shows three cards across), Live keeps its label and the others become
 * icon-only pills of one size.
 */
@Composable
private fun CardActions(actions: List<CameraAction>, onOpen: (String) -> Unit, modifier: Modifier) {
    androidx.compose.foundation.layout.BoxWithConstraints(modifier) {
        val measurer = androidx.compose.ui.text.rememberTextMeasurer()
        val density = androidx.compose.ui.platform.LocalDensity.current
        fun labelled(a: CameraAction) = with(density) { measurer.measure(a.label, pillText).size.width.toDp() } + PILL_PAD * 2 + PILL_ICON + PILL_SPACE
        val n = actions.size
        val need = actions.maxOf { labelled(it) }
        val each = minOf(PILL_MAX, (maxWidth - PILL_GAP * (n - 1)) / n)
        val all = n == 1 || each >= need
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(PILL_GAP, Alignment.CenterHorizontally)) {
            for (a in actions) {
                val label = all || a.primary
                val w = when {
                    all -> maxOf(each, need)
                    label -> labelled(a)
                    else -> PILL_ICON_ONLY
                }
                Pill(a, label, Modifier.width(w)) { onOpen(a.tab) }
            }
        }
    }
}

@Composable
private fun Pill(a: CameraAction, label: Boolean, modifier: Modifier, onClick: () -> Unit) {
    val fg = if (a.primary) Color(0xFF111111) else Color.White
    Row(
        modifier.height(32.dp).clip(RoundedCornerShape(50)).background(if (a.primary) Color.White else Color(0x40FFFFFF)).clickable(onClick = onClick).padding(horizontal = PILL_PAD),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(a.icon, if (label) null else a.label, tint = fg, modifier = Modifier.size(PILL_ICON))
        if (label) {
            Spacer(Modifier.width(PILL_SPACE))
            Text(a.label, color = fg, style = pillText, maxLines = 1, softWrap = false)
        }
    }
}

@Composable
/** The signal meter: four bars, as many lit as the signal is strong; `null`: offline (no bars lit, and a cross). */
internal fun WifiBars(rssi: Int?) {
    val bars = when { rssi == null -> 0; rssi >= -50 -> 4; rssi >= -60 -> 3; rssi >= -70 -> 2; else -> 1 }
    Canvas(Modifier.size(15.dp).then(if (rssi == null) Modifier.semantics { contentDescription = "Offline" } else Modifier)) {
        val w = size.width / 4
        for (i in 0 until 4) {
            val h = size.height * (0.3f + 0.7f * (i + 1) / 4f)
            drawRoundRect(
                C.muted.copy(alpha = if (i < bars) 1f else 0.28f),
                topLeft = Offset(i * w + w * 0.15f, size.height - h),
                size = Size(w * 0.7f, h),
                cornerRadius = CornerRadius(2f, 2f),
            )
        }
        if (rssi == null) {
            // A small cross over the top-left, where the bars are short: offline.
            val c = Offset(size.width * 0.3f, size.height * 0.3f)
            val r = size.width * 0.2f
            val sw = size.width * 0.11f
            drawLine(C.muted, Offset(c.x - r, c.y - r), Offset(c.x + r, c.y + r), sw, androidx.compose.ui.graphics.StrokeCap.Round)
            drawLine(C.muted, Offset(c.x - r, c.y + r), Offset(c.x + r, c.y - r), sw, androidx.compose.ui.graphics.StrokeCap.Round)
        }
    }
}

@Composable
internal fun Battery(pct: Int) {
    val color = if (pct <= 20) C.warn else C.muted
    Row(verticalAlignment = Alignment.CenterVertically) {
        Canvas(Modifier.size(width = 18.dp, height = 10.dp)) {
            val stroke = 1.6.dp.toPx()
            drawRoundRect(color, topLeft = Offset(stroke / 2, stroke / 2), size = Size(size.width - 3.dp.toPx(), size.height - stroke), cornerRadius = CornerRadius(3f, 3f), style = Stroke(stroke))
            drawRect(color, topLeft = Offset(size.width - 2.dp.toPx(), size.height * 0.3f), size = Size(1.6.dp.toPx(), size.height * 0.4f))
            val inner = (size.width - 3.dp.toPx() - stroke * 3) * (pct.coerceIn(0, 100) / 100f)
            drawRect(color, topLeft = Offset(stroke * 2, stroke * 2), size = Size(maxOf(1f, inner), size.height - stroke * 4))
        }
        Spacer(Modifier.width(4.dp))
        Text("$pct%", fontSize = 12.sp, color = color)
    }
}

@Composable
fun Shimmer(modifier: Modifier) {
    val transition = rememberInfiniteTransition(label = "shimmer")
    val x by transition.animateFloat(-1f, 2f, infiniteRepeatable(tween(1400, easing = LinearEasing)), label = "x")
    Canvas(modifier) {
        drawRect(Brush.linearGradient(listOf(Color(0xFF161920), Color(0xFF1E222B), Color(0xFF161920)), start = Offset(size.width * x - size.width, 0f), end = Offset(size.width * x, size.height)))
    }
}

@Composable
private fun SkeletonCard() {
    val shape = RoundedCornerShape(14.dp)
    Column(Modifier.clip(shape).background(C.panel).border(1.dp, C.line, shape)) {
        Shimmer(Modifier.fillMaxWidth().aspectRatio(16f / 9f))
        Column(Modifier.padding(14.dp)) {
            Shimmer(Modifier.width(140.dp).height(10.dp).clip(RoundedCornerShape(5.dp)))
            Spacer(Modifier.height(8.dp))
            Shimmer(Modifier.width(90.dp).height(10.dp).clip(RoundedCornerShape(5.dp)))
        }
    }
}

@Composable
private fun DeviceTile(d: Device, onClick: (() -> Unit)? = null) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        Modifier.fillMaxWidth().clip(shape).background(C.panel).border(1.dp, C.line, shape)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(horizontal = 14.dp, vertical = 12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        val pic = devicePicture(d.model)
        if (pic != null) DevicePicture(pic, 40.dp)
        else Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2), contentAlignment = Alignment.Center) {
            Icon(if (d.kind == DeviceKind.LOCK) Ic.lock else Ic.base, null, tint = Color(0xFFB9C0CD), modifier = Modifier.size(19.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(d.name, fontWeight = FontWeight.SemiBold, fontSize = 13.5.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            val kind = when (d.kind) { DeviceKind.LOCK -> "Smart lock"; DeviceKind.HOMEBASE -> "HomeBase"; else -> d.kind.name.lowercase() }
            Text(listOfNotNull(kind, d.model, d.battery?.let { "$it%" }).joinToString(" · "), fontSize = 12.sp, color = C.muted, maxLines = 1)
        }
        if (onClick != null) Icon(Ic.right, null, tint = C.muted, modifier = Modifier.size(18.dp))
    }
}

@Suppress("unused")
private fun today() = dev.eufyfix.core.api.HomeTime.today()
