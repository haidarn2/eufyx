package dev.eufyfix.app.ui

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
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.windowInsetsPadding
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
fun HomeScreen(model: AppModel, onOpen: (sn: String, tab: String, event: RecordedEvent?) -> Unit, onSettings: () -> Unit) {
    val state by model.home.collectAsStateWithLifecycle()
    // Camera order: press and hold a card, then drag it. Saved on this phone; cameras added later go last.
    val gridState = androidx.compose.foundation.lazy.grid.rememberLazyGridState()
    val order = remember { androidx.compose.runtime.mutableStateListOf<String>().apply { addAll(model.settings.cameraOrder) } }
    val cams = remember(state.cameras, order.toList()) {
        state.cameras.sortedWith(compareBy<Device>({ order.indexOf(it.sn).let { i -> if (i < 0) Int.MAX_VALUE else i } }, { it.name.lowercase() }))
    }
    val currentCams by androidx.compose.runtime.rememberUpdatedState(cams)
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
        val list = currentCams.map { it.sn }.toMutableList()
        val i = list.indexOf(from)
        val j = list.indexOf(to)
        if (i < 0 || j < 0) return
        // A lazy list keeps its first visible item's *key* in place. When that card is the one moving, the list
        // scrolls after it, the finger lands on the next card, it moves again... all the way to the bottom.
        // Pin the scroll position by index instead.
        val idx = gridState.firstVisibleItemIndex
        val off = gridState.firstVisibleItemScrollOffset
        list.add(j, list.removeAt(i))
        order.clear()
        order.addAll(list)
        gridState.requestScrollToItem(idx, off)
    }
    /** Keep the held card under the finger; once its centre is over another card's slot, take that slot. */
    fun follow() {
        val key = dragging ?: return
        want = finger - grab
        val info = gridState.layoutInfo.visibleItemsInfo
        val keys = currentCams.map { it.sn }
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
            val keys = currentCams.map { it.sn }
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
        model.settings.cameraOrder = currentCams.map { it.sn }
        scope.launch {
            settle.snapTo(from)
            settle.animateTo(Offset.Zero, androidx.compose.animation.core.spring(dampingRatio = 0.8f, stiffness = androidx.compose.animation.core.Spring.StiffnessMediumLow))
            if (settling == key) settling = null
        }
    }
    Column(Modifier.fillMaxSize().background(C.bg).windowInsetsPadding(WindowInsets.safeDrawing)) {
        TopBar(onRefresh = model::refresh, onSettings = onSettings)
        LazyVerticalGrid(
            state = gridState,
            modifier = Modifier.fillMaxSize().pointerInput(Unit) {
                awaitEachGesture {
                    val down = awaitFirstDown(requireUnconsumed = false)
                    gridH = size.height.toFloat()
                    // A long press on a camera card picks it up (a scroll that starts first cancels this).
                    val lp = awaitLongPressOrCancellation(down.id) ?: return@awaitEachGesture
                    if (dragging != null) return@awaitEachGesture
                    val keys = currentCams.map { it.sn }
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
            columns = GridCells.Adaptive(minSize = 300.dp),
            contentPadding = PaddingValues(16.dp),
            horizontalArrangement = Arrangement.spacedBy(14.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp),
        ) {
            item(span = { GridItemSpan(maxLineSpan) }, key = "head") {
                Column {
                    Text("Cameras", style = androidx.compose.material3.MaterialTheme.typography.titleLarge, color = C.text)
                    Text(summary(state.cameras), fontSize = 13.sp, color = C.muted)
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
                val isDragged = dragging == d.sn
                val isSettling = settling == d.sn
                Box(
                    Modifier
                        .then(if (isDragged || isSettling) Modifier else Modifier.animateItem())
                        .zIndex(if (isDragged || isSettling) 1f else 0f)
                        .graphicsLayer {
                            if (isDragged) {
                                // From this frame's slot to under the finger (read here, at draw time).
                                val me = slot(d.sn)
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
                        },
                ) {
                    CameraCard(
                        d,
                        state.pictures[d.sn],
                        noPicture = d.sn in state.noPicture,
                        onOpen = { tab -> onOpen(d.sn, tab, null) },
                        onSnapshot = { model.snapshot(d.sn) },
                    )
                }
            }
            if (state.cameras.isNotEmpty()) item(span = { GridItemSpan(maxLineSpan) }, key = "today") {
                TodayFeed(state.activity, state.activityError, model) { e -> onOpen(e.sn, "playback", e) }
            }
            if (state.others.isNotEmpty()) {
                item(span = { GridItemSpan(maxLineSpan) }, key = "othersHead") {
                    Text("Other devices", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = C.text, modifier = Modifier.padding(top = 8.dp))
                }
                items(state.others, key = { "o" + it.sn }) { DeviceTile(it) }
            }
        }
    }
}

private fun summary(cams: List<Device>): String {
    if (cams.isEmpty()) return ""
    val on = cams.count { it.state == CameraState.ON }
    val off = cams.count { it.state == CameraState.OFF }
    val offline = cams.count { it.state == CameraState.OFFLINE }
    return listOfNotNull(plural(cams.size, "camera"), "$on on", if (off > 0) "$off off" else null, if (offline > 0) "$offline offline" else null).joinToString(" · ")
}

@Composable
private fun TopBar(onRefresh: () -> Unit, onSettings: () -> Unit) {
    Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(
            Modifier.size(30.dp).clip(RoundedCornerShape(9.dp)).background(Brush.linearGradient(listOf(Color(0xFF5B9BFF), Color(0xFF3A6FE0)))),
            contentAlignment = Alignment.Center,
        ) { Icon(Ic.home, null, tint = Color.White, modifier = Modifier.size(18.dp)) }
        Spacer(Modifier.width(10.dp))
        Text("eufy-fix", fontWeight = FontWeight.SemiBold, fontSize = 16.sp, color = C.text)
        Spacer(Modifier.weight(1f))
        IconButton(onClick = onRefresh) { Icon(Ic.refresh, "Refresh", tint = C.text, modifier = Modifier.size(20.dp)) }
        IconButton(onClick = onSettings) { Icon(Ic.settings, "Settings", tint = C.text, modifier = Modifier.size(20.dp)) }
    }
}

private val grayscale = ColorFilter.colorMatrix(ColorMatrix().apply { setToSaturation(0f) })

@Composable
private fun CameraCard(d: Device, pic: CardPicture?, noPicture: Boolean, onOpen: (String) -> Unit, onSnapshot: () -> Unit) {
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
                if (off) {
                    Text(
                        if (state == CameraState.OFFLINE) "Offline" else "Off",
                        color = if (state == CameraState.OFFLINE) Color(0xFFFF8A83) else Color(0xFFC7CCD6),
                        fontSize = 11.sp, fontWeight = FontWeight.Bold,
                        modifier = Modifier.clip(RoundedCornerShape(6.dp)).background(Color(0xBF14161C)).padding(horizontal = 8.dp, vertical = 3.dp),
                    )
                }
                Spacer(Modifier.weight(1f))
                if (!off) {
                    Box(
                        Modifier.size(32.dp).clip(RoundedCornerShape(9.dp)).background(Color(0x8C0F1116)).clickable(onClick = onSnapshot),
                        contentAlignment = Alignment.Center,
                    ) { Icon(Ic.camera, "Fresh snapshot", tint = Color.White, modifier = Modifier.size(17.dp)) }
                }
            }
            // Live / Playback pills along the bottom
            Row(
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(Brush.verticalGradient(listOf(Color.Transparent, Color(0x8C000000)))).padding(10.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
            ) {
                if (!off) Pill(Ic.live, "Live", primary = true) { onOpen("live") }
                Pill(Ic.history, if (off) "Recordings" else "Playback", primary = false) { onOpen("playback") }
            }
        }
        Column(Modifier.padding(start = 14.dp, end = 14.dp, top = 11.dp, bottom = 12.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(7.dp).clip(CircleShape).background(when (state) { CameraState.ON -> C.ok; CameraState.OFF -> Color(0xFF59606E); CameraState.OFFLINE -> C.bad }))
                Spacer(Modifier.width(8.dp))
                Text(d.name, fontWeight = FontWeight.SemiBold, fontSize = 14.5.sp, color = C.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                if (!off) d.wifiRssi?.takeIf { it > -100 }?.let { WifiBars(it) }
                Spacer(Modifier.width(10.dp))
                if (d.model in WIRED_MODELS) Icon(Ic.plug, "Wired power", tint = C.muted, modifier = Modifier.size(16.dp))
                else d.battery?.let { Battery(it) }
            }
            Text(
                when {
                    state == CameraState.OFFLINE -> "Offline: not connected to the HomeBase"
                    state == CameraState.OFF -> "Switched off"
                    pic?.live == true -> "Snapshot just now"
                    pic?.takenAt != null -> "Last event ${whenLabel(pic.takenAt)}"
                    else -> " "
                },
                fontSize = 12.5.sp, color = C.muted, maxLines = 1, modifier = Modifier.padding(start = 15.dp, top = 2.dp),
            )
        }
    }
}

@Composable
private fun Pill(icon: ImageVector, text: String, primary: Boolean, onClick: () -> Unit) {
    Row(
        Modifier.clip(RoundedCornerShape(50)).background(if (primary) Color.White else Color(0x40FFFFFF)).clickable(onClick = onClick).padding(horizontal = 14.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(icon, null, tint = if (primary) Color(0xFF111111) else Color.White, modifier = Modifier.size(15.dp))
        Spacer(Modifier.width(6.dp))
        Text(text, color = if (primary) Color(0xFF111111) else Color.White, fontSize = 13.sp, fontWeight = FontWeight.SemiBold)
    }
}

@Composable
private fun WifiBars(rssi: Int) {
    val bars = when { rssi >= -50 -> 4; rssi >= -60 -> 3; rssi >= -70 -> 2; else -> 1 }
    Canvas(Modifier.size(15.dp)) {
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
    }
}

@Composable
private fun Battery(pct: Int) {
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
private fun TodayFeed(events: List<RecordedEvent>?, error: String?, model: AppModel, onPlay: (RecordedEvent) -> Unit) {
    val shape = RoundedCornerShape(14.dp)
    Column(Modifier.fillMaxWidth().padding(top = 8.dp).clip(shape).background(C.panel).border(1.dp, C.line, shape).padding(bottom = 8.dp)) {
        Row(Modifier.fillMaxWidth().padding(start = 18.dp, end = 18.dp, top = 16.dp, bottom = 10.dp), verticalAlignment = Alignment.Bottom) {
            Text("Today", fontSize = 15.sp, fontWeight = FontWeight.SemiBold, color = C.text, modifier = Modifier.weight(1f))
            if (!events.isNullOrEmpty()) Text(plural(events.size, "event"), fontSize = 12.sp, color = C.muted)
        }
        when {
            events == null && error == null -> Box(Modifier.fillMaxWidth().padding(18.dp), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp, color = C.muted)
            }
            error != null && events == null -> Text("Couldn't load today's activity: $error", fontSize = 13.sp, color = C.muted, modifier = Modifier.padding(horizontal = 18.dp))
            events!!.isEmpty() -> Text("Nothing recorded yet today.", fontSize = 13.sp, color = C.muted, modifier = Modifier.padding(horizontal = 18.dp, vertical = 4.dp))
            else -> {
                // A plain column (not lazy): this sits inside the grid and is capped at the newest 60.
                val names = remember(events) { events.associate { it.sn to (model.device(it.sn)?.name ?: it.sn) } }
                for (e in events.take(60)) FeedItem(e, names[e.sn] ?: e.sn) { onPlay(e) }
            }
        }
    }
}

@Composable
private fun FeedItem(e: RecordedEvent, camera: String, onClick: () -> Unit) {
    val t = e.types.firstOrNull() ?: "motion"
    Row(
        Modifier.fillMaxWidth().padding(horizontal = 8.dp).clip(RoundedCornerShape(10.dp)).clickable(onClick = onClick).padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(34.dp).clip(RoundedCornerShape(10.dp)).background(C.eventColor(t).copy(alpha = 0.15f)), contentAlignment = Alignment.Center) {
            Icon(Ic.event(t), null, tint = if (t == "motion") Color(0xFFA9B1C0) else C.eventColor(t), modifier = Modifier.size(18.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(e.types.joinToString(" · ") { EVENT_LABEL[it] ?: it }, fontWeight = FontWeight.SemiBold, fontSize = 13.5.sp, color = C.text, maxLines = 1)
            Text(camera, fontSize = 12.sp, color = C.muted, maxLines = 1)
        }
        Text(clock12(e.startSec), fontSize = 12.sp, color = C.muted)
    }
}

@Composable
private fun DeviceTile(d: Device) {
    val shape = RoundedCornerShape(12.dp)
    Row(Modifier.clip(shape).background(C.panel).border(1.dp, C.line, shape).padding(horizontal = 14.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(36.dp).clip(RoundedCornerShape(10.dp)).background(C.panel2), contentAlignment = Alignment.Center) {
            Icon(if (d.kind == DeviceKind.LOCK) Ic.lock else Ic.base, null, tint = Color(0xFFB9C0CD), modifier = Modifier.size(19.dp))
        }
        Spacer(Modifier.width(12.dp))
        Column {
            Text(d.name, fontWeight = FontWeight.SemiBold, fontSize = 13.5.sp, color = C.text, maxLines = 1)
            val kind = when (d.kind) { DeviceKind.LOCK -> "Smart lock"; DeviceKind.HOMEBASE -> "HomeBase"; else -> d.kind.name.lowercase() }
            Text(listOfNotNull(kind, d.model, d.battery?.let { "$it%" }).joinToString(" · "), fontSize = 12.sp, color = C.muted, maxLines = 1)
        }
    }
}

@Suppress("unused")
private fun today() = LocalDate.now()
